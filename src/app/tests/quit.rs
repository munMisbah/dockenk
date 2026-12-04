use super::super::*;
use super::{ctrl, key};
use ratatui::{Terminal, backend::TestBackend};
use tokio::sync::mpsc;

fn task(kind: TaskKind, status: TaskStatus) -> BackgroundTask {
    BackgroundTask {
        id: 700,
        kind,
        title: "fixture work".to_string(),
        status,
        progress_percent: None,
        layers: Vec::new(),
        last_output: String::new(),
    }
}

fn active_compose() -> (App, mpsc::Receiver<BackendCommand>) {
    let (tx, rx) = mpsc::channel(16);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    app.handle_resize(120, 36);
    app.apply_backend_event(BackendEvent::TaskUpdated(task(
        TaskKind::Compose,
        TaskStatus::Running,
    )));
    (app, rx)
}

fn assert_quit_dialog(app: &App) {
    assert!(!app.should_quit);
    assert!(matches!(&app.modal, Modal::ConfirmDestructive(dialog)
        if dialog.kind == DestructiveKind::Quit && !dialog.focus_confirm));
}

fn draw(app: &mut App, width: u16, height: u16) -> Terminal<TestBackend> {
    app.handle_resize(width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
    terminal
}

fn click(app: &mut App, rect: Rect) {
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + rect.width / 2,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    });
}

#[test]
fn queued_compose_requires_consent_before_any_worker_acknowledgement() {
    let (tx, mut rx) = mpsc::channel(16);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    app.handle_resize(120, 36);
    for selected in 0..5 {
        app.modal = Modal::ComposeMenu {
            project: "fixture".into(),
            working_dir: None,
            config_files: None,
            selected,
        };
        app.handle_key(key(KeyCode::Enter));
        if selected == 4 {
            assert!(matches!(&app.modal, Modal::ConfirmDestructive(dialog)
                if matches!(dialog.kind, DestructiveKind::ComposeDown { .. })));
            app.handle_key(key(KeyCode::Tab));
            app.handle_key(key(KeyCode::Enter));
        }
        let queued = app.tasks[0].clone();
        assert_eq!(queued.kind, TaskKind::Compose);
        assert_eq!(queued.status, TaskStatus::Running);
        assert!(
            matches!(rx.try_recv(), Ok(BackendCommand::RunCompose { task_id, .. }) if task_id == queued.id)
        );
        app.handle_key(key(KeyCode::Char('q')));
        assert_quit_dialog(&app);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.modal, Modal::None);
        assert!(!app.should_quit);
        assert!(
            rx.try_recv().is_err(),
            "Cancel must not send shutdown or cancellation"
        );
        assert_eq!(app.tasks[0].status, TaskStatus::Running);
        app.apply_backend_event(BackendEvent::TaskUpdated(BackgroundTask {
            status: TaskStatus::Completed,
            ..queued
        }));
    }
    app.handle_key(key(KeyCode::Char('q')));
    assert!(app.should_quit);
    assert!(matches!(rx.try_recv(), Ok(BackendCommand::Shutdown)));
}

#[test]
fn failed_command_enqueue_does_not_create_phantom_active_work() {
    for closed in [false, true] {
        let (tx, mut rx) = mpsc::channel(1);
        if closed {
            rx.close();
        } else {
            tx.try_send(BackendCommand::RefreshAll).unwrap();
        }
        let mut app = App::new(Options::default(), None, true, None, Some(tx));
        app.handle_resize(120, 36);
        app.modal = Modal::ComposeMenu {
            project: "fixture".into(),
            working_dir: None,
            config_files: None,
            selected: 0,
        };
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.tasks[0].status, TaskStatus::Failed);
        assert!(app.status_is_error);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(
            app.should_quit,
            "a command that never queued is not active work"
        );
        if !closed {
            assert!(matches!(rx.try_recv(), Ok(BackendCommand::RefreshAll)));
        }
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn completed_failed_cancelled_and_image_pull_tasks_do_not_prompt() {
    for (kind, status) in [
        (TaskKind::Compose, TaskStatus::Completed),
        (TaskKind::Compose, TaskStatus::Failed),
        (TaskKind::Compose, TaskStatus::Cancelled),
        (TaskKind::ImagePull, TaskStatus::Running),
    ] {
        let mut app = App::new(Options::default(), None, true, None, None);
        let mut work = task(kind, status);
        work.title = "compose up (title is not a task type)".into();
        app.apply_backend_event(BackendEvent::TaskUpdated(work));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.should_quit, "{kind:?} {status:?}");
    }
}

