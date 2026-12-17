//! Self-update for the `donk` binary.
//!
//! Downloads the raw Linux x86_64 binary asset and its SHA-256 checksum from
//! GitHub Releases, verifies the digest, then atomically replaces the running
//! executable. No shell command, archive extraction, or config mutation.
//!
//! Environment overrides (documented for tests and forks):
//! - `DOCKENK_UPDATE_REPO` — `OWNER/REPO` (default `munMisbah/dockenk`)
//! - `DOCKENK_UPDATE_API`  — latest-release JSON endpoint
//! - `GITHUB_TOKEN` / `GH_TOKEN` — token for private repositories
//! - `DOCKENK_UPDATE_TARGET` — replacement path override (tests only)

use std::{
    env,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::logs::sanitize_untrusted_text;

const DEFAULT_REPO: &str = "munMisbah/dockenk";
const BINARY_ASSET: &str = "donk-linux-x86_64";
const CHECKSUM_ASSET: &str = "donk-linux-x86_64.sha256";
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    #[serde(default)]
    url: Option<String>,
    browser_download_url: String,
}

/// Runs the update flow. With `check_only`, prints availability and exits.
pub fn run(check_only: bool) -> Result<(), String> {
    let current = env!("CARGO_PKG_VERSION");
    let repo = env::var("DOCKENK_UPDATE_REPO").unwrap_or_else(|_| DEFAULT_REPO.to_string());
    let api = env::var("DOCKENK_UPDATE_API")
        .unwrap_or_else(|_| format!("https://api.github.com/repos/{repo}/releases/latest"));
    let agent = ureq::AgentBuilder::new()
        .user_agent(concat!("donk/", env!("CARGO_PKG_VERSION")))
        .build();

    let release = get_json(&agent, &api)?;
    let tag = sanitize_untrusted_text(&release.tag_name);
    let latest = tag.trim_start_matches('v');
    if !version_is_newer(latest, current) {
        println!("donk {current} sudah versi terbaru (release {tag})");
        return Ok(());
    }
    println!("Update tersedia: {current} -> {latest}");
    if check_only {
        return Ok(());
    }

    let binary_url = asset_url(&release, BINARY_ASSET)?;
    let checksum_url = asset_url(&release, CHECKSUM_ASSET)?;
    let checksum = get_asset_text(&agent, &checksum_url)?;
    let expected = parse_checksum(&checksum, BINARY_ASSET)?;
    let bytes = get_bytes(&agent, &binary_url, MAX_ARCHIVE_BYTES)?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        return Err(format!(
            "checksum tidak cocok untuk {BINARY_ASSET}: expected {expected}, got {actual}"
        ));
    }

    let target = env::var_os("DOCKENK_UPDATE_TARGET")
        .map(PathBuf::from)
        .map(Ok)
        .unwrap_or_else(|| {
            env::current_exe().map_err(|e| format!("tidak dapat menemukan binary aktif: {e}"))
        })?;
    replace_binary(&target, &bytes)?;
    println!(
        "donk diperbarui ke {latest} di {}. Jalankan ulang donk.",
        target.display().to_string().escape_default()
    );
    Ok(())
}

fn token() -> Option<String> {
    env::var("GITHUB_TOKEN")
        .or_else(|_| env::var("GH_TOKEN"))
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn request(agent: &ureq::Agent, url: &str, accept: &str) -> Result<ureq::Response, String> {
    let mut req = agent
        .get(url)
        .set("Accept", accept)
        .set("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = token() {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    req.call().map_err(|err| match err {
        ureq::Error::Status(code, _) => format!("HTTP {code} saat mengakses {url}"),
        ureq::Error::Transport(err) => format!("koneksi gagal ke {url}: {err}"),
    })
}

fn get_json(agent: &ureq::Agent, url: &str) -> Result<Release, String> {
    let text = get_text(agent, url)?;
    serde_json::from_str(&text).map_err(|err| format!("respons release tidak valid: {err}"))
}

