use super::*;
use crate::{
    chrome::{
        help_modal_rect, resource_close_rect, resource_detail_rows_rect, resource_refresh_rect,
        resource_rows_rect, resource_tab_rects,
    },
    resources::{
        NetworkSubnet, NetworkSummary, ResourceSnapshot, ResourceTab, ResourceTarget, VolumeSummary,
    },
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn network(id: &str, name: &str) -> NetworkSummary {
    NetworkSummary {
        id: id.into(),
        name: name.into(),
        driver: "bridge".into(),
        scope: "local".into(),
        subnets: vec![NetworkSubnet {
            subnet: "172.29.0.0/24".into(),
            gateway: "172.29.0.1".into(),
            ip_range: "172.29.0.128/25".into(),
        }],
        ..Default::default()
    }
}

fn volume(name: &str) -> VolumeSummary {
    VolumeSummary {
        name: name.into(),
        driver: "local".into(),
        scope: "local".into(),
        mountpoint: format!("/var/lib/docker/volumes/{name}/persistent-data"),
        created_at: "2026-01-01T00:00:00Z".into(),
        ..Default::default()
    }
}

fn snapshot(networks: Vec<NetworkSummary>, volumes: Vec<VolumeSummary>) -> BackendEvent {
    BackendEvent::ResourceInventoryUpdated(ResourceSnapshot {
        networks: Ok(networks),
        volumes: Ok(volumes),
        volume_warnings: Vec::new(),
    })
}

fn app() -> App {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.daemon_connected = true;
    app.handle_resize(120, 36);
    app.handle_key(key(KeyCode::Char('5')));
    app
}

fn draw(app: &mut App, width: u16, height: u16) -> Buffer {
    app.handle_resize(width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
    terminal.backend().buffer().clone()
}

fn text(buffer: &Buffer) -> String {
    buffer.content.iter().map(|cell| cell.symbol()).collect()
}

fn pointer(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.handle_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn click(app: &mut App, rect: Rect) {
    pointer(app, MouseEventKind::Down(MouseButton::Left), rect.x, rect.y);
}

#[test]
fn global_inventory_works_without_containers_and_never_emits_delete_commands() {
    let (tx, mut commands) = mpsc::channel(16);
    let mut app = app();
    app.cmd_tx = Some(tx);
    app.apply_backend_event(snapshot(
        vec![network("id-a", "alpha")],
        vec![volume("data")],
    ));
    assert!(app.selected_container_id.is_none());
    app.handle_key(key(KeyCode::Char(']')));
    assert_eq!(app.resources.tab, ResourceTab::Networks);
    for code in [
        KeyCode::Char('d'),
        KeyCode::Delete,
        KeyCode::Char('x'),
        KeyCode::Char('s'),
        KeyCode::Char('r'),
    ] {
        app.handle_key(key(code));
        assert!(matches!(app.modal, Modal::None));
    }
    assert!(commands.try_recv().is_err());
    app.handle_key(key(KeyCode::Enter));
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), .. } if id == "id-a")
    );
    app.handle_key(key(KeyCode::Esc));
    app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
    assert_eq!(app.resources.tab, ResourceTab::Volumes);
    app.handle_key(key(KeyCode::Enter));
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Volume(name), .. } if name == "data")
    );
    assert!(commands.try_recv().is_err());
}

#[test]
fn refresh_preserves_identity_and_missing_detail_does_not_follow_a_replacement() {
    let mut app = app();
    app.apply_backend_event(snapshot(
        vec![network("id-a", "alpha"), network("id-b", "beta")],
        vec![volume("a"), volume("b")],
    ));
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::End));
    app.handle_key(key(KeyCode::Enter));
    app.apply_backend_event(snapshot(
        vec![network("id-b", "renamed"), network("id-a", "alpha")],
        vec![volume("b"), volume("a")],
    ));
    assert_eq!(app.resources.networks.selected, 0);
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), .. } if id == "id-b")
    );
    let screen = text(&draw(&mut app, 120, 36));
    assert!(screen.contains("renamed"));
    app.apply_backend_event(snapshot(vec![network("id-a", "alpha")], vec![volume("a")]));
    let screen = text(&draw(&mut app, 120, 36));
    assert!(screen.contains("Resource no longer in latest inventory"));
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), .. } if id == "id-b")
    );
    app.handle_key(key(KeyCode::Esc));
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::End));
    app.apply_backend_event(snapshot(Vec::new(), Vec::new()));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.modal, Modal::None));
    assert_eq!(app.resources.volumes.selected, 0);
    assert_eq!(app.resources.volumes.scroll, 0);
}

