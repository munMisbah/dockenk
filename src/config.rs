//! Persistent user preferences (`theme`, `colors`, `icons`, `host`).
//!
//! Standard location on Linux (per the XDG Base Directory Specification):
//! `$XDG_CONFIG_HOME/dockenk/config.toml` when `XDG_CONFIG_HOME` is an
//! absolute path, otherwise `$HOME/.config/dockenk/config.toml` when `HOME`
//! is an absolute path. Relative `XDG_CONFIG_HOME` or `HOME` values are ignored
//! so startup never picks up cwd-relative configuration.
//!
//! Input loading is nonblocking and bounded to `64 KiB` from a regular file
//! (`O_NONBLOCK` + `fstat` regular check, valid UTF-8, strict root-table string
//! validation). Saving writes atomically via a `0600` temporary file in the
//! same directory and refuses symlinks, hard links, or non-regular targets.

use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rustix::{
    fs::{FileType, Mode, OFlags},
    io::Errno,
};

use crate::theme::Options;

/// Maximum accepted configuration file size (`64 KiB`).
pub const MAX_CONFIG_BYTES: u64 = 64 * 1024;

const APP_DIR: &str = "dockenk";
const FILE_NAME: &str = "config.toml";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Persistent user configuration loaded from or written to `config.toml`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UserConfig {
    pub options: Options,
    pub host: Option<String>,
}

/// Resolves the standard user configuration path from the current process environment,
/// returning `None` if neither `XDG_CONFIG_HOME` nor `HOME` is an absolute path.
pub fn default_config_path() -> Option<PathBuf> {
    default_config_path_from(
        env::var_os("XDG_CONFIG_HOME").as_deref(),
        env::var_os("HOME").as_deref(),
    )
}

fn default_config_path_from(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg_config_home
        .map(Path::new)
        .filter(|path| path.is_absolute())
    {
        return Some(dir.join(APP_DIR).join(FILE_NAME));
    }

    let home = home.map(Path::new).filter(|path| path.is_absolute())?;
    Some(home.join(".config").join(APP_DIR).join(FILE_NAME))
}

/// Loads and validates a `UserConfig` from `path`.
pub fn load(path: &Path) -> Result<UserConfig, String> {
    if path.as_os_str().is_empty() {
        return Err("configuration file path cannot be empty".to_string());
    }
    let bytes = read_bytes(path)?;
    let text = std::str::from_utf8(&bytes).map_err(|err| {
        format!(
            "configuration {} is not valid UTF-8 (invalid byte at offset {})",
            path.display(),
            err.valid_up_to()
        )
    })?;
    parse(text, path)
}

/// Loads the default user configuration if present.
///
/// Returns `Ok(None)` when the default path cannot be determined or does not exist.
/// Returns `Err` if the file exists and is malformed, oversized, or non-regular.
pub fn load_default() -> Result<Option<(PathBuf, UserConfig)>, String> {
    let Some(path) = default_config_path() else {
        return Ok(None);
    };
    load_default_at(&path)
}

fn load_default_at(path: &Path) -> Result<Option<(PathBuf, UserConfig)>, String> {
    match read_bytes_or_missing(path)? {
        None => Ok(None),
        Some(bytes) => {
            let text = std::str::from_utf8(&bytes).map_err(|err| {
                format!(
                    "configuration {} is not valid UTF-8 (invalid byte at offset {})",
                    path.display(),
                    err.valid_up_to()
                )
            })?;
            let cfg = parse(text, path)?;
            Ok(Some((path.to_path_buf(), cfg)))
        }
    }
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    read_bytes_or_missing(path)?.ok_or_else(|| {
        format!(
            "configuration file not found: {} (use --no-config to start without saved preferences)",
            path.display()
        )
    })
}

