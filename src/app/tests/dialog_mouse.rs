use super::super::*;
use super::key;
use ratatui::{Terminal, backend::TestBackend};
use tokio::sync::mpsc;

fn draw(app: &mut App, width: u16, height: u16) {
    app.handle_resize(width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
}

fn click(app: &mut App, rect: Rect) {
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + rect.width / 2,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    });
}

fn compose(app: &mut App, selected: usize) {
    app.modal = Modal::ComposeMenu {
        project: "captured-project".into(),
        working_dir: Some("/captured-directory".into()),
        config_files: Some("/captured-directory/compose.yaml".into()),
        selected,
    };
}

#[test]
fn compose_row_click_only_selects_and_run_preserves_action_and_target() {
    for (index, action) in [
        ComposeAction::Up,
        ComposeAction::Restart,
        ComposeAction::Pull,
        ComposeAction::Build,
    ]
    .into_iter()
    .enumerate()
    {
        let (tx, mut rx) = mpsc::channel(8);
        let mut app = App::new(Options::default(), None, true, None, Some(tx));
        compose(&mut app, 4);
        draw(&mut app, 120, 36);
        let geometry =
            compose_menu_geometry(DEFAULT_TERMINAL_AREA, ComposeAction::MENU.len()).unwrap();
        click(
            &mut app,
            Rect::new(
                geometry.rows.x,
                geometry.rows.y + index as u16,
                geometry.rows.width,
                1,
            ),
        );
        assert!(
            rx.try_recv().is_err(),
            "Selecting an action must not execute it"
        );
        assert!(matches!(app.modal, Modal::ComposeMenu { selected, .. } if selected == index));
        draw(&mut app, 120, 36);
        click(&mut app, geometry.run);
        assert!(matches!(rx.try_recv(), Ok(BackendCommand::RunCompose {
            project, working_dir, config_files, action: queued, ..
        }) if project == "captured-project"
            && working_dir.as_deref() == Some("/captured-directory")
            && config_files.as_deref() == Some("/captured-directory/compose.yaml")
            && queued == action));
        assert!(rx.try_recv().is_err());
        assert_eq!(app.modal, Modal::None);
    }
}

#[test]
fn compose_close_and_default_cancel_never_queue_down() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    let geometry = compose_menu_geometry(DEFAULT_TERMINAL_AREA, ComposeAction::MENU.len()).unwrap();
    compose(&mut app, 4);
    draw(&mut app, 120, 36);
    click(&mut app, geometry.close);
    assert_eq!(app.modal, Modal::None);
    assert!(rx.try_recv().is_err());
    compose(&mut app, 4);
    draw(&mut app, 120, 36);
    click(&mut app, geometry.run);
    assert!(matches!(&app.modal, Modal::ConfirmDestructive(dialog)
        if !dialog.focus_confirm
        && matches!(dialog.kind, DestructiveKind::ComposeDown { remove_volumes: false })
        && matches!(&dialog.target, TargetId::ComposeProject { project, .. } if project == "captured-project")));
    assert!(rx.try_recv().is_err());
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.modal, Modal::None);
    assert!(rx.try_recv().is_err());
}

#[test]
fn compose_rejects_hidden_actions_and_old_geometry_until_redraw() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    compose(&mut app, 0);
    draw(&mut app, 120, 36);
    let old = compose_menu_geometry(DEFAULT_TERMINAL_AREA, ComposeAction::MENU.len()).unwrap();
    draw(&mut app, 39, 9);
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Char(' ')));
    click(&mut app, old.run);
    assert!(matches!(app.modal, Modal::ComposeMenu { .. }));
    assert!(rx.try_recv().is_err());
    app.handle_resize(40, 10);
    let current =
        compose_menu_geometry(Rect::new(0, 0, 40, 10), ComposeAction::MENU.len()).unwrap();
    click(&mut app, current.run);
    assert!(
        rx.try_recv().is_err(),
        "Resize must invalidate old hit targets"
    );
    draw(&mut app, 40, 10);
    click(&mut app, current.run);
    assert!(matches!(
        rx.try_recv(),
        Ok(BackendCommand::RunCompose {
            action: ComposeAction::Up,
            ..
        })
    ));
}

#[test]
fn pull_queue_backpressure_retains_input_without_a_phantom_task() {
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(BackendCommand::RefreshAll).unwrap();
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    app.modal = Modal::PullImage;
    app.pull_field.set_text("alpine:3.23");
    draw(&mut app, 120, 36);
    click(
        &mut app,
        pull_image_geometry(DEFAULT_TERMINAL_AREA).unwrap().pull,
    );
    assert_eq!(app.modal, Modal::PullImage);
    assert_eq!(app.pull_field.text(), "alpine:3.23");
    assert!(app.tasks.is_empty());
    assert!(app.status_is_error);
    assert!(matches!(rx.try_recv(), Ok(BackendCommand::RefreshAll)));
    assert!(rx.try_recv().is_err());
    app.handle_key(key(KeyCode::Enter));
    assert!(
        matches!(rx.try_recv(), Ok(BackendCommand::PullImage { reference, .. }) if reference == "alpine:3.23")
    );
    assert_eq!(app.tasks.len(), 1);
    assert_eq!(app.modal, Modal::None);
}

#[test]
fn pull_empty_cancel_and_small_viewports_do_not_send_requests() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    app.modal = Modal::PullImage;
    draw(&mut app, 120, 36);
    click(
        &mut app,
        pull_image_geometry(DEFAULT_TERMINAL_AREA).unwrap().pull,
    );
    assert_eq!(app.modal, Modal::PullImage);
    assert!(app.status_is_error);
    app.pull_field.set_text("kept:1");
    for (width, height) in [(39, 7), (40, 6)] {
        draw(&mut app, width, height);
        app.handle_key(key(KeyCode::Enter));
        click(
            &mut app,
            pull_image_geometry(DEFAULT_TERMINAL_AREA).unwrap().pull,
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(app.pull_field.text(), "kept:1");
    }
    draw(&mut app, 40, 7);
    click(
        &mut app,
        pull_image_geometry(Rect::new(0, 0, 40, 7)).unwrap().cancel,
    );
    assert_eq!(app.modal, Modal::None);
    assert_eq!(app.pull_field.text(), "kept:1");
    assert!(rx.try_recv().is_err());
}

#[test]
fn pull_launcher_uses_its_own_minimum_not_the_bento_viewport() {
    for (width, height) in [(40, 7), (39, 7), (40, 6)] {
        let (tx, mut rx) = mpsc::channel(8);
        let mut app = App::new(Options::default(), None, true, None, Some(tx));
        draw(&mut app, width, height);
        app.handle_key(key(KeyCode::Char('p')));
        assert_eq!(app.modal, Modal::PullImage);
        app.pull_field.set_text("guarded:1");
        app.handle_key(key(KeyCode::Enter));
        if (width, height) == (40, 7) {
            assert!(
                matches!(rx.try_recv(), Ok(BackendCommand::PullImage { reference, .. }) if reference == "guarded:1")
            );
            assert_eq!(app.modal, Modal::None);
        } else {
            assert!(rx.try_recv().is_err());
            assert_eq!(app.modal, Modal::PullImage);
        }
    }
}

#[test]
fn pull_shortcut_remains_text_while_editing_the_inline_filter() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.focused_pane = PaneId::LogsInspector;
    app.filter_editing = true;
    draw(&mut app, 120, 36);
    app.handle_key(key(KeyCode::Char('p')));
    assert_eq!(app.modal, Modal::None);
    assert!(app.filter_editing);
    assert_eq!(app.filter_field.text(), "p");
}