#[test]
fn independent_errors_preserve_cache_and_distinguish_partial_from_empty() {
    let mut app = app();
    app.apply_backend_event(snapshot(
        vec![network("id", "cached-net")],
        vec![volume("old")],
    ));
    app.handle_key(key(KeyCode::Char(']')));
    app.apply_backend_event(BackendEvent::ResourceInventoryUpdated(ResourceSnapshot {
        networks: Err("permission denied".into()),
        volumes: Ok(vec![volume("new")]),
        volume_warnings: Vec::new(),
    }));
    assert!(app.daemon_connected);
    assert_eq!(app.resources.networks.items[0].id, "id");
    assert_eq!(app.resources.volumes.items[0].name, "new");
    let screen = text(&draw(&mut app, 120, 36));
    assert!(screen.contains("cached-net"));
    assert!(screen.contains("cached"));
    app.handle_key(key(KeyCode::Char(']')));
    app.apply_backend_event(BackendEvent::ResourceInventoryUpdated(ResourceSnapshot {
        networks: Ok(Vec::new()),
        volumes: Ok(Vec::new()),
        volume_warnings: vec!["driver unavailable".into()],
    }));
    let screen = text(&draw(&mut app, 120, 36));
    assert!(screen.contains("Partial:"));
    assert!(!screen.contains("(no volumes)"));
    app.apply_backend_event(snapshot(Vec::new(), Vec::new()));
    assert!(text(&draw(&mut app, 120, 36)).contains("(no volumes)"));
    app.apply_backend_event(BackendEvent::DaemonError {
        host: String::new(),
        message: "offline".into(),
    });
    assert!(text(&draw(&mut app, 120, 36)).contains("Offline; cached"));
}

#[test]
fn keyboard_pages_clamp_selection_and_tabs_keep_independent_positions() {
    let mut app = app();
    app.apply_backend_event(snapshot(
        (0..30)
            .map(|index| network(&format!("id-{index}"), &format!("net-{index}")))
            .collect(),
        (0..12)
            .map(|index| volume(&format!("vol-{index}")))
            .collect(),
    ));
    app.handle_key(key(KeyCode::Char(']')));
    let height = app.resource_viewport_rows();
    app.handle_key(key(KeyCode::PageDown));
    assert_eq!(app.resources.networks.selected, height);
    assert!(app.resources.networks.scroll > 0);
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.resources.networks.selected, 29);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.resources.networks.selected, 29);
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.resources.volumes.selected, 11);
    app.handle_key(key(KeyCode::Char('[')));
    assert_eq!(app.resources.networks.selected, 29);
    app.handle_key(key(KeyCode::Home));
    assert_eq!(app.resources.networks.scroll, 0);
    app.handle_key(key(KeyCode::Up));
    assert_eq!(app.resources.networks.selected, 0);
}

#[test]
fn mouse_tabs_refresh_rows_and_close_match_rendered_rectangles() {
    let (tx, mut commands) = mpsc::channel(16);
    let mut app = app();
    app.cmd_tx = Some(tx);
    app.apply_backend_event(snapshot(
        vec![network("one", "net-one"), network("two", "net-two")],
        vec![volume("data")],
    ));
    draw(&mut app, 120, 36);
    let card = app.geometry.unwrap().networks_mounts.unwrap();
    click(&mut app, resource_tab_rects(card)[1]);
    assert_eq!(app.resources.tab, ResourceTab::Networks);
    draw(&mut app, 120, 36);
    click(&mut app, resource_refresh_rect(card).unwrap());
    assert!(matches!(
        commands.try_recv(),
        Ok(BackendCommand::RefreshAll)
    ));
    assert!(app.resources.refreshing);
    let rows = resource_rows_rect(card, false).0;
    click(&mut app, Rect::new(rows.x, rows.y + 1, 1, 1));
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), .. } if id == "two")
    );
    draw(&mut app, 120, 36);
    let close = resource_close_rect(app.current_terminal_area()).unwrap();
    click(&mut app, close);
    assert!(matches!(app.modal, Modal::None));
    assert!(!app.should_quit);
}