fn read_bytes_or_missing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    // Open with O_NONBLOCK first so FIFOs/named pipes fail immediately in fstat
    // instead of blocking without a writer.
    let fd = match rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => {
            return Err(format!(
                "cannot read configuration {}: {}",
                path.display(),
                io::Error::from(err)
            ));
        }
    };

    let stat = rustix::fs::fstat(&fd).map_err(|err| {
        format!(
            "cannot stat configuration {}: {}",
            path.display(),
            io::Error::from(err)
        )
    })?;

    let file_type = FileType::from_raw_mode(stat.st_mode as _);
    if !file_type.is_file() {
        return Err(format!(
            "configuration {} is {}, not a regular file",
            path.display(),
            file_kind(file_type)
        ));
    }

    let size = u64::try_from(stat.st_size).unwrap_or(0);
    if size > MAX_CONFIG_BYTES {
        return Err(format!(
            "configuration {} is too large ({size} bytes, maximum {MAX_CONFIG_BYTES} bytes)",
            path.display()
        ));
    }

    if let Ok(flags) = rustix::fs::fcntl_getfl(&fd) {
        let _ = rustix::fs::fcntl_setfl(&fd, flags - OFlags::NONBLOCK);
    }

    let mut file = fs::File::from(fd);
    let mut bytes = Vec::with_capacity(size.min(8192) as usize);
    let mut chunk = [0u8; 8192];
    loop {
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(format!(
                    "cannot read configuration {}: {err}",
                    path.display()
                ));
            }
        };
        let next_len = (bytes.len() + n) as u64;
        if next_len > MAX_CONFIG_BYTES {
            return Err(format!(
                "configuration {} is too large ({next_len} bytes, maximum {MAX_CONFIG_BYTES} bytes)",
                path.display()
            ));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }

    Ok(Some(bytes))
}

fn file_kind(file_type: FileType) -> &'static str {
    if file_type.is_dir() {
        "a directory"
    } else if file_type.is_fifo() {
        "a FIFO/named pipe"
    } else if file_type.is_socket() {
        "a socket"
    } else if file_type.is_char_device() {
        "a character device"
    } else if file_type.is_block_device() {
        "a block device"
    } else {
        "a non-regular filesystem object"
    }
}

fn parse(input: &str, path: &Path) -> Result<UserConfig, String> {
    let table = toml::de::DeTable::parse(input)
        .map_err(|err| format!("invalid configuration {}: {err}", path.display()))?
        .into_inner();

    let mut cfg = UserConfig::default();
    let mut seen_color_key = false;

    for (key, value) in table.iter() {
        let name: &str = key.get_ref();
        let raw = value.get_ref();
        match name {
            "theme" => {
                let s = expect_str(path, name, raw)?;
                cfg.options.theme = s.parse().map_err(|detail| {
                    format!(
                        "invalid configuration {}: `{name}`: {detail}",
                        path.display()
                    )
                })?;
            }
            "colors" | "color" => {
                if seen_color_key {
                    return Err(format!(
                        "invalid configuration {}: duplicate color mode key `{name}`",
                        path.display()
                    ));
                }
                seen_color_key = true;
                let s = expect_str(path, name, raw)?;
                cfg.options.colors = s.parse().map_err(|detail| {
                    format!(
                        "invalid configuration {}: `{name}`: {detail}",
                        path.display()
                    )
                })?;
            }
            "icons" => {
                let s = expect_str(path, name, raw)?;
                cfg.options.icons = s.parse().map_err(|detail| {
                    format!(
                        "invalid configuration {}: `{name}`: {detail}",
                        path.display()
                    )
                })?;
            }
            "host" => {
                let s = expect_str(path, name, raw)?;
                validate_host_value(s, path)?;
                cfg.host = Some(s.to_string());
            }
            _ => {
                return Err(format!(
                    "invalid configuration {}: unknown key or section `{name}` (expected theme, colors, icons, or host)",
                    path.display()
                ));
            }
        }
    }

    Ok(cfg)
}

fn expect_str<'v, 'i>(
    path: &Path,
    key: &str,
    value: &'v toml::de::DeValue<'i>,
) -> Result<&'v str, String> {
    value.as_str().ok_or_else(|| {
        format!(
            "invalid configuration {}: `{key}` must be a string, found {}",
            path.display(),
            value.type_str()
        )
    })
}

fn validate_host_value(host: &str, path: &Path) -> Result<(), String> {
    if host.is_empty() || host.chars().any(char::is_control) {
        return Err(format!(
            "invalid configuration {}: `host` must be a non-empty URI without control characters",
            path.display()
        ));
    }
    Ok(())
}

fn escape_toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