#[test]
fn late_progress_cannot_revive_finished_work_or_force_a_quit_prompt() {
    for status in [
        TaskStatus::Completed,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
    ] {
        let (mut app, mut rx) = active_compose();
        app.apply_backend_event(BackendEvent::TaskUpdated(task(TaskKind::Compose, status)));
        app.apply_backend_event(BackendEvent::TaskUpdated(task(
            TaskKind::Compose,
            TaskStatus::Running,
        )));
        assert_eq!(app.tasks[0].status, status);
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.should_quit);
        assert!(matches!(rx.try_recv(), Ok(BackendCommand::Shutdown)));
    }
}

#[test]
fn all_cancel_keys_leave_compose_work_running() {
    for cancel in [
        key(KeyCode::Esc),
        key(KeyCode::Enter),
        key(KeyCode::Char(' ')),
        key(KeyCode::Char('c')),
        key(KeyCode::Char('n')),
    ] {
        let (mut app, mut rx) = active_compose();
        app.handle_key(ctrl('q'));
        assert_quit_dialog(&app);
        app.handle_key(cancel);
        assert_eq!(app.modal, Modal::None);
        assert!(!app.should_quit);
        assert_eq!(app.tasks[0].status, TaskStatus::Running);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn help_and_repeated_quit_restore_the_original_input_context_on_cancel() {
    let (mut app, mut rx) = active_compose();
    app.handle_key(key(KeyCode::Char('p')));
    app.handle_paste("redis:q");
    app.handle_key(key(KeyCode::F(1)));
    app.help_scroll = 5;
    app.handle_key(ctrl('q'));
    assert_quit_dialog(&app);
    app.handle_key(key(KeyCode::Tab));
    app.handle_key(key(KeyCode::F(1)));
    assert_eq!(app.modal, Modal::Help);
    app.handle_key(ctrl('q'));
    assert_quit_dialog(&app);
    for event in [
        key(KeyCode::Char('q')),
        ctrl('q'),
        ctrl('y'),
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT),
    ] {
        app.handle_key(event);
        assert!(!app.should_quit);
    }
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.modal, Modal::Help);
    assert_eq!(app.help_scroll, 5);
    app.handle_key(key(KeyCode::Char('q')));
    assert_eq!(app.modal, Modal::PullImage);
    assert_eq!(app.pull_field.text(), "redis:q");
    assert_eq!(app.tasks[0].status, TaskStatus::Running);
    assert!(rx.try_recv().is_err());
}

#[test]
fn completion_while_prompting_never_auto_exits_or_gets_undone_by_cancel() {
    let (mut app, mut rx) = active_compose();
    app.handle_key(key(KeyCode::Char('q')));
    app.apply_backend_event(BackendEvent::TaskUpdated(task(
        TaskKind::Compose,
        TaskStatus::Completed,
    )));
    assert_quit_dialog(&app);
    app.handle_key(key(KeyCode::F(1)));
    app.handle_key(ctrl('q'));
    assert_quit_dialog(&app);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.tasks[0].status, TaskStatus::Completed);
    assert!(!app.should_quit);
    assert!(rx.try_recv().is_err());
    app.handle_key(key(KeyCode::Char('q')));
    assert!(app.should_quit);
}

#[test]
fn pending_pty_open_cannot_displace_confirmation_or_its_help_context() {
    let (tx, mut rx) = mpsc::channel(16);
    let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
    app.handle_resize(120, 36);
    app.handle_key(key(KeyCode::Char('b')));
    let id = app.active_pty_container.clone().unwrap();
    assert!(matches!(rx.try_recv(), Ok(BackendCommand::OpenPty { .. })));
    app.handle_key(ctrl('g'));
    app.handle_key(key(KeyCode::Char('q')));
    app.handle_key(key(KeyCode::F(1)));
    app.apply_backend_event(BackendEvent::PtyOpened {
        container_id: id.clone(),
        container_name: "fixture".into(),
        shell: "/bin/sh".into(),
        rows: 20,
        cols: 60,
    });
    assert_eq!(app.modal, Modal::Help);
    app.handle_key(key(KeyCode::Esc));
    assert_quit_dialog(&app);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.modal, Modal::None);
    assert!(app.pty_sessions[&id].minimized);
    assert_eq!(app.active_pty_count(), 1);
    assert!(rx.try_recv().is_err());
}

