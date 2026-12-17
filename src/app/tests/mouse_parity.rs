//! Mouse parity for renderer-owned hit regions: helper chips, card-header zoom,
//! inspector tabs, the filter affordance, and card scrollbar drags.

use super::super::*;
use super::key;
use crate::docker::{
    ContainerInspectDetail, DiskUsage, EnvVarEntry, ImageSummary, MountPointInfo, NetworkAttachment,
};
use ratatui::{Terminal, backend::TestBackend};
use tokio::sync::mpsc;

fn draw(app: &mut App, width: u16, height: u16) {
    app.handle_resize(width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn click_at(app: &mut App, column: u16, row: u16) {
    app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), column, row));
}

fn image(index: usize) -> ImageSummary {
    ImageSummary {
        id: format!("sha256:{index:064x}"),
        short_id: format!("{index:08x}"),
        repo_tag: format!("repo{index}:latest"),
        size_bytes: 1024,
        in_use: false,
        dangling: false,
    }
}

#[test]
fn helper_chip_click_runs_the_same_action_as_its_key() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));
    draw(&mut app, 160, 36);

    let pull = app
        .hits
        .helper
        .iter()
        .find(|(_, event)| {
            event.code == KeyCode::Char('p') && event.modifiers == KeyModifiers::NONE
        })
        .map(|(rect, _)| *rect)
        .expect("Explorer helper must expose the Pull chip");
    click_at(&mut app, pull.x, pull.y);
    assert_eq!(app.modal, Modal::PullImage);
    assert!(rx.try_recv().is_err(), "opening Pull must not dispatch yet");

    // Ctrl+Q chip must take the same quit path as the keyboard shortcut.
    app.modal = Modal::None;
    draw(&mut app, 160, 36);
    let quit = app
        .hits
        .helper
        .iter()
        .find(|(_, event)| {
            event.code == KeyCode::Char('q') && event.modifiers == KeyModifiers::CONTROL
        })
        .map(|(rect, _)| *rect)
        .expect("helper must expose the Quit chip");
    click_at(&mut app, quit.x, quit.y);
    assert!(app.should_quit);
}

#[test]
fn helper_clicks_are_ignored_while_the_screen_guard_is_active() {
    let mut app = App::new(Options::default(), None, true, None, None);
    draw(&mut app, 30, 8);
    assert_eq!(
        app.geometry.unwrap().mode,
        crate::chrome::LayoutMode::TooSmall
    );
    assert!(app.hits.helper.is_empty());
    click_at(&mut app, 0, 7);
    assert_eq!(app.modal, Modal::None);
    assert!(!app.should_quit);
}

#[test]
fn card_header_click_toggles_zoom_and_restores_it() {
    let mut app = App::new(Options::default(), None, true, None, None);
    draw(&mut app, 120, 36);
    let card = app.geometry.unwrap().explorer.unwrap();

    click_at(&mut app, card.x + 3, card.y);
    assert_eq!(app.focused_pane, PaneId::Explorer);
    assert_eq!(app.zoomed_pane, Some(PaneId::Explorer));

    draw(&mut app, 120, 36);
    let zoomed = app.geometry.unwrap().explorer.unwrap();
    click_at(&mut app, zoomed.x + 3, zoomed.y);
    assert_eq!(app.zoomed_pane, None);
}

#[test]
fn inspector_tab_clicks_follow_the_rendered_labels() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.focused_pane = PaneId::LogsInspector;
    draw(&mut app, 120, 36);

    let env = app
        .hits
        .tabs
        .iter()
        .find(|(_, tab)| *tab == InspectorTab::Env)
        .map(|(rect, _)| *rect)
        .expect("Env tab must be rendered");
    click_at(&mut app, env.x + env.width / 2, env.y);
    assert_eq!(app.inspector_tab, InspectorTab::Env);

    // The last column of the Logs label must still select Logs; an equal-thirds
    // mapping would have selected a neighbour here.
    draw(&mut app, 120, 36);
    let logs = app
        .hits
        .tabs
        .iter()
        .find(|(_, tab)| *tab == InspectorTab::Logs)
        .map(|(rect, _)| *rect)
        .expect("Logs tab must be rendered");
    click_at(&mut app, logs.right() - 1, logs.y);
    assert_eq!(app.inspector_tab, InspectorTab::Logs);
}

