use super::*;
use crate::{
    chrome::{
        resource_close_rect, resource_detail_rows_rect, resource_refresh_rect, resource_rows_rect,
        resource_tab_rects,
    },
    logs::sanitize_untrusted_text_cow,
    resources::{ResourceTab, ResourceTarget},
};

pub(super) fn draw_tabs(frame: &mut Frame, area: Rect, app: &App) {
    for (tab, rect) in ResourceTab::ALL.into_iter().zip(resource_tab_rects(area)) {
        if rect.is_empty() {
            continue;
        }
        let style = if tab == app.resources.tab {
            app.theme.selection_style().add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(app.theme.canvas).fg(app.theme.muted)
        };
        fill_rect(frame.buffer_mut(), rect, style);
        write_clipped(
            frame.buffer_mut(),
            rect.x,
            rect.y,
            usize::from(rect.width),
            tab.label(),
            style,
        );
    }
}

fn status(app: &App, tab: ResourceTab) -> (Cow<'_, str>, bool) {
    let (loaded, error, count) = match tab {
        ResourceTab::Networks => (
            app.resources.networks.loaded,
            app.resources.networks.error.as_deref(),
            app.resources.networks.items.len(),
        ),
        ResourceTab::Volumes => (
            app.resources.volumes.loaded,
            app.resources.volumes.error.as_deref(),
            app.resources.volumes.items.len(),
        ),
        ResourceTab::Context => return (Cow::Borrowed("Container context"), false),
    };
    if !app.daemon_connected {
        return (
            Cow::Borrowed(if loaded {
                "Offline; cached inventory"
            } else {
                "Offline; inventory unavailable"
            }),
            true,
        );
    }
    if let Some(error) = error {
        return (
            Cow::Owned(format!(
                "Error{}: {error}",
                if loaded { " (cached)" } else { "" }
            )),
            true,
        );
    }
    if tab == ResourceTab::Volumes && !app.resources.volume_warnings.is_empty() {
        return (
            Cow::Owned(format!(
                "Partial: {}",
                app.resources.volume_warnings.join("; ")
            )),
            true,
        );
    }
    if !loaded {
        return (Cow::Borrowed("Loading inventory..."), false);
    }
    if app.resources.refreshing {
        return (Cow::Borrowed("Refreshing; cached inventory"), false);
    }
    (
        Cow::Owned(format!(
            "{count} {} | read-only",
            tab.label().to_ascii_lowercase()
        )),
        false,
    )
}

pub(super) fn draw_list(frame: &mut Frame, area: Rect, app: &App) {
    let inside = inner(area);
    let theme = &app.theme;
    let icons = app.options.icons;
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    let (rows, rail) = resource_rows_rect(area, false);
    let (message, warning) = status(app, app.resources.tab);
    if inside.height >= 2 {
        let refresh = resource_refresh_rect(area);
        let width = refresh.map_or(inside.width, |rect| rect.x.saturating_sub(inside.x + 1));
        let safe = sanitize_untrusted_text_cow(&message);
        write_clipped(
            frame.buffer_mut(),
            inside.x,
            inside.y + 1,
            usize::from(width),
            &safe,
            base.fg(if warning { theme.warning } else { theme.muted }),
        );
        if let Some(rect) = refresh {
            write_clipped(
                frame.buffer_mut(),
                rect.x,
                rect.y,
                usize::from(rect.width),
                "[F5]",
                base.fg(theme.accent),
            );
        }
    }
    if rows.is_empty() {
        return;
    }
    let total = app.resources.count();
    let height = usize::from(rows.height);
    let top = app.resources.scroll().min(total.saturating_sub(height));
    if total == 0 {
        let loaded = match app.resources.tab {
            ResourceTab::Networks => app.resources.networks.loaded,
            _ => app.resources.volumes.loaded,
        };
        let message = if warning {
            "(inventory unavailable or partial)"
        } else if !loaded {
            "(loading...)"
        } else if app.resources.tab == ResourceTab::Networks {
            "(no networks)"
        } else {
            "(no volumes)"
        };
        write_clipped(
            frame.buffer_mut(),
            rows.x,
            rows.y,
            usize::from(rows.width),
            message,
            base.fg(theme.muted),
        );
    }
    for row in 0..height.min(total.saturating_sub(top)) {
        let index = top + row;
        let (name, driver, references) = match app.resources.tab {
            ResourceTab::Networks => {
                let item = &app.resources.networks.items[index];
                (&item.name, &item.driver, item.containers.len())
            }
            ResourceTab::Volumes => {
                let item = &app.resources.volumes.items[index];
                (&item.name, &item.driver, item.containers.len())
            }
            ResourceTab::Context => return,
        };
        let selected = index == app.resources.selected();
        let focused = app.focused_pane == PaneId::NetworksMounts;
        let style = if selected {
            let style = theme.selection_style();
            if focused {
                style.add_modifier(Modifier::BOLD)
            } else {
                style
            }
        } else {
            base
        };
        let y = rows.y + row as u16;
        fill_rect(
            frame.buffer_mut(),
            Rect::new(rows.x, y, rows.width, 1),
            style,
        );
        let marker_width = rows.width.min(2);
        write_clipped(
            frame.buffer_mut(),
            rows.x,
            y,
            usize::from(marker_width),
            if selected { "> " } else { "  " },
            style,
        );
        let reference_width = if rows.width >= 20 { 7 } else { 0 };
        let driver_width = if rows.width >= 34 { 10 } else { 0 };
        let width = rows
            .width
            .saturating_sub(marker_width + reference_width + driver_width);
        let safe_name = sanitize_untrusted_text_cow(name);
        let text = fit_str_with_ellipsis(&safe_name, usize::from(width), icons);
        write_clipped(
            frame.buffer_mut(),
            rows.x + marker_width,
            y,
            usize::from(width),
            &text,
            style,
        );
        if driver_width > 0 {
            let safe_driver = sanitize_untrusted_text_cow(driver);
            let text = fit_str_with_ellipsis(&safe_driver, usize::from(driver_width - 1), icons);
            write_clipped(
                frame.buffer_mut(),
                rows.right() - reference_width - driver_width,
                y,
                usize::from(driver_width - 1),
                &text,
                style,
            );
        }
        if reference_width > 0 {
            write_clipped(
                frame.buffer_mut(),
                rows.right() - reference_width,
                y,
                usize::from(reference_width),
                &format!("ref:{references}"),
                style,
            );
        }
    }
    if let Some(rail) = rail {
        scrollbar::render_vertical(
            frame.buffer_mut(),
            rail,
            total,
            height,
            top,
            app.focused_pane == PaneId::NetworksMounts,
            theme,
            icons,
        );
    }
}

