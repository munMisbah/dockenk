use super::*;
use crate::{
    app::{App, DestructiveKind, Modal},
    theme::Options,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn queue_from_ui(
    commands: mpsc::Sender<BackendCommand>,
    project: &str,
    working_dir: Option<&str>,
    config_files: Option<&str>,
) -> App {
    let mut app = App::new(Options::default(), None, true, None, Some(commands));
    app.handle_resize(120, 36);
    app.modal = Modal::ComposeMenu {
        project: project.to_string(),
        working_dir: working_dir.map(str::to_string),
        config_files: config_files.map(str::to_string),
        selected: 0,
    };
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Char('q')));
    assert!(
        matches!(&app.modal, Modal::ConfirmDestructive(dialog) if dialog.kind == DestructiveKind::Quit)
    );
    app.handle_key(key(KeyCode::Enter));
    assert!(!app.should_quit);
    app
}

#[tokio::test]
async fn rejected_compose_preserves_ui_task_identity_and_releases_exit_guard() {
    let (commands, command_rx) = mpsc::channel(16);
    let (event_tx, mut events) = mpsc::channel(16);
    let worker = tokio::spawn(run_docker_worker(
        Some("unix:///nonexistent/donk-compose-guard.sock".to_string()),
        command_rx,
        event_tx,
        Duration::from_secs(5),
    ));
    let mut app = queue_from_ui(commands, "fixture", None, None);
    let id = app.tasks[0].id;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.expect("Docker worker stays open");
            let failed = matches!(&event, BackendEvent::TaskUpdated(task) if task.id == id && task.status == TaskStatus::Failed);
            app.apply_backend_event(event);
            if failed { break; }
        }
    }).await.expect("offline Compose must finish as failed, not remain queued");
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.tasks[0].kind, TaskKind::Compose);
    app.handle_key(key(KeyCode::Char('q')));
    assert!(app.should_quit, "a rejected task must no longer block exit");
    tokio::time::timeout(Duration::from_secs(2), worker)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn invalid_compose_input_finishes_the_queued_ui_task_without_a_false_exit_guard() {
    for (project, directory, config) in [
        ("--invalid-project", None, None),
        ("fixture", Some("/nonexistent/donk-compose-directory"), None),
        (
            "fixture",
            None,
            Some("/nonexistent/donk-compose-config.yaml"),
        ),
    ] {
        let (commands, mut command_rx) = mpsc::channel(16);
        let mut app = queue_from_ui(commands, project, directory, config);
        let id = app.tasks[0].id;
        let BackendCommand::RunCompose {
            task_id,
            project,
            working_dir,
            config_files,
            action,
        } = command_rx.try_recv().unwrap()
        else {
            panic!("Compose command must be queued");
        };
        let (event_tx, mut events) = mpsc::channel(8);
        let (refresh, _) = mpsc::channel(1);
        run_compose_task(
            task_id,
            project,
            working_dir,
            config_files,
            action,
            ComposeTaskContext {
                host_uri: "unix:///nonexistent/donk-compose-unused.sock".to_string(),
                evt_tx: event_tx,
                refresh_tx: refresh,
            },
        )
        .await;
        while let Some(event) = events.recv().await {
            app.apply_backend_event(event);
        }
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.tasks[0].id, id);
        assert_eq!(app.tasks[0].status, TaskStatus::Failed);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.should_quit);
        assert!(matches!(
            command_rx.try_recv(),
            Ok(BackendCommand::Shutdown)
        ));
    }
}