#[test]
fn filter_affordance_is_only_present_on_the_rendered_logs_tab() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.focused_pane = PaneId::LogsInspector;
    draw(&mut app, 120, 36);
    let chip = app.hits.filter.expect("Logs tab renders a filter chip");
    click_at(&mut app, chip.x, chip.y);
    assert!(app.filter_editing);

    app.filter_editing = false;
    app.inspector_tab = InspectorTab::Env;
    draw(&mut app, 120, 36);
    assert!(app.hits.filter.is_none());
}

#[test]
fn card_scrollbar_drag_reaches_the_end_of_the_list() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.images = (0..40).map(image).collect();
    draw(&mut app, 120, 36);

    let rail = app
        .hits
        .rails
        .iter()
        .find(|info| info.target == ScrollTarget::Images)
        .copied()
        .expect("Images card must record its scroll rail");
    let view = usize::from(rail.rail.height);
    assert!(rail.total > view);

    app.handle_mouse(mouse(
        MouseEventKind::Down(MouseButton::Left),
        rail.rail.x,
        rail.rail.y,
    ));
    app.handle_mouse(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        rail.rail.x,
        rail.rail.bottom() - 1,
    ));
    app.handle_mouse(mouse(
        MouseEventKind::Up(MouseButton::Left),
        rail.rail.x,
        rail.rail.bottom() - 1,
    ));
    assert_eq!(app.image_scroll, rail.total - view);

    // A released drag must not keep scrolling on later pointer movement.
    app.handle_mouse(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        rail.rail.x,
        rail.rail.y,
    ));
    assert_eq!(app.image_scroll, rail.total - view);
}

fn env(key: &str, value: &str) -> EnvVarEntry {
    EnvVarEntry {
        key: key.to_string(),
        value: value.to_string(),
        is_sensitive: false,
    }
}

#[test]
fn env_copy_targets_the_selected_row_and_follows_arrow_keys() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.inspect.env_vars = vec![env("ALPHA", "one"), env("BETA", "two")];
    app.focused_pane = PaneId::LogsInspector;
    app.inspector_tab = InspectorTab::Env;
    draw(&mut app, 120, 36);

    app.handle_key(key(KeyCode::Char('y')));
    assert_eq!(app.take_clipboard_request().as_deref(), Some("ALPHA=one"));

    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Char('y')));
    assert_eq!(app.take_clipboard_request().as_deref(), Some("BETA=two"));

    // End selects the last row; Home returns to the first.
    app.handle_key(key(KeyCode::End));
    app.handle_key(key(KeyCode::Char('y')));
    assert_eq!(app.take_clipboard_request().as_deref(), Some("BETA=two"));
    app.handle_key(key(KeyCode::Home));
    app.handle_key(key(KeyCode::Char('y')));
    assert_eq!(app.take_clipboard_request().as_deref(), Some("ALPHA=one"));
}

#[test]
fn env_copy_is_rejected_outside_the_env_tab() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.inspect.env_vars = vec![env("ALPHA", "one")];
    app.focused_pane = PaneId::LogsInspector;
    app.inspector_tab = InspectorTab::Logs;
    draw(&mut app, 120, 36);
    app.handle_key(key(KeyCode::Char('y')));
    assert!(app.take_clipboard_request().is_none());
}

#[test]
fn scrolling_back_to_the_log_tail_resumes_follow() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.focused_pane = PaneId::LogsInspector;
    app.inspector_tab = InspectorTab::Logs;
    for index in 0..40 {
        app.logs
            .push_raw_line(None, &format!("line {index}"), false);
    }
    draw(&mut app, 120, 36);

    app.handle_key(key(KeyCode::Up));
    assert!(!app.logs.follow_tail, "scrolling up pauses follow");
    for _ in 0..200 {
        app.handle_key(key(KeyCode::Down));
    }
    assert!(
        app.logs.follow_tail,
        "scrolling back to the bottom resumes follow"
    );
}

#[test]
fn prune_menu_requires_confirmation_and_sends_only_the_chosen_scope() {
    let (tx, mut rx) = mpsc::channel(8);
    let mut app = App::new(Options::default(), None, true, None, Some(tx));

    app.handle_key(key(KeyCode::Char('P')));
    assert!(matches!(app.modal, Modal::PruneMenu { selected: 0 }));

    app.handle_key(key(KeyCode::Char('4')));
    app.handle_key(key(KeyCode::Enter));
    match &app.modal {
        Modal::ConfirmDestructive(dialog) => assert_eq!(
            dialog.target,
            TargetId::PruneScope(PruneScope {
                images: true,
                containers: true,
                networks: true,
            })
        ),
        other => panic!("expected confirmation, got {other:?}"),
    }
    // Default focus is Cancel: Enter must not dispatch.
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.modal, Modal::None);
    assert!(rx.try_recv().is_err());

    app.handle_key(key(KeyCode::Char('P')));
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Tab));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(
        rx.try_recv(),
        Ok(BackendCommand::Prune {
            images: true,
            containers: false,
            networks: false,
        })
    ));
}