fn get_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    request(agent, url, "application/vnd.github+json")?
        .into_string()
        .map_err(|err| format!("gagal membaca respons {url}: {err}"))
}

fn get_asset_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let bytes = get_bytes(agent, url, 4096)?;
    String::from_utf8(bytes).map_err(|_| format!("respons checksum bukan UTF-8: {url}"))
}

fn get_bytes(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut reader = request(agent, url, "application/octet-stream")?
        .into_reader()
        .take(limit.saturating_add(1));
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|err| format!("gagal mengunduh {url}: {err}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("unduhan melebihi batas {limit} byte"));
    }
    Ok(bytes)
}

fn asset_url(release: &Release, name: &str) -> Result<String, String> {
    release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .map(|asset| {
            // The API asset URL requires auth and answers with a short-lived
            // redirect; the browser URL is public-only and 404s on private repos.
            asset
                .url
                .clone()
                .unwrap_or_else(|| asset.browser_download_url.clone())
        })
        .ok_or_else(|| format!("release {} tidak memiliki aset {name}", release.tag_name))
}

fn parse_checksum(text: &str, expected_name: &str) -> Result<String, String> {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| "file checksum kosong".to_string())?;
    let mut parts = line.split_whitespace();
    let digest = parts.next().unwrap_or_default().to_ascii_lowercase();
    let name = parts.next().unwrap_or_default().trim_start_matches('*');
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("format checksum tidak valid".to_string());
    }
    if !name.is_empty() && name != expected_name {
        return Err(format!("checksum untuk {name}, bukan {expected_name}"));
    }
    Ok(digest)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Numeric SemVer comparison; pre-release suffixes are ignored (0.1.0-rc = 0.1.0).
fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let core = value.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn version_is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(latest), Some(current)) => latest > current,
        (Some(_), None) => true,
        _ => false,
    }
}

fn replace_binary(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "binary aktif tidak memiliki direktori induk".to_string())?;
    let tmp = parent.join(format!(".donk-update-{}", process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(&tmp)
            .map_err(|err| format!("tidak dapat menulis {}: {err}", tmp.display()))?;
        file.write_all(bytes)
            .map_err(|err| format!("gagal menulis binary baru: {err}"))?;
        file.sync_all()
            .map_err(|err| format!("gagal sinkronisasi binary baru: {err}"))?;
        drop(file);
        fs::rename(&tmp, target)
            .map_err(|err| format!("tidak dapat mengganti {}: {err}", target.display()))?;
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_orders_numeric_components() {
        assert!(version_is_newer("0.2.0", "0.1.9"));
        assert!(version_is_newer("v1.0.0", "0.9.9"));
        assert!(!version_is_newer("0.1.0", "0.1.0"));
        assert!(!version_is_newer("0.0.9", "0.1.0"));
        assert!(version_is_newer("1.0.0-rc.1", "0.9.9"));
        assert!(!version_is_newer("banana", "0.1.0"));
    }

    #[test]
    fn checksum_parser_accepts_sha256sum_format_and_rejects_mismatch() {
        let digest = sha256_hex(b"donk");
        assert_eq!(
            parse_checksum(&format!("{digest}  donk-linux-x86_64\n"), BINARY_ASSET).unwrap(),
            digest
        );
        assert_eq!(
            parse_checksum(&format!("{digest} *donk-linux-x86_64"), BINARY_ASSET).unwrap(),
            digest
        );
        assert!(parse_checksum("not-a-digest  donk-linux-x86_64", BINARY_ASSET).is_err());
        assert!(parse_checksum(&format!("{digest}  other"), BINARY_ASSET).is_err());
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn replacement_is_atomic_and_preserves_executable_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = env::temp_dir().join(format!("donk-update-test-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let target = dir.join("donk");
        fs::write(&target, b"old").unwrap();
        replace_binary(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert!(!dir.join(format!(".donk-update-{}", process::id())).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
