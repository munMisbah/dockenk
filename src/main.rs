use std::{env, ffi::OsString, io, path::PathBuf, process::ExitCode, time::Duration};

use tokio::sync::mpsc;

use dockenk::{
    app::App,
    config::{self, UserConfig},
    docker::{BackendCommand, BackendEvent, spawn_docker_worker},
    help,
    input::{InputDecoder, InputEvent},
    terminal::{
        TerminalSession, ensure_interactive_tty, install_panic_hook, use_theme_color_policy,
    },
    theme::{ColorMode, IconMode, Options, ThemeKind},
    ui,
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct CliOverrides {
    theme: Option<ThemeKind>,
    colors: Option<ColorMode>,
    icons: Option<IconMode>,
    host: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ConfigSource {
    Default,
    Explicit(PathBuf),
    Disabled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Command {
    Help,
    Version,
    Update {
        check: bool,
    },
    Run {
        overrides: CliOverrides,
        config_source: ConfigSource,
        save_config: bool,
    },
}

fn apply_option(overrides: &mut CliOverrides, name: &str, value: &str) -> Result<(), String> {
    match name {
        "--theme" => {
            overrides.theme = Some(
                value
                    .parse::<ThemeKind>()
                    .map_err(|e| format!("invalid --theme '{value}': {e}"))?,
            );
        }
        "--colors" | "--color" => {
            overrides.colors = Some(
                value
                    .parse::<ColorMode>()
                    .map_err(|e| format!("invalid {name} '{value}': {e}"))?,
            );
        }
        "--icons" => {
            overrides.icons = Some(
                value
                    .parse::<IconMode>()
                    .map_err(|e| format!("invalid --icons '{value}': {e}"))?,
            );
        }
        "--host" => {
            if value.trim().is_empty() {
                return Err("--host requires a non-empty URI".to_string());
            }
            overrides.host = Some(value.to_string());
        }
        _ => return Err(format!("unknown option '{name}'; use --help")),
    }
    Ok(())
}

fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let mut overrides = CliOverrides::default();
    let mut explicit_config: Option<PathBuf> = None;
    let mut no_config = false;
    let mut save_config = false;

    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        if arg == "--version" || arg == "-V" {
            return Ok(Command::Version);
        }
        if arg == "update" {
            let mut check = false;
            for next in args.by_ref() {
                match next.to_str() {
                    Some("--check") => check = true,
                    Some("--help" | "-h") => return Ok(Command::Help),
                    Some(other) => {
                        return Err(format!("unknown option '{other}' for update; use --check"));
                    }
                    None => return Err("invalid update option".to_string()),
                }
            }
            return Ok(Command::Update { check });
        }
        if arg == "--no-config" {
            no_config = true;
            continue;
        }
        if arg == "--save-config" {
            save_config = true;
            continue;
        }
        if arg == "--config" {
            let value = args
                .next()
                .ok_or_else(|| "--config requires a path".to_string())?;
            if value.is_empty() {
                return Err("--config requires a path".to_string());
            }
            if explicit_config.is_some() {
                return Err("only one --config path is supported".to_string());
            }
            explicit_config = Some(PathBuf::from(value));
            continue;
        }

        if let Some((name, value)) = arg.to_str().and_then(|s| s.split_once('='))
            && name.starts_with("--")
        {
            if name == "--config" {
                if value.is_empty() {
                    return Err("--config requires a path".to_string());
                }
                if explicit_config.is_some() {
                    return Err("only one --config path is supported".to_string());
                }
                explicit_config = Some(PathBuf::from(value));
                continue;
            }
            apply_option(&mut overrides, name, value)?;
            continue;
        }

        if arg == "--theme"
            || arg == "--colors"
            || arg == "--color"
            || arg == "--icons"
            || arg == "--host"
        {
            let name = arg.to_str().expect("ASCII flag");
            let value = args
                .next()
                .ok_or_else(|| format!("{name} requires a value; use --help"))?;
            let value_str = value
                .to_str()
                .ok_or_else(|| format!("{name} value must be valid UTF-8"))?;
            apply_option(&mut overrides, name, value_str)?;
            continue;
        }

        return Err(format!(
            "unexpected argument '{}'; use --help",
            arg.to_string_lossy().escape_default()
        ));
    }

    if no_config && explicit_config.is_some() {
        return Err("cannot combine --config with --no-config".to_string());
    }
    if save_config && no_config {
        return Err("cannot combine --save-config with --no-config".to_string());
    }

    let config_source = if no_config {
        ConfigSource::Disabled
    } else if let Some(path) = explicit_config {
        ConfigSource::Explicit(path)
    } else {
        ConfigSource::Default
    };

    Ok(Command::Run {
        overrides,
        config_source,
        save_config,
    })
}

fn load_base_config(source: &ConfigSource) -> Result<(Option<PathBuf>, UserConfig), String> {
    match source {
        ConfigSource::Disabled => Ok((None, UserConfig::default())),
        ConfigSource::Explicit(path) => {
            if path.exists() {
                let cfg = config::load(path)?;
                Ok((Some(path.clone()), cfg))
            } else {
                Ok((Some(path.clone()), UserConfig::default()))
            }
        }
        ConfigSource::Default => match config::load_default()? {
            Some((path, cfg)) => Ok((Some(path), cfg)),
            None => Ok((config::default_config_path(), UserConfig::default())),
        },
    }
}

fn merge_config(
    base: UserConfig,
    overrides: &CliOverrides,
    env_host: Option<String>,
) -> (Options, Option<String>) {
    let options = Options {
        theme: overrides.theme.unwrap_or(base.options.theme),
        colors: overrides.colors.unwrap_or(base.options.colors),
        icons: overrides.icons.unwrap_or(base.options.icons),
    };

    // Host precedence (SECURITY.md Section 2): --host > DOCKER_HOST > config.toml > default socket.
    let env_host = env_host.filter(|host| !host.trim().is_empty());
    let host = overrides.host.clone().or(env_host).or(base.host);

    (options, host)
}

fn run_tui(
    options: Options,
    config_path: Option<PathBuf>,
    no_config: bool,
    host: Option<String>,
) -> io::Result<()> {
    // Reject non-TTY before entering raw mode or starting workers.
    ensure_interactive_tty()?;
    install_panic_hook();
    use_theme_color_policy();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let (cmd_tx, cmd_rx) = mpsc::channel::<BackendCommand>(128);
    let (evt_tx, mut evt_rx) = mpsc::channel::<BackendEvent>(512);

    {
        let _rt_guard = runtime.enter();
        spawn_docker_worker(host.clone(), cmd_rx, evt_tx);
    }

    let mut session = TerminalSession::enter()?;
    let mut app = App::new(options, config_path, no_config, host, Some(cmd_tx.clone()));

    let mut last_size = session.size()?;
    app.handle_resize(last_size.width, last_size.height);

    let mut decoder = InputDecoder::new();
    let mut dirty = true;

    let loop_result: io::Result<()> = loop {
        if let Some(_sig) = session.pending_signal() {
            break Ok(());
        }

        if session.take_resize() {
            match session.size() {
                Ok(new_size) => {
                    last_size = new_size;
                    app.handle_resize(new_size.width, new_size.height);
                    dirty = true;
                }
                Err(err) => break Err(err),
            }
        }

        // Batch-drain up to 256 backend events per tick to prevent UI starvation under log floods.
        for _ in 0..256 {
            match evt_rx.try_recv() {
                Ok(evt) => {
                    app.apply_backend_event(evt);
                    dirty = true;
                }
                Err(_) => break,
            }
        }

        if dirty {
            if let Err(err) = session.draw(|frame| ui::draw(frame, &mut app)) {
                break Err(err);
            }
            dirty = false;
        }

        if let Some(text) = app.take_clipboard_request()
            && session.copy_to_clipboard(&text).is_err()
        {
            app.status_message =
                "Clipboard copy failed (terminal may not support OSC 52)".to_string();
            app.status_is_error = true;
            dirty = true;
        }

        if app.should_quit {
            break Ok(());
        }

        match decoder.poll(Duration::from_millis(16)) {
            Ok(Some(first_event)) => {
                handle_input_event(&mut app, first_event);
                dirty = true;
                for _ in 0..64 {
                    if app.should_quit {
                        break;
                    }
                    let Some(next_event) = decoder.next_event() else {
                        break;
                    };
                    handle_input_event(&mut app, next_event);
                }
            }
            Ok(None) => {
                // Fallback size check in case SIGWINCH was coalesced or missed.
                if let Ok(cur_size) = session.size()
                    && cur_size != last_size
                {
                    last_size = cur_size;
                    app.handle_resize(cur_size.width, cur_size.height);
                    dirty = true;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                break Ok(());
            }
            Err(err) => break Err(err),
        }
    };

    // Ensure PTY sessions and Docker backend shut down cleanly.
    for cid in app.pty_sessions.keys().cloned().collect::<Vec<_>>() {
        let _ = cmd_tx.try_send(BackendCommand::ClosePty { container_id: cid });
    }
    let _ = cmd_tx.try_send(BackendCommand::Shutdown);

    let restore_result = session.restore();
    runtime.shutdown_timeout(Duration::from_millis(250));

    loop_result?;
    restore_result
}

fn handle_input_event(app: &mut App, event: InputEvent) {
    match event {
        InputEvent::Key(key) => app.handle_key(key),
        InputEvent::Mouse(mouse) => app.handle_mouse(mouse),
        InputEvent::Paste(text) => app.handle_paste(&text),
        InputEvent::PasteRejected => {
            app.status_message =
                "Bracketed paste rejected (exceeded 1 MiB or invalid UTF-8)".to_string();
            app.status_is_error = true;
        }
        InputEvent::PendingEscape => app.set_pending_escape(true),
        InputEvent::ResumedEscape => app.set_pending_escape(false),
    }
}

fn main() -> ExitCode {
    let command = match parse_args(env::args_os().skip(1)) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("donk: {err}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        Command::Help => {
            print!("{}", help::cli_help_text());
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("donk {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Command::Update { check } => match dockenk::update::run(check) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("donk: {}", err.escape_default());
                ExitCode::FAILURE
            }
        },
        Command::Run {
            overrides,
            config_source,
            save_config,
        } => {
            let (config_path, base_cfg) = match load_base_config(&config_source) {
                Ok(pair) => pair,
                Err(err) => {
                    eprintln!("donk: {}", err.escape_default());
                    return ExitCode::FAILURE;
                }
            };

            if save_config {
                let (options, host) = merge_config(base_cfg, &overrides, None);
                let Some(path) = config_path else {
                    eprintln!(
                        "donk: cannot determine config path (set XDG_CONFIG_HOME, HOME, or --config)"
                    );
                    return ExitCode::FAILURE;
                };
                let to_save = UserConfig { options, host };
                match config::save_atomic(&path, &to_save) {
                    Ok(()) => {
                        println!(
                            "saved preferences to {}",
                            path.display().to_string().escape_default()
                        );
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("donk: {}", err.escape_default());
                        ExitCode::FAILURE
                    }
                }
            } else {
                let (options, host) =
                    merge_config(base_cfg, &overrides, env::var("DOCKER_HOST").ok());
                let no_config = config_source == ConfigSource::Disabled;
                match run_tui(options, config_path, no_config, host) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(err) => {
                        eprintln!("donk: {}", err.to_string().escape_default());
                        ExitCode::FAILURE
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn parses_update_check_subcommand() {
        assert_eq!(
            parse(&["update"]).unwrap(),
            Command::Update { check: false }
        );
        assert_eq!(
            parse(&["update", "--check"]).unwrap(),
            Command::Update { check: true }
        );
        assert!(parse(&["update", "--bogus"]).is_err());
    }

    #[test]
    fn parses_help_and_version_flags() {
        assert_eq!(parse(&["--help"]).unwrap(), Command::Help);
        assert_eq!(parse(&["-h"]).unwrap(), Command::Help);
        assert_eq!(parse(&["--version"]).unwrap(), Command::Version);
        assert_eq!(parse(&["-V"]).unwrap(), Command::Version);
    }

    #[test]
    fn parses_all_cli_options_including_color_alias() {
        let cmd = parse(&[
            "--host",
            "unix:///run/docker.sock",
            "--theme=light",
            "--color",
            "256",
            "--icons=unicode",
            "--config=/tmp/dkn.toml",
            "--save-config",
        ])
        .unwrap();

        assert_eq!(
            cmd,
            Command::Run {
                overrides: CliOverrides {
                    theme: Some(ThemeKind::Light),
                    colors: Some(ColorMode::Ansi256),
                    icons: Some(IconMode::Unicode),
                    host: Some("unix:///run/docker.sock".to_string()),
                },
                config_source: ConfigSource::Explicit(PathBuf::from("/tmp/dkn.toml")),
                save_config: true,
            }
        );

        let cmd2 = parse(&["--colors=none", "--icons", "ascii", "--no-config"]).unwrap();
        assert_eq!(
            cmd2,
            Command::Run {
                overrides: CliOverrides {
                    theme: None,
                    colors: Some(ColorMode::None),
                    icons: Some(IconMode::Ascii),
                    host: None,
                },
                config_source: ConfigSource::Disabled,
                save_config: false,
            }
        );
    }

    #[test]
    fn rejects_invalid_and_conflicting_cli_flags() {
        assert!(parse(&["--config", "a.toml", "--no-config"]).is_err());
        assert!(parse(&["--save-config", "--no-config"]).is_err());
        assert!(parse(&["--config", "a.toml", "--config", "b.toml"]).is_err());
        assert!(parse(&["--config="]).is_err());
        assert!(parse(&["--theme", "neon"]).is_err());
        assert!(parse(&["--colors", "rainbow"]).is_err());
        assert!(parse(&["--icons", "emoji"]).is_err());
        assert!(parse(&["--host", ""]).is_err());
        assert!(parse(&["--unknown"]).is_err());
    }

    #[test]
    fn host_sources_preserve_cli_environment_and_config_precedence() {
        for (cli, environment, configured, expected) in [
            (
                Some("https://selected:2376"),
                Some("http://other:2375"),
                Some("unix:///other.sock"),
                Some("https://selected:2376"),
            ),
            (
                None,
                Some("https://environment:2376"),
                Some("unix:///other.sock"),
                Some("https://environment:2376"),
            ),
            (
                None,
                Some("  "),
                Some("https://configured:2376"),
                Some("https://configured:2376"),
            ),
            (
                None,
                None,
                Some("https://configured:2376"),
                Some("https://configured:2376"),
            ),
            (
                None,
                Some("https://environment:2376"),
                None,
                Some("https://environment:2376"),
            ),
            (None, None, None, None),
        ] {
            let overrides = CliOverrides {
                host: cli.map(str::to_string),
                ..CliOverrides::default()
            };
            let base = UserConfig {
                host: configured.map(str::to_string),
                ..UserConfig::default()
            };
            let (_, actual) = merge_config(base, &overrides, environment.map(str::to_string));
            assert_eq!(actual.as_deref(), expected);
        }
    }
}