#[test]
fn wheel_track_and_thumb_scroll_without_stealing_focus_and_resize_invalidates_capture() {
    let mut app = app();
    app.apply_backend_event(snapshot(
        (0..40)
            .map(|index| network(&format!("id-{index}"), "network"))
            .collect(),
        Vec::new(),
    ));
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::Char('1')));
    draw(&mut app, 120, 36);
    let card = app.geometry.unwrap().networks_mounts.unwrap();
    let (rows, rail) = resource_rows_rect(card, false);
    let rail = rail.unwrap();
    pointer(&mut app, MouseEventKind::ScrollDown, rows.x, rows.y);
    assert_eq!(app.resources.networks.scroll, 3);
    assert_eq!(app.focused_pane, PaneId::Explorer);
    draw(&mut app, 120, 36);
    click(&mut app, Rect::new(rail.x, rail.bottom() - 1, 1, 1));
    assert!(app.resources.networks.scroll > 3);
    assert_eq!(app.focused_pane, PaneId::Explorer);
    draw(&mut app, 120, 36);
    let metrics = crate::scrollbar::compute_metrics(
        rail.height,
        40,
        usize::from(rows.height),
        app.resources.networks.scroll,
    )
    .unwrap();
    click(
        &mut app,
        Rect::new(rail.x, rail.y + metrics.thumb_start, 1, 1),
    );
    assert!(app.resource_scroll_drag.is_some());
    pointer(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        0,
        rail.bottom() + 3,
    );
    assert_eq!(app.resources.networks.scroll, 40 - usize::from(rows.height));
    let old = app.resources.networks.scroll;
    app.handle_resize(80, 24);
    assert!(app.resource_scroll_drag.is_none());
    pointer(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        rail.x,
        rail.y,
    );
    click(&mut app, resource_tab_rects(card)[2]);
    assert_eq!(app.resources.networks.scroll, old);
    assert_eq!(app.resources.tab, ResourceTab::Networks);
}

#[test]
fn details_keep_help_position_scroll_long_values_and_ignore_tiny_stale_hits() {
    let mut app = app();
    let mut item = volume("long-path");
    item.mountpoint = format!("/{}end-of-volume", "long-directory/".repeat(20));
    app.apply_backend_event(snapshot(Vec::new(), vec![item]));
    app.handle_key(key(KeyCode::Char('[')));
    app.handle_key(key(KeyCode::Enter));
    draw(&mut app, 80, 24);
    for _ in 0..100 {
        app.handle_key(key(KeyCode::Right));
    }
    let saved = app.modal.clone();
    assert!(matches!(saved, Modal::ResourceDetail { horizontal, .. } if horizontal > 0));
    assert!(text(&draw(&mut app, 80, 24)).contains("end-of-volume"));
    app.handle_key(key(KeyCode::F(1)));
    assert!(matches!(app.modal, Modal::Help));
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.modal, saved);
    let old_close = resource_close_rect(app.current_terminal_area()).unwrap();
    app.handle_resize(39, 9);
    click(&mut app, old_close);
    assert!(matches!(app.modal, Modal::ResourceDetail { .. }));
    assert!(text(&draw(&mut app, 39, 9)).contains("40x10"));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.modal, Modal::ResourceDetail { .. }));
    app.handle_key(key(KeyCode::Esc));
    assert!(matches!(app.modal, Modal::None));
}

#[test]
fn detail_scrollbar_and_wheel_clamp_to_fields_without_changing_target() {
    let mut app = app();
    let mut item = network("fixed-id", "many-subnets");
    item.subnets = (0..30)
        .map(|index| NetworkSubnet {
            subnet: format!("10.{index}.0.0/16"),
            ..Default::default()
        })
        .collect();
    app.apply_backend_event(snapshot(vec![item], Vec::new()));
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::Enter));
    draw(&mut app, 80, 24);
    let (rows, rail) = resource_detail_rows_rect(app.current_terminal_area()).unwrap();
    let rail = rail.unwrap();
    pointer(&mut app, MouseEventKind::ScrollDown, rows.x, rows.y);
    assert!(matches!(app.modal, Modal::ResourceDetail { scroll: 3, .. }));
    draw(&mut app, 80, 24);
    let metrics =
        crate::scrollbar::compute_metrics(rail.height, 100, usize::from(rows.height), 3).unwrap();
    click(
        &mut app,
        Rect::new(rail.x, rail.y + metrics.thumb_start, 1, 1),
    );
    pointer(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        rail.x + 10,
        rail.bottom() + 2,
    );
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Network(id), scroll, .. } if id == "fixed-id" && *scroll == 100 - usize::from(rows.height))
    );
    pointer(&mut app, MouseEventKind::Up(MouseButton::Left), 0, 0);
    assert!(app.resource_scroll_drag.is_none());
}