pub(super) fn draw_detail(
    frame: &mut Frame,
    area: Rect,
    target: &ResourceTarget,
    scroll: usize,
    horizontal: usize,
    app: &App,
) {
    let Some(modal) = help_modal_rect(area) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resource details need at least 40x10. Esc closes.",
            &app.theme,
            app.options.icons,
        );
        return;
    };
    let theme = &app.theme;
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    frame.render_widget(Clear, modal);
    let title = match target {
        ResourceTarget::Network(_) => " Network details ",
        ResourceTarget::Volume(_) => " Volume details ",
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_set(border_set(app.options.icons))
            .border_style(base.fg(theme.accent))
            .style(base)
            .title(title),
        modal,
    );
    if let Some(close) = resource_close_rect(area) {
        write_clipped(
            frame.buffer_mut(),
            close.x,
            close.y,
            usize::from(close.width),
            "[Esc] Close",
            base.fg(theme.accent),
        );
    }
    let inside = inner(modal);
    let tab = match target {
        ResourceTarget::Network(_) => ResourceTab::Networks,
        ResourceTarget::Volume(_) => ResourceTab::Volumes,
    };
    let (message, warning) = status(app, tab);
    let message = if warning {
        message
    } else {
        Cow::Borrowed("Read-only; references include stopped containers")
    };
    let safe = sanitize_untrusted_text_cow(&message);
    write_clipped(
        frame.buffer_mut(),
        inside.x,
        inside.y,
        usize::from(inside.width),
        &safe,
        base.fg(if warning { theme.warning } else { theme.muted }),
    );
    let Some((rows, rail)) = resource_detail_rows_rect(area) else {
        return;
    };
    let Some(detail) = app.resources.detail(target) else {
        write_clipped(
            frame.buffer_mut(),
            rows.x,
            rows.y,
            usize::from(rows.width),
            "Resource no longer in latest inventory",
            base.fg(theme.warning),
        );
        return;
    };
    let total = detail.field_count();
    let height = usize::from(rows.height);
    let top = scroll.min(total.saturating_sub(height));
    for row in 0..height.min(total.saturating_sub(top)) {
        let Some((label, value)) = detail.field(top + row) else {
            break;
        };
        let y = rows.y + row as u16;
        let label_width = rows.width.min(14);
        write_clipped(
            frame.buffer_mut(),
            rows.x + 1,
            y,
            usize::from(label_width.saturating_sub(1)),
            label,
            base.fg(theme.muted),
        );
        let width = rows.width.saturating_sub(15);
        let safe = sanitize_untrusted_text_cow(&value);
        let visible = slice_from_col(&safe, horizontal);
        write_clipped(
            frame.buffer_mut(),
            rows.x + 15,
            y,
            usize::from(width),
            visible,
            base,
        );
    }
    if let Some(rail) = rail {
        scrollbar::render_vertical(
            frame.buffer_mut(),
            rail,
            total,
            height,
            top,
            true,
            theme,
            app.options.icons,
        );
    }
}