fn canonical_toml(cfg: &UserConfig) -> Result<String, String> {
    let mut out = format!(
        "theme = \"{}\"\ncolors = \"{}\"\nicons = \"{}\"\n",
        cfg.options.theme.as_str(),
        cfg.options.colors.as_str(),
        cfg.options.icons.as_str(),
    );
    if let Some(host) = &cfg.host {
        if host.is_empty() || host.chars().any(char::is_control) {
            return Err("refusing to save invalid host URI with control characters".to_string());
        }
        out.push_str(&format!("host = \"{}\"\n", escape_toml_basic_string(host)));
    }
    Ok(out)
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

/// Atomically writes `cfg` to `path` with `0700` created directories and `0600`
/// file permissions, refusing symlinks, hard links, and non-regular targets.
pub fn save_atomic(path: &Path, cfg: &UserConfig) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("cannot write configuration: path cannot be empty".to_string());
    }

    let body = canonical_toml(cfg)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    ensure_parent_dir(parent)?;
    reject_unsafe_target(path)?;

    let (temp_path, mut file) = create_private_temp_file(parent, path)?;
    let mut guard = TempFileGuard {
        path: Some(temp_path.clone()),
    };

    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|err| format!("cannot set permissions on {}: {err}", path.display()))?;

    file.write_all(body.as_bytes())
        .and_then(|_| file.flush())
        .and_then(|_| file.sync_all())
        .map_err(|err| format!("cannot write configuration {}: {err}", path.display()))?;

    drop(file);

    // Defend against pre-rename target substitution into a symlink or hard link.
    reject_unsafe_target(path)?;

    fs::rename(&temp_path, path)
        .map_err(|err| format!("cannot replace configuration {}: {err}", path.display()))?;
    guard.disarm();

    sync_dir(parent)?;
    Ok(())
}

fn create_private_temp_file(parent: &Path, target: &Path) -> Result<(PathBuf, fs::File), String> {
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(".dockenk-config-{pid}-{seq}.tmp"));
        match rustix::fs::open(
            &temp_path,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o600),
        ) {
            Ok(fd) => return Ok((temp_path, fs::File::from(fd))),
            Err(Errno::EXIST) => continue,
            Err(err) => {
                return Err(format!(
                    "cannot create temporary file for {}: {}",
                    target.display(),
                    io::Error::from(err)
                ));
            }
        }
    }
    Err(format!(
        "cannot allocate unique temporary file for {}",
        target.display()
    ))
}

fn ensure_parent_dir(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(_) => {
            let meta = fs::metadata(dir)
                .map_err(|err| format!("cannot inspect directory {}: {err}", dir.display()))?;
            if !meta.is_dir() {
                return Err(format!(
                    "refusing to write configuration: parent {} is not a directory",
                    dir.display()
                ));
            }
            return Ok(());
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!("cannot inspect directory {}: {err}", dir.display()));
        }
    }

    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder
        .create(dir)
        .map_err(|err| format!("cannot create directory {}: {err}", dir.display()))?;

    let meta = fs::metadata(dir)
        .map_err(|err| format!("cannot inspect directory {}: {err}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "refusing to write configuration: parent {} is not a directory",
            dir.display()
        ));
    }
    Ok(())
}

fn reject_unsafe_target(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            let file_type = meta.file_type();
            if file_type.is_symlink() {
                return Err(format!(
                    "refusing to write configuration {}: target is a symbolic link",
                    path.display()
                ));
            }
            if !file_type.is_file() {
                return Err(format!(
                    "refusing to write configuration {}: target is not a regular file",
                    path.display()
                ));
            }
            if meta.nlink() > 1 {
                return Err(format!(
                    "refusing to write configuration {}: target has {} hard links",
                    path.display(),
                    meta.nlink()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "cannot inspect configuration {}: {err}",
            path.display()
        )),
    }
}

