//! Opt-in integration tests against a real, explicitly selected Unix Docker socket.
//! CI pulls the fixture images and runs this target with `--ignored --test-threads=1`.

use std::{
    collections::HashMap,
    error::Error,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bollard::{
    Docker,
    container::{Config, CreateContainerOptions, RemoveContainerOptions},
    models::HostConfig,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dockenk::{
    app::{App, DestructiveKind, Modal},
    chrome::{floating_pty_modal_rect, inner},
    compose::ExplorerItem,
    docker::{BackendCommand, BackendEvent, spawn_docker_worker},
    logs::sanitize_untrusted_text,
    theme::Options,
    ui,
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use tokio::sync::mpsc;

#[path = "docker_live/resources.rs"]
mod resource_tests;

const LABEL: &str = "io.dockenk.test-run";
const SH_IMAGE: &str = "alpine:3.23";
const BASH_IMAGE: &str = "debian:bookworm-slim";
const WAIT: Duration = Duration::from_secs(15);
const FIXTURE_COMMAND: &str = "printf 'LOG_%s_READY\\n' DOCKENK; \
    printf '\\033]52;c;Tk9UX0FfU0VDUkVU\\007SAFE_%s_LOG\\n' DOCKENK; \
    trap 'exit 0' TERM INT; while :; do sleep 1; done";

type TestError = Box<dyn Error + Send + Sync>;
type TestResult<T = ()> = Result<T, TestError>;

fn connect(endpoint: &str) -> TestResult<Docker> {
    let socket = endpoint
        .strip_prefix("unix://")
        .filter(|socket| Path::new(socket).is_absolute())
        .ok_or("DOCKENK_TEST_DOCKER_HOST must be an absolute unix:// socket URI")?;
    Ok(Docker::connect_with_unix(
        socket,
        10,
        bollard::API_DEFAULT_VERSION,
    )?)
}

struct Fixtures {
    docker: Docker,
    endpoint: String,
    run_id: String,
    ids: Vec<String>,
    networks: Vec<String>,
    volumes: Vec<String>,
}

impl Fixtures {
    async fn connect() -> TestResult<Self> {
        let endpoint = std::env::var("DOCKENK_TEST_DOCKER_HOST")
            .unwrap_or_else(|_| "unix:///var/run/docker.sock".to_string());
        let docker = connect(&endpoint)?;
        if let Err(error) = docker.version().await {
            return Err(format!(
                "Real Docker integration tests need access to {endpoint}; no sudo or permission changes are attempted: {error}"
            )
            .into());
        }
        let run_id = std::env::var("DOCKENK_TEST_RUN_ID").unwrap_or_else(|_| {
            format!(
                "local-{}-{:x}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            )
        });
        Ok(Self {
            docker,
            endpoint,
            run_id,
            ids: Vec::new(),
            networks: Vec::new(),
            volumes: Vec::new(),
        })
    }

    async fn container(
        &mut self,
        image: &str,
        start: bool,
        resources: Option<(&str, &str)>,
    ) -> TestResult<String> {
        self.docker.inspect_image(image).await.map_err(|error| {
            format!("Pull fixture image {image} before running these tests: {error}")
        })?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "donk-live-{:x}-{}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let created = self
            .docker
            .create_container(
                Some(CreateContainerOptions {
                    name,
                    platform: None,
                }),
                Config {
                    image: Some(image.to_string()),
                    cmd: Some(vec![
                        "/bin/sh".to_string(),
                        "-c".to_string(),
                        FIXTURE_COMMAND.to_string(),
                    ]),
                    env: Some(vec![
                        "HISTFILE=/dev/null".to_string(),
                        "DONK_TEST_TOKEN=live-fixture-not-a-credential".to_string(),
                    ]),
                    labels: Some(HashMap::from([(LABEL.to_string(), self.run_id.clone())])),
                    host_config: Some(HostConfig {
                        network_mode: Some(
                            resources
                                .map(|(network, _)| network)
                                .unwrap_or("none")
                                .to_string(),
                        ),
                        binds: resources
                            .map(|(_, volume)| vec![format!("{volume}:/fixture-volume:ro")]),
                        readonly_rootfs: Some(true),
                        cap_drop: Some(vec!["ALL".to_string()]),
                        security_opt: Some(vec!["no-new-privileges:true".to_string()]),
                        memory: Some(64 * 1024 * 1024),
                        pids_limit: Some(64),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .await?;
        self.ids.push(created.id.clone());
        if start {
            self.docker
                .start_container::<String>(&created.id, None)
                .await?;
        }
        Ok(created.id)
    }

    async fn cleanup(&mut self) -> TestResult {
        while let Some(id) = self.ids.last() {
            self.docker
                .remove_container(
                    id,
                    Some(RemoveContainerOptions {
                        force: true,
                        v: true,
                        ..Default::default()
                    }),
                )
                .await?;
            self.ids.pop();
        }
        while let Some(name) = self.volumes.last() {
            self.docker.remove_volume(name, None).await?;
            self.volumes.pop();
        }
        while let Some(id) = self.networks.last() {
            self.docker.remove_network(id).await?;
            self.networks.pop();
        }
        Ok(())
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        if self.ids.is_empty() && self.networks.is_empty() && self.volumes.is_empty() {
            return;
        }
        let endpoint = self.endpoint.clone();
        let ids = std::mem::take(&mut self.ids);
        let networks = std::mem::take(&mut self.networks);
        let volumes = std::mem::take(&mut self.volumes);
        // Cleanup must also finish during a test panic; do not depend on its dying Tokio runtime.
        let cleanup = std::thread::spawn(move || -> TestResult {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                let docker = connect(&endpoint)?;
                for id in ids {
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        docker.remove_container(
                            &id,
                            Some(RemoveContainerOptions {
                                force: true,
                                v: true,
                                ..Default::default()
                            }),
                        ),
                    )
                    .await??;
                }
                for name in volumes {
                    tokio::time::timeout(Duration::from_secs(5), docker.remove_volume(&name, None))
                        .await??;
                }
                for id in networks {
                    tokio::time::timeout(Duration::from_secs(5), docker.remove_network(&id))
                        .await??;
                }
                Ok(())
            })
        })
        .join();
        match cleanup {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!(
                "Docker fixture cleanup failed: {}",
                sanitize_untrusted_text(&error.to_string())
            ),
            Err(_) => eprintln!("Docker fixture cleanup thread panicked"),
        }
    }
}

struct Harness {
    app: App,
    commands: mpsc::Sender<BackendCommand>,
    events: mpsc::Receiver<BackendEvent>,
}

impl Harness {
    fn new(endpoint: &str) -> Self {
        let (commands, command_rx) = mpsc::channel(128);
        let (event_tx, events) = mpsc::channel(512);
        spawn_docker_worker(Some(endpoint.to_string()), command_rx, event_tx);
        let mut app = App::new(
            Options::default(),
            None,
            true,
            Some(endpoint.to_string()),
            Some(commands.clone()),
        );
        app.handle_resize(120, 36);
        Self {
            app,
            commands,
            events,
        }
    }

    fn key(&mut self, code: KeyCode) {
        self.app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(&mut self, character: char) {
        self.app.handle_key(KeyEvent::new(
            KeyCode::Char(character),
            KeyModifiers::CONTROL,
        ));
    }

    async fn wait_for(
        &mut self,
        description: &str,
        mut predicate: impl FnMut(&App) -> bool,
    ) -> TestResult {
        let result = tokio::time::timeout(WAIT, async {
            while !predicate(&self.app) {
                let event = self.events.recv().await.ok_or("Docker worker closed")?;
                if let BackendEvent::DaemonError { message, .. } = &event {
                    return Err(format!("Docker worker disconnected: {message}").into());
                }
                self.app.apply_backend_event(event);
            }
            Ok::<(), TestError>(())
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => Err(format!(
                "Timed out waiting for {description}; last status: {}",
                self.app.status_message
            )
            .into()),
        }
    }

    async fn select(&mut self, id: &str) -> TestResult {
        self.wait_for("fixture inventory", |app| {
            app.containers.iter().any(|container| container.id == id)
        })
        .await?;
        self.key(KeyCode::Char('1'));
        self.key(KeyCode::Home);
        for _ in 0..=self.app.explorer_items.len() {
            if matches!(
                self.app.explorer_items.get(self.app.explorer_selected),
                Some(ExplorerItem::Container(index)) if self.app.containers[*index].id == id
            ) && self.app.selected_container_id.as_deref() == Some(id)
            {
                return Ok(());
            }
            self.key(KeyCode::Down);
        }
        Err("Could not select the owned fixture container; no action was sent".into())
    }

    fn screen(&mut self) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        terminal
            .draw(|frame| ui::draw(frame, &mut self.app))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn pty_text(app: &App, id: &str) -> String {
        app.pty_sessions
            .get(id)
            .map(|session| session.parser.screen().contents())
            .unwrap_or_default()
    }

    async fn pty_command(&mut self, id: &str, command: &str, expected: &str) -> TestResult {
        self.app.handle_paste(command);
        self.key(KeyCode::Enter);
        self.wait_for("PTY command result", |app| {
            Self::pty_text(app, id).contains(expected)
        })
        .await
    }

    async fn assert_pty_size(&mut self, id: &str, phase: usize) -> TestResult {
        let viewport = inner(floating_pty_modal_rect(self.app.current_terminal_area()).unwrap());
        let expected = format!("VIEW_{phase}_SIZE {} {}", viewport.height, viewport.width);
        let command = format!("printf 'VIEW_{phase}_%s ' SIZE; stty size");
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            self.app.handle_paste(&command);
            self.key(KeyCode::Enter);
            let probe = tokio::time::timeout(
                Duration::from_millis(200),
                self.wait_for("exec PTY size", |app| {
                    Self::pty_text(app, id).contains(&expected)
                }),
            )
            .await;
            if let Ok(result) = probe {
                result?;
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("Docker exec PTY did not resize to {expected}").into());
            }
        }
    }

    async fn shutdown(mut self) -> TestResult {
        self.commands.send(BackendCommand::Shutdown).await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.events.recv().await.is_some() {}
        })
        .await?;
        Ok(())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.commands.try_send(BackendCommand::Shutdown);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a real Unix Docker socket and pulled fixture images; Linux CI runs this explicitly"]
async fn selected_container_lifecycle_streams_and_inspector_match_daemon() -> TestResult {
    let mut fixtures = Fixtures::connect().await?;
    let id = fixtures.container(SH_IMAGE, false, None).await?;
    let mut harness = Harness::new(&fixtures.endpoint);
    harness.select(&id).await?;
    harness.key(KeyCode::Char('s'));
    harness
        .wait_for(
            "live stats, logs and inspect after starting the selected container",
            |app| {
                app.stats.current.pids > 0
                    && app.stats.current.mem_used_bytes > 0
                    && app
                        .logs
                        .visible_lines()
                        .iter()
                        .any(|line| line.raw_sanitized.contains("SAFE_DOCKENK_LOG"))
                    && app.inspect.container_id == id
            },
        )
        .await?;
    assert!(harness.app.stats.current.cpu_percent.is_finite());
    assert!(
        harness
            .app
            .logs
            .visible_lines()
            .iter()
            .all(|line| !line.raw_sanitized.contains('\x1b'))
    );
    assert!(
        harness
            .app
            .inspect
            .env_vars
            .iter()
            .any(|entry| { entry.key == "DONK_TEST_TOKEN" && entry.is_sensitive })
    );
    assert!(
        !harness
            .app
            .inspect_lines()
            .join("\n")
            .contains("live-fixture-not-a-credential")
    );

    let generation = harness.app.selection_gen;
    harness.key(KeyCode::Char('r'));
    harness
        .wait_for("fresh telemetry after restart", |app| {
            app.selection_gen != generation && app.stats.current.pids > 0
        })
        .await?;
    harness.key(KeyCode::Char('x'));
    harness
        .wait_for("stopped container inventory", |app| {
            app.containers
                .iter()
                .any(|container| container.id == id && container.state == "exited")
                && app.stats.current.pids == 0
        })
        .await?;
    let generation = harness.app.selection_gen;
    fixtures.docker.start_container::<String>(&id, None).await?;
    harness
        .wait_for("external start refreshes selected telemetry", |app| {
            app.selection_gen != generation && app.stats.current.pids > 0
        })
        .await?;
    harness.shutdown().await?;
    fixtures.cleanup().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a real Unix Docker socket and pulled fixture images; Linux CI runs this explicitly"]
async fn interactive_pty_fallback_resize_hide_resume_exit_and_container_stop() -> TestResult {
    let mut fixtures = Fixtures::connect().await?;
    for (image, shell) in [(SH_IMAGE, "/bin/sh"), (BASH_IMAGE, "/bin/bash")] {
        let id = fixtures.container(image, true, None).await?;
        let mut harness = Harness::new(&fixtures.endpoint);
        harness.select(&id).await?;
        harness.key(KeyCode::Char('b'));
        harness
            .wait_for("attached interactive shell", |app| {
                app.pty_sessions
                    .get(&id)
                    .is_some_and(|session| session.shell == shell && session.exited.is_none())
                    && matches!(&app.modal, Modal::PtyBash { container_id } if container_id == &id)
            })
            .await?;
        harness
            .pty_command(
                &id,
                "DONK_STATE=kept; printf 'PTY_%s_READY\\n' DOCKENK",
                "PTY_DOCKENK_READY",
            )
            .await?;
        harness.app.handle_paste("DONK_TYPED=");
        harness.key(KeyCode::Char('q'));
        harness.key(KeyCode::Enter);
        assert!(!harness.app.should_quit, "typed q must remain shell input");
        harness
            .pty_command(
                &id,
                "printf 'KEY_%s_%s\\n' DOCKENK \"$DONK_TYPED\"",
                "KEY_DOCKENK_q",
            )
            .await?;
        harness.assert_pty_size(&id, 0).await?;
        let before = harness.screen();
        harness
            .pty_command(
                &id,
                "printf '\\033]52;c;Tk9UX0FfU0VDUkVU\\007\\033[2J\\033[H'; printf 'SANDBOX_%s_OK\\n' DOCKENK",
                "SANDBOX_DOCKENK_OK",
            )
            .await?;
        let after = harness.screen();
        for x in 0..120 {
            assert_eq!(
                before[(x, 0)],
                after[(x, 0)],
                "PTY output changed the outer header"
            );
        }
        assert!(
            after
                .content
                .iter()
                .all(|cell| !cell.symbol().chars().any(char::is_control))
        );
        assert!(!Harness::pty_text(&harness.app, &id).contains("Tk9UX0FfU0VDUkVU"));

        harness.app.handle_resize(80, 24);
        harness.assert_pty_size(&id, 1).await?;
        harness.ctrl('g');
        assert_eq!(harness.app.modal, Modal::None);
        assert!(harness.app.pty_sessions[&id].minimized);
        harness.key(KeyCode::Char('q'));
        assert!(
            matches!(&harness.app.modal, Modal::ConfirmDestructive(dialog)
            if dialog.kind == DestructiveKind::Quit && !dialog.focus_confirm)
        );
        assert!(!harness.app.should_quit);
        harness.key(KeyCode::Enter);
        assert_eq!(harness.app.modal, Modal::None);
        assert!(!harness.app.should_quit);
        assert!(harness.app.pty_sessions[&id].minimized);
        harness.app.handle_resize(120, 36);
        harness.key(KeyCode::Char('b'));
        harness.assert_pty_size(&id, 2).await?;
        harness
            .pty_command(&id, "printf 'STATE_%s\\n' \"$DONK_STATE\"", "STATE_kept")
            .await?;
        harness.app.handle_paste("exit");
        harness.key(KeyCode::Enter);
        harness
            .wait_for("natural shell exit", |app| {
                app.pty_sessions
                    .get(&id)
                    .is_some_and(|session| session.exited.is_some())
                    && app.modal == Modal::None
            })
            .await?;

        harness.key(KeyCode::Char('b'));
        harness
            .pty_command(
                &id,
                "printf 'AGAIN_%s_READY\\n' DOCKENK",
                "AGAIN_DOCKENK_READY",
            )
            .await?;
        harness.ctrl('g');
        harness.key(KeyCode::Char('x'));
        harness
            .wait_for("container stop closes background PTY", |app| {
                app.pty_sessions
                    .get(&id)
                    .is_some_and(|session| session.exited.is_some())
                    && app.active_pty_count() == 0
                    && app
                        .containers
                        .iter()
                        .any(|container| container.id == id && container.state == "exited")
            })
            .await?;
        harness.shutdown().await?;
    }
    fixtures.cleanup().await
}