#[test]
fn prune_menu_mouse_selects_scope_and_run_opens_confirmation() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.handle_key(key(KeyCode::Char('P')));
    draw(&mut app, 120, 36);
    let geometry =
        crate::chrome::compose_menu_geometry(DEFAULT_TERMINAL_AREA, PruneAction::MENU.len())
            .unwrap();

    click_at(&mut app, geometry.rows.x + 2, geometry.rows.y + 2);
    assert!(
        matches!(app.modal, Modal::PruneMenu { selected: 2 }),
        "clicking the Networks row selects it without running"
    );
    click_at(&mut app, geometry.run.x, geometry.run.y);
    match &app.modal {
        Modal::ConfirmDestructive(dialog) => assert_eq!(
            dialog.target,
            TargetId::PruneScope(PruneScope {
                images: false,
                containers: false,
                networks: true,
            })
        ),
        other => panic!("expected confirmation, got {other:?}"),
    }
}

#[test]
fn inspect_lines_expose_structured_fields_and_attachment_metadata() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.inspect = ContainerInspectDetail {
        container_id: "abc".into(),
        image_id: "sha256:def".into(),
        command: "run".into(),
        working_dir: "/srv/app".into(),
        user: "1000".into(),
        privileged: true,
        added_capabilities: vec!["SYS_TIME".into()],
        healthcheck: "CMD true".into(),
        restart_policy: "always".into(),
        ports: vec!["0.0.0.0:8080->80/tcp".into()],
        networks: vec![NetworkAttachment {
            network_name: "app_net".into(),
            driver: String::new(),
            ipv4: "172.18.0.4".into(),
            ipv6: "fd00::4".into(),
            gateway: "172.18.0.1".into(),
            mac: "02:42:ac:12:00:04".into(),
            dns_names: vec!["api".into(), "api.local".into()],
        }],
        mounts: vec![MountPointInfo {
            kind: "volume".into(),
            source: "vol".into(),
            destination: "/data".into(),
            rw: false,
        }],
        env_vars: Vec::new(),
    };

    let text = app.inspect_lines().join("\n");
    for needle in [
        "WorkingDir : /srv/app",
        "User       : 1000",
        "Privileged : yes",
        "CapAdd     : SYS_TIME",
        "Health     : CMD true",
        "0.0.0.0:8080->80/tcp",
        "ipv6=fd00::4",
        "dns=api,api.local",
        "[volume] vol -> /data (ro)",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in {text}");
    }

    app.logs.filter_query = "Privileged".into();
    assert_eq!(app.inspect_lines().len(), 1);
}

fn rendered_text(app: &mut App, width: u16, height: u16) -> String {
    app.handle_resize(width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn tasks_card_shows_disk_breakdown_only_when_df_was_available() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.reclaimable_bytes = 4 * 1024;
    app.focused_pane = PaneId::TasksPulling;
    app.zoomed_pane = Some(PaneId::TasksPulling);
    let without_df = rendered_text(&mut app, 120, 36);
    assert!(without_df.contains("Disk reclaimable:"));
    assert!(!without_df.contains("Disk: IMG"));

    app.disk_usage = Some(DiskUsage {
        images: 1024,
        containers: 2048,
        volumes: 4096,
        build_cache: 0,
    });
    let with_df = rendered_text(&mut app, 120, 36);
    assert!(with_df.contains("Disk: IMG "));
    assert!(with_df.contains("CTR "));
    assert!(with_df.contains("VOL "));
    assert!(with_df.contains("CACHE "));
    assert!(with_df.contains("Disk reclaimable:"));
}

#[test]
fn log_filter_title_reports_the_match_count() {
    let mut app = App::new(Options::default(), None, true, None, None);
    app.focused_pane = PaneId::LogsInspector;
    for line in ["alpha", "beta", "alphabet"] {
        app.logs.push_raw_line(None, line, false);
    }
    app.logs.set_filter("alpha");
    let matching = rendered_text(&mut app, 120, 36);
    assert!(matching.contains("\"alpha\" · 2 matches"), "{matching}");

    app.logs.set_filter("zzz");
    let empty = rendered_text(&mut app, 120, 36);
    assert!(empty.contains("\"zzz\" · 0 matches"), "{empty}");
}