fn sync_dir(dir: &Path) -> Result<(), String> {
    let fd = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| {
        format!(
            "cannot open directory {} for sync: {}",
            dir.display(),
            io::Error::from(err)
        )
    })?;

    rustix::fs::fsync(&fd).map_err(|err| {
        format!(
            "cannot sync directory {}: {}",
            dir.display(),
            io::Error::from(err)
        )
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorMode, IconMode, ThemeKind};
    use std::os::unix::fs::symlink;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "dockenk-config-test-{name}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn default_path_prefers_absolute_xdg_and_ignores_relative() {
        assert_eq!(
            default_config_path_from(
                Some(OsStr::new("/xdg/base")),
                Some(OsStr::new("/home/user"))
            ),
            Some(PathBuf::from("/xdg/base/dockenk/config.toml"))
        );

        assert_eq!(
            default_config_path_from(
                Some(OsStr::new("relative/xdg")),
                Some(OsStr::new("/home/user"))
            ),
            Some(PathBuf::from("/home/user/.config/dockenk/config.toml"))
        );

        assert_eq!(
            default_config_path_from(Some(OsStr::new("")), Some(OsStr::new("/home/user"))),
            Some(PathBuf::from("/home/user/.config/dockenk/config.toml"))
        );

        assert_eq!(
            default_config_path_from(Some(OsStr::new("rel")), Some(OsStr::new("relhome"))),
            None
        );
    }

    #[test]
    fn parse_valid_and_rejects_unknown_keys_and_bad_values() {
        let p = Path::new("/tmp/config.toml");

        let valid = parse(
            "theme = \"light\"\ncolors = \"256\"\nicons = \"unicode\"\nhost = \"unix:///var/run/docker.sock\"\n",
            p,
        )
        .unwrap();
        assert_eq!(valid.options.theme, ThemeKind::Light);
        assert_eq!(valid.options.colors, ColorMode::Ansi256);
        assert_eq!(valid.options.icons, IconMode::Unicode);
        assert_eq!(valid.host.as_deref(), Some("unix:///var/run/docker.sock"));

        assert!(parse("extra = \"x\"\n", p).is_err());
        assert!(parse("[extra]\ntheme = \"dark\"\n", p).is_err());
        assert!(parse("icons = 42\n", p).is_err());
        assert!(parse("theme = \"neon\"\n", p).is_err());
        assert!(parse("host = \"\"\n", p).is_err());
    }

    #[test]
    fn load_enforces_size_limit_utf8_and_regular_file_without_blocking() {
        let dir = TestDir::new("load-limits");

        let exact_path = dir.path().join("exact.toml");
        let mut bytes = b"theme = \"light\"\n".to_vec();
        bytes.resize(MAX_CONFIG_BYTES as usize, b' ');
        fs::write(&exact_path, bytes).unwrap();
        assert_eq!(load(&exact_path).unwrap().options.theme, ThemeKind::Light);

        let over_path = dir.path().join("over.toml");
        fs::write(&over_path, vec![b' '; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(load(&over_path).is_err());

        let bad_utf8 = dir.path().join("bad_utf8.toml");
        fs::write(&bad_utf8, [0xff, 0xfe, b'\n']).unwrap();
        assert!(load(&bad_utf8).is_err());

        assert!(load(dir.path()).is_err());

        let fifo_path = dir.path().join("pipe.toml");
        rustix::fs::mkfifoat(rustix::fs::CWD, &fifo_path, Mode::from_bits_truncate(0o600)).unwrap();
        assert!(load(&fifo_path).is_err());
    }

    #[test]
    fn load_default_at_returns_none_when_missing() {
        let dir = TestDir::new("missing");
        let missing = dir.path().join("dockenk/config.toml");
        assert_eq!(load_default_at(&missing).unwrap(), None);
    }

    #[test]
    fn save_atomic_writes_0600_and_round_trips() {
        let dir = TestDir::new("save-ok");
        let cfg_path = dir.path().join("dockenk/config.toml");

        let cfg = UserConfig {
            options: Options {
                theme: ThemeKind::Light,
                colors: ColorMode::Truecolor,
                icons: IconMode::Ascii,
            },
            host: Some("unix:///run/user/1000/docker.sock".to_string()),
        };

        save_atomic(&cfg_path, &cfg).unwrap();
        let mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let loaded = load(&cfg_path).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn save_atomic_refuses_symlinks_hardlinks_and_directories() {
        let dir = TestDir::new("save-unsafe");

        let real = dir.path().join("real.toml");
        fs::write(&real, b"sentinel\n").unwrap();
        let link = dir.path().join("link.toml");
        symlink(&real, &link).unwrap();

        assert!(save_atomic(&link, &UserConfig::default()).is_err());
        assert_eq!(fs::read(&real).unwrap(), b"sentinel\n");

        let hard_a = dir.path().join("hard_a.toml");
        let hard_b = dir.path().join("hard_b.toml");
        fs::write(&hard_a, b"theme = \"dark\"\n").unwrap();
        fs::hard_link(&hard_a, &hard_b).unwrap();
        assert!(save_atomic(&hard_a, &UserConfig::default()).is_err());
        assert_eq!(fs::read(&hard_b).unwrap(), b"theme = \"dark\"\n");

        let subdir = dir.path().join("subdir");
        fs::create_dir(&subdir).unwrap();
        assert!(save_atomic(&subdir, &UserConfig::default()).is_err());
    }
}