#[test]
fn confirmation_is_blocked_below_minimum_and_can_still_be_cancelled() {
    for (width, height) in [(35, 8), (36, 7), (30, 7)] {
        let (mut app, mut rx) = active_compose();
        app.handle_key(key(KeyCode::Char('q')));
        app.handle_key(key(KeyCode::Tab));
        draw(&mut app, width, height);
        for event in [
            key(KeyCode::Enter),
            key(KeyCode::Char(' ')),
            key(KeyCode::Char('y')),
            ctrl('q'),
        ] {
            app.handle_key(event);
            assert!(!app.should_quit, "{width}x{height}");
        }
        assert!(rx.try_recv().is_err());
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.modal, Modal::None);
        assert_eq!(app.tasks[0].status, TaskStatus::Running);
        app.handle_key(ctrl('q'));
        assert_quit_dialog(&app);
        draw(&mut app, 36, 8);
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.should_quit);
        assert!(matches!(rx.try_recv(), Ok(BackendCommand::Shutdown)));
    }
}

#[test]
fn rendered_buttons_support_mouse_cancel_and_quit_without_stale_hits() {
    let (mut app, mut rx) = active_compose();
    app.handle_key(key(KeyCode::Char('q')));
    let terminal = draw(&mut app, 36, 8);
    let (cancel, quit) = confirm_button_rects(Rect::new(0, 0, 36, 8), 10, 8).unwrap();
    let buffer = terminal.backend().buffer();
    for (rect, text) in [(cancel, "[ Cancel ]"), (quit, "[ Quit ]")] {
        let rendered: String = (rect.x..rect.right())
            .map(|x| buffer[(x, rect.y)].symbol())
            .collect();
        assert_eq!(
            rendered, text,
            "buttons must be fully visible at minimum size"
        );
    }
    let inside = inner(confirm_modal_rect(Rect::new(0, 0, 36, 8)).unwrap());
    let mut rendered_message = String::new();
    for y in inside.y + 1..quit.y {
        for x in inside.x + 1..inside.right() - 1 {
            rendered_message.push_str(buffer[(x, y)].symbol());
        }
    }
    let Modal::ConfirmDestructive(dialog) = &app.modal else {
        unreachable!()
    };
    let displayed: String = rendered_message
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let expected: String = dialog
        .message
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(
        displayed, expected,
        "the complete warning must fit above the buttons"
    );
    click(&mut app, cancel);
    assert!(!app.should_quit);
    assert_eq!(app.modal, Modal::None);
    assert!(rx.try_recv().is_err());

    app.handle_key(ctrl('q'));
    draw(&mut app, 120, 36);
    let (_, old_quit) = confirm_button_rects(Rect::new(0, 0, 120, 36), 10, 8).unwrap();
    app.handle_resize(80, 24);
    click(&mut app, old_quit);
    assert!(
        !app.should_quit,
        "old coordinates must not activate before redraw"
    );
    draw(&mut app, 35, 8);
    click(&mut app, quit);
    assert!(
        !app.should_quit,
        "small-screen notice must not expose a quit hit target"
    );
    draw(&mut app, 80, 24);
    let (_, quit) = confirm_button_rects(Rect::new(0, 0, 80, 24), 10, 8).unwrap();
    click(&mut app, quit);
    assert!(app.should_quit);
    assert!(matches!(rx.try_recv(), Ok(BackendCommand::Shutdown)));
}

#[test]
fn late_pty_open_does_not_revive_a_session_that_already_exited() {
    let (tx, mut rx) = mpsc::channel(16);
    let mut app = App::new(Options::default(), None, true, None, Some(tx)).with_demo_data();
    app.handle_key(key(KeyCode::Char('b')));
    let id = app.active_pty_container.clone().unwrap();
    assert!(matches!(rx.try_recv(), Ok(BackendCommand::OpenPty { .. })));
    app.apply_backend_event(BackendEvent::PtyExited {
        container_id: id.clone(),
        reason: "exit 0".into(),
    });
    app.apply_backend_event(BackendEvent::PtyOpened {
        container_id: id.clone(),
        container_name: "fixture".into(),
        shell: "/bin/sh".into(),
        rows: 20,
        cols: 60,
    });
    assert_eq!(app.active_pty_count(), 0);
    assert!(app.pty_sessions[&id].exited.is_some());
    app.handle_key(key(KeyCode::Char('q')));
    assert!(
        app.should_quit,
        "an exited session must not require confirmation"
    );
}