#[test]
fn metadata_controls_cannot_escape_rendered_cells_or_modal_bounds() {
    let mut app = app();
    let mut item = network("real-id", "safe\x1b]0;SPOOF\x07-name\u{202e}");
    item.driver = "bridge\x1b[2J\n".into();
    app.apply_backend_event(snapshot(vec![item], vec![volume("日本語")]));
    app.handle_key(key(KeyCode::Char(']')));
    let list = draw(&mut app, 120, 36);
    app.handle_key(key(KeyCode::Enter));
    let details = draw(&mut app, 120, 36);
    for cell in list.content.iter().chain(&details.content) {
        assert!(
            !cell
                .symbol()
                .chars()
                .any(|ch| ch.is_control() || ch == '\u{202e}')
        );
    }
    assert!(text(&details).contains("172.29.0.0/24"));
    assert!(!text(&details).contains("SPOOF"));
    let modal = help_modal_rect(Rect::new(0, 0, 120, 36)).unwrap();
    let helper = app.geometry.unwrap().helper;
    for y in 0..36 {
        for x in 0..120 {
            if !modal.contains((x, y).into())
                && !helper.is_some_and(|rect| rect.contains((x, y).into()))
            {
                assert_eq!(list[(x, y)], details[(x, y)]);
            }
        }
    }
}

#[test]
fn rejected_refresh_does_not_leave_loading_stuck() {
    for closed in [false, true] {
        let (tx, mut commands) = mpsc::channel(1);
        let mut app = app();
        if closed {
            commands.close();
        } else {
            tx.try_send(BackendCommand::RefreshAll).unwrap();
        }
        app.cmd_tx = Some(tx);
        app.handle_key(key(KeyCode::F(5)));
        assert!(!app.resources.refreshing);
        assert!(app.status_is_error);
        assert!(app.status_message.contains("Could not queue"));
    }
}

#[test]
fn refresh_resize_and_help_return_clamp_detail_offsets_without_changing_identity() {
    let mut app = app();
    let mut item = volume("same-volume");
    item.mountpoint = "very-long-path/".repeat(30);
    app.apply_backend_event(snapshot(Vec::new(), vec![item]));
    app.handle_key(key(KeyCode::Char('[')));
    app.handle_key(key(KeyCode::Enter));
    draw(&mut app, 80, 24);
    for _ in 0..100 {
        app.handle_key(key(KeyCode::Right));
    }
    app.handle_key(key(KeyCode::F(1)));
    app.apply_backend_event(snapshot(Vec::new(), vec![volume("same-volume")]));
    app.handle_key(key(KeyCode::Esc));
    draw(&mut app, 160, 40);
    assert!(
        matches!(&app.modal, Modal::ResourceDetail { target: ResourceTarget::Volume(name), horizontal: 0, scroll: 0 } if name == "same-volume")
    );
    assert!(
        text(&draw(&mut app, 160, 40))
            .contains("/var/lib/docker/volumes/same-volume/persistent-data")
    );
}

#[test]
fn detail_minimum_checks_each_axis_and_exact_boundary_without_stale_close_targets() {
    for (width, height) in [(39, 10), (40, 9), (39, 9), (40, 10), (80, 24)] {
        let mut app = app();
        app.apply_backend_event(snapshot(
            vec![network("id", "boundary-network")],
            Vec::new(),
        ));
        app.handle_key(key(KeyCode::Char(']')));
        app.handle_key(key(KeyCode::Enter));
        let buffer = draw(&mut app, width, height);
        if width >= 40 && height >= 10 {
            assert!(text(&buffer).contains("Network details"));
            let close = resource_close_rect(app.current_terminal_area()).unwrap();
            click(&mut app, close);
            assert!(matches!(app.modal, Modal::None));
        } else {
            assert!(resource_close_rect(app.current_terminal_area()).is_none());
            assert!(text(&buffer).contains("Resource"));
            app.handle_key(key(KeyCode::Enter));
            assert!(matches!(app.modal, Modal::ResourceDetail { .. }));
            app.handle_key(key(KeyCode::Esc));
            assert!(matches!(app.modal, Modal::None));
        }
        assert!(!app.should_quit);
    }
}

#[test]
fn cancel_exit_restores_resource_details_without_stopping_compose() {
    let (tx, mut commands) = mpsc::channel(16);
    let mut app = app();
    app.cmd_tx = Some(tx);
    app.tasks.push(BackgroundTask {
        id: 99,
        kind: TaskKind::Compose,
        title: "compose up".into(),
        status: TaskStatus::Running,
        progress_percent: None,
        layers: Vec::new(),
        last_output: String::new(),
    });
    app.apply_backend_event(snapshot(Vec::new(), vec![volume("kept")]));
    app.handle_key(key(KeyCode::Char('[')));
    app.handle_key(key(KeyCode::Enter));
    let origin = app.modal.clone();
    app.handle_key(ctrl('q'));
    assert!(
        matches!(&app.modal, Modal::ConfirmDestructive(dialog) if dialog.kind == DestructiveKind::Quit && !dialog.focus_confirm)
    );
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.modal, origin);
    assert_eq!(app.tasks[0].status, TaskStatus::Running);
    assert!(!app.should_quit);
    assert!(commands.try_recv().is_err());
}
