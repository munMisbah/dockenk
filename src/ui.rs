//! Pure Ratatui renderer for Dockenk's 6-card Bento cockpit and Floating PTY Bash Terminal.
//!
//! Inherits Notefart's visual DNA:
//! - Transparent terminal canvas (`Color::Reset` via `theme.canvas`)
//! - Rounded full-frame cards (`╭─ ... ─╮`, or `+--+` in ASCII mode)
//! - Multi-signal focus hierarchy (`theme.accent` + `Modifier::BOLD` + `●` / `*` marker)
//! - Nerd Fonts v3 icons (`IconMode::Nerd` default) with `Unicode` and `Ascii` fallbacks
//! - Internal 1-column vertical scrollbars (`crate::scrollbar::render_vertical`)
//! - Strict zero blocking I/O and full sanitization of untrusted Docker strings

use std::borrow::Cow;
use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    symbols::border,
    text::{Line, Span},
    widgets::{Block, Borders, Clear},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{
    App, AppearanceDraft, ConfirmDialog, DestructiveKind, Modal, PruneAction, RenderHits,
    ScrollRail, ScrollTarget, TargetId,
};
use crate::chrome::{
    AppearanceControls, ComposeMenuGeometry, InspectorTab, LayoutMode, PaneId, PullImageGeometry,
    appearance_control_rects, appearance_modal_rect, compose_menu_geometry, compute_bento_geometry,
    confirm_button_rects, confirm_modal_rect, floating_pty_modal_rect, help_modal_rect, inner,
    pull_image_geometry, scroll_rows,
};
use crate::compose::{ComposeAction, ContainerSummary, ExplorerItem};
use crate::docker::TaskStatus;
use crate::field::Field;
use crate::help::help_sections;
use crate::highlight::{self, LogToken};
use crate::logs::{LogSeverity, SanitizedLogLine};
use crate::pty::PtySessionState;
use crate::scrollbar;
use crate::stats::{format_bytes, format_bytes_compact, format_rate};
use crate::text::sanitize_ui_cow;
use crate::theme::{
    self, ChromeIcon, ColorMode, IconMode, ImageCategory, SyntaxToken, Theme, ThemeKind,
};

mod resources;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const ASCII_BORDER: border::Set = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

/// Pure renderer for the entire Dockenk frame.
///
/// Updates `app.geometry` and marks `app.geometry_valid = true` so subsequent mouse
/// hit-testing matches the exact rectangles rendered in this frame.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let mut hits = RenderHits::default();
    let geom = compute_bento_geometry(area, app.ratios, app.focused_pane, app.zoomed_pane);
    app.geometry = Some(geom);
    app.geometry_valid = true;

    let theme = app.theme;
    let icons = app.options.icons;
    fill_rect(
        frame.buffer_mut(),
        area,
        Style::default().bg(theme.canvas).fg(theme.fg),
    );

    if geom.mode == LayoutMode::TooSmall {
        app.hits = RenderHits::default();
        draw_too_small_guard(frame, area, &theme, icons);
        draw_active_modal(frame, area, app);
        return;
    }

    if let Some(header_rect) = geom.header {
        draw_header(frame, header_rect, geom.mode == LayoutMode::FullBento, app);
    }

    if let Some(rect) = geom.explorer {
        draw_explorer_card(frame, rect, app, &mut hits);
    }
    if let Some(div) = geom.vertical_divider {
        draw_vertical_divider(frame, div, app);
    }
    if let Some(rect) = geom.live_stats {
        draw_live_stats_card(frame, rect, app);
    }
    if let Some(rect) = geom.logs_inspector {
        draw_logs_inspector_card(frame, rect, app, &mut hits);
    }
    if let Some(rect) = geom.images {
        draw_images_card(frame, rect, app, &mut hits);
    }
    if let Some(rect) = geom.networks_mounts {
        draw_networks_mounts_card(frame, rect, app, &mut hits);
    }
    if let Some(rect) = geom.tasks_pulling {
        draw_tasks_pulling_card(frame, rect, app, &mut hits);
    }

    draw_status_dock(frame, geom.status, geom.mode == LayoutMode::FullBento, app);
    if let Some(helper_rect) = geom.helper {
        draw_helper_bar(frame, helper_rect, app, &mut hits);
    }
    app.hits = hits;

    draw_active_modal(frame, area, app);
}

// ---------------------------------------------------------------------------
// Sanitization, truncation, and clipped buffer primitives
// ---------------------------------------------------------------------------

fn ellipsis_for_mode(icons: IconMode) -> (&'static str, usize) {
    match icons {
        IconMode::Ascii => ("...", 3),
        IconMode::Nerd | IconMode::Unicode => ("…", 1),
    }
}

fn fit_str_with_ellipsis(s: &str, max_width: usize, icons: IconMode) -> Cow<'_, str> {
    if max_width == 0 {
        return Cow::Borrowed("");
    }
    let full_width = UnicodeWidthStr::width(s);
    if full_width <= max_width {
        return Cow::Borrowed(s);
    }
    let (ellipsis, ellipsis_w) = ellipsis_for_mode(icons);
    if max_width <= ellipsis_w {
        return Cow::Borrowed(if max_width == ellipsis_w {
            ellipsis
        } else {
            &ellipsis[..max_width]
        });
    }
    let target = max_width - ellipsis_w;
    let mut cur = 0usize;
    let mut end_byte = 0usize;
    for (idx, g) in s.grapheme_indices(true) {
        let gw = UnicodeWidthStr::width(g);
        if cur + gw > target {
            break;
        }
        cur += gw;
        end_byte = idx + g.len();
    }
    let mut out = String::with_capacity(end_byte + ellipsis.len());
    out.push_str(&s[..end_byte]);
    out.push_str(ellipsis);
    Cow::Owned(out)
}

fn fill_rect(buf: &mut Buffer, rect: Rect, style: Style) {
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ").set_style(style);
            }
        }
    }
}

fn write_clipped(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: usize,
    text: &str,
    style: Style,
) -> u16 {
    if max_width == 0 {
        return 0;
    }
    let mut col = 0usize;
    for g in text.graphemes(true) {
        let gw = UnicodeWidthStr::width(g);
        if gw == 0 {
            continue;
        }
        if col + gw > max_width {
            for k in col..max_width {
                if let Some(cell) = buf.cell_mut((x + k as u16, y)) {
                    cell.set_symbol(" ").set_style(style);
                }
            }
            return max_width as u16;
        }
        let sx = x + col as u16;
        if let Some(cell) = buf.cell_mut((sx, y)) {
            cell.set_symbol(g).set_style(style);
        }
        for w in 1..gw {
            if let Some(cell) = buf.cell_mut((sx + w as u16, y)) {
                cell.reset();
                cell.set_style(style);
            }
        }
        col += gw;
    }
    col as u16
}

fn border_set(icons: IconMode) -> border::Set {
    if icons == IconMode::Ascii {
        ASCII_BORDER
    } else {
        border::ROUNDED
    }
}

fn render_card_frame(
    frame: &mut Frame,
    area: Rect,
    pane: PaneId,
    title_text: String,
    right_title: Option<Line<'static>>,
    app: &App,
) {
    if area.is_empty() {
        return;
    }
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == pane;
    let zoomed = app.zoomed_pane == Some(pane);
    let icon = theme::chrome_icon(pane.chrome_icon(), icons);
    let (border_style, title_style) = if focused {
        (
            Style::default()
                .bg(theme.canvas)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            Style::default().bg(theme.canvas).fg(theme.border),
            Style::default().bg(theme.canvas).fg(theme.muted),
        )
    };

    let mut left_spans = Vec::with_capacity(7);
    left_spans.push(Span::raw(" "));
    if focused {
        left_spans.push(Span::styled(theme::focus_marker(icons), title_style));
        left_spans.push(Span::raw(" "));
    }
    left_spans.push(Span::styled(icon, title_style.add_modifier(Modifier::BOLD)));
    left_spans.push(Span::raw(" "));
    left_spans.push(Span::styled(title_text, title_style));
    left_spans.push(Span::raw(" "));

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(border_style)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(left_spans));

    if zoomed {
        let zoom_line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "[ZOOM: z to restore]",
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ])
        .alignment(Alignment::Right);
        block = block.title_top(zoom_line);
    } else if let Some(rt) = right_title {
        block = block.title_top(rt.alignment(Alignment::Right));
    }

    frame.render_widget(block, area);
}

fn image_category_color(cat: ImageCategory, theme: &Theme) -> Color {
    match cat {
        ImageCategory::Database => theme.syntax(SyntaxToken::Function),
        ImageCategory::CacheQueue => theme.warning,
        ImageCategory::WebProxy => theme.syntax(SyntaxToken::Type),
        ImageCategory::NodeJs => theme.success,
        ImageCategory::Rust => theme.warning,
        ImageCategory::Python => theme.accent,
        ImageCategory::Go => theme.syntax(SyntaxToken::Type),
        ImageCategory::LinuxBase => theme.muted,
        ImageCategory::GenericContainer => theme.fg,
    }
}

fn container_status_color(state: &str, healthy_or_zero_exit: bool, theme: &Theme) -> Color {
    if state.eq_ignore_ascii_case("running") {
        if healthy_or_zero_exit {
            theme.success
        } else {
            theme.warning
        }
    } else if state.eq_ignore_ascii_case("starting")
        || state.eq_ignore_ascii_case("restarting")
        || state.eq_ignore_ascii_case("paused")
        || state.eq_ignore_ascii_case("removing")
    {
        theme.warning
    } else if state.eq_ignore_ascii_case("dead") || !healthy_or_zero_exit {
        theme.error
    } else {
        theme.muted
    }
}

fn selected_container(app: &App) -> Option<&ContainerSummary> {
    let id = app.selected_container_id.as_deref()?;
    app.containers.iter().find(|c| c.id == id)
}

/// Resolves the driver for a container attachment from the global inventory.
fn resource_network_driver(app: &App, name: &str) -> String {
    app.resources
        .networks
        .items
        .iter()
        .find(|network| network.name == name)
        .map(|network| network.driver.clone())
        .unwrap_or_default()
}

fn is_remote_unencrypted_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("http://") {
        !(rest.starts_with("127.0.0.1")
            || rest.starts_with("localhost")
            || rest.starts_with("[::1]"))
    } else {
        false
    }
}

// ---------------------------------------------------------------------------
// TooSmall Guard
// ---------------------------------------------------------------------------

fn draw_too_small_guard(frame: &mut Frame, area: Rect, theme: &Theme, icons: IconMode) {
    if area.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let full_msg = "Resize terminal (min 40x10) or press Ctrl+Q to quit";
    let msg = if UnicodeWidthStr::width(full_msg) <= area.width as usize {
        full_msg
    } else if area.width >= 20 {
        "Resize or Ctrl+Q"
    } else {
        "Ctrl+Q"
    };
    let fitted = fit_str_with_ellipsis(msg, area.width as usize, icons);
    let w = UnicodeWidthStr::width(fitted.as_ref()) as u16;
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height / 2;
    write_clipped(
        buf,
        x,
        y,
        area.right().saturating_sub(x) as usize,
        fitted.as_ref(),
        Style::default()
            .bg(theme.canvas)
            .fg(theme.warning)
            .add_modifier(Modifier::BOLD),
    );
}

// ---------------------------------------------------------------------------
// Header (Full 3-row framed / Compact 1-row unframed)
// ---------------------------------------------------------------------------

fn draw_header(frame: &mut Frame, area: Rect, framed: bool, app: &App) {
    if area.is_empty() {
        return;
    }
    let theme = &app.theme;
    let icons = app.options.icons;
    let dock_icon = theme::chrome_icon(ChromeIcon::Dockenk, icons);

    let mut running = 0usize;
    let mut paused = 0usize;
    let mut exited = 0usize;
    let mut stacks = HashSet::new();
    for c in &app.containers {
        if let Some(proj) = &c.compose_project {
            stacks.insert(proj.as_str());
        }
        if c.state.eq_ignore_ascii_case("running") {
            running += 1;
        } else if c.state.eq_ignore_ascii_case("paused")
            || c.state.eq_ignore_ascii_case("restarting")
        {
            paused += 1;
        } else {
            exited += 1;
        }
    }
    let total_img_bytes: u64 = app.images.iter().map(|i| i.size_bytes).sum();
    let pty_count = app.pty_sessions.len();
    let clean_host = sanitize_ui_cow(&app.host_display);
    let unencrypted = is_remote_unencrypted_host(&app.host_display);

    if framed {
        let left_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                dock_icon,
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                format!("Dockenk v{APP_VERSION}"),
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]);

        let mut right_spans = vec![Span::raw(" ")];
        if unencrypted {
            right_spans.push(Span::styled(
                "[UNENCRYPTED HTTP] ",
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if !app.daemon_connected {
            right_spans.push(Span::styled(
                "[OFFLINE] ",
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        right_spans.push(Span::styled(
            format!("ctx: {clean_host}"),
            Style::default().bg(theme.canvas).fg(theme.muted),
        ));
        if let Some(ver) = &app.daemon_version {
            right_spans.push(Span::styled(
                format!(" ({})", sanitize_ui_cow(ver)),
                Style::default().bg(theme.canvas).fg(theme.muted),
            ));
        }
        right_spans.push(Span::raw(" "));

        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(border_set(icons))
            .border_style(Style::default().bg(theme.canvas).fg(theme.border))
            .style(Style::default().bg(theme.canvas).fg(theme.fg))
            .title(left_title)
            .title_top(Line::from(right_spans).alignment(Alignment::Right));
        frame.render_widget(block, area);

        let inside = inner(area);
        if inside.is_empty() {
            return;
        }
        let buf = frame.buffer_mut();
        let mut x = inside.x + 1;
        let right = inside.right();
        let y = inside.y;

        let write_seg = |buf: &mut Buffer, x: &mut u16, text: &str, style: Style| {
            let avail = right.saturating_sub(*x) as usize;
            if avail > 0 {
                let w = write_clipped(buf, *x, y, avail, text, style);
                *x = x.saturating_add(w);
            }
        };

        let base = Style::default().bg(theme.canvas).fg(theme.fg);
        let muted = Style::default().bg(theme.canvas).fg(theme.muted);
        let bold_accent = Style::default()
            .bg(theme.canvas)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);

        // Compose stacks
        write_seg(buf, &mut x, theme::compose_icon(true, icons), bold_accent);
        write_seg(
            buf,
            &mut x,
            &format!(" Compose: {} stacks   ", stacks.len()),
            base,
        );

        // Containers
        let c_icon = theme::chrome_icon(ChromeIcon::Explorer, icons);
        write_seg(buf, &mut x, c_icon, bold_accent);
        write_seg(buf, &mut x, " Containers: ", base);
        write_seg(
            buf,
            &mut x,
            &format!("{running} running"),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.success)
                .add_modifier(Modifier::BOLD),
        );
        let dot = if icons == IconMode::Ascii {
            " | "
        } else {
            " · "
        };
        write_seg(buf, &mut x, dot, muted);
        write_seg(
            buf,
            &mut x,
            &format!("{paused} paused"),
            Style::default().bg(theme.canvas).fg(theme.warning),
        );
        write_seg(buf, &mut x, dot, muted);
        write_seg(buf, &mut x, &format!("{exited} exited   "), muted);

        // Images
        let img_icon = theme::chrome_icon(ChromeIcon::Images, icons);
        write_seg(buf, &mut x, img_icon, bold_accent);
        write_seg(
            buf,
            &mut x,
            &format!(
                " Images: {} ({})   ",
                app.images.len(),
                format_bytes(total_img_bytes)
            ),
            base,
        );

        // Active PTY badge
        if pty_count > 0 {
            let pty_icon = theme::chrome_icon(ChromeIcon::FloatingTerminal, icons);
            write_seg(
                buf,
                &mut x,
                &format!("{pty_icon} PTY: {pty_count}"),
                bold_accent,
            );
        }
    } else {
        let buf = frame.buffer_mut();
        let base = Style::default().bg(theme.canvas).fg(theme.fg);
        fill_rect(buf, area, base);
        let summary = format!(
            " {dock_icon} Dockenk v{APP_VERSION}  up:{running} paused:{paused} off:{exited}  imgs:{}  pty:{pty_count}  [{clean_host}]",
            app.images.len()
        );
        let fitted = fit_str_with_ellipsis(&summary, area.width as usize, icons);
        write_clipped(
            buf,
            area.x,
            area.y,
            area.width as usize,
            fitted.as_ref(),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    }
}

// ---------------------------------------------------------------------------
// Vertical Divider Grip (`⋮` / `|`)
// ---------------------------------------------------------------------------

fn draw_vertical_divider(frame: &mut Frame, div: Rect, app: &App) {
    if div.is_empty() {
        return;
    }
    let theme = &app.theme;
    let icons = app.options.icons;
    let buf = frame.buffer_mut();

    let touches_focus = matches!(
        app.focused_pane,
        PaneId::Explorer | PaneId::LiveStats | PaneId::LogsInspector
    );
    let bg_style = Style::default().bg(theme.canvas).fg(theme.border);
    let grip_style = if touches_focus {
        Style::default()
            .bg(theme.canvas)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        bg_style
    };

    fill_rect(buf, div, bg_style);
    let mid_y = div.y + div.height / 2;
    if let Some(cell) = buf.cell_mut((div.x, mid_y)) {
        cell.set_symbol(theme::divider_grip(icons))
            .set_style(grip_style);
    }
}

// ---------------------------------------------------------------------------
// Card 1: Explorer (Compose Projects & Containers Tree)
// ---------------------------------------------------------------------------

fn draw_explorer_card(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == PaneId::Explorer;

    let inside = inner(area);
    let filter_label = format!("{} Filter ", theme::chrome_icon(ChromeIcon::Search, icons));
    let filter_label_w = UnicodeWidthStr::width(filter_label.as_str()) as u16;
    let filter_chip = (!inside.is_empty() && inside.width >= filter_label_w + 8).then_some(());
    let right_title = filter_chip.map(|()| {
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                filter_label.clone(),
                Style::default().bg(theme.canvas).fg(theme.muted),
            ),
            Span::raw(" "),
        ])
        .alignment(Alignment::Right)
    });

    render_card_frame(
        frame,
        area,
        PaneId::Explorer,
        format!("Explorer ({})", app.containers.len()),
        right_title,
        app,
    );

    if inside.is_empty() {
        return;
    }
    if filter_chip.is_some() {
        hits.explorer_filter = Some(Rect::new(
            area.right().saturating_sub(filter_label_w + 3),
            area.y,
            filter_label_w,
            1,
        ));
    }

    let mut list_area = inside;
    if (app.explorer_filter_editing || !app.explorer_filter.text().trim().is_empty())
        && inside.height >= 2
    {
        let buf = frame.buffer_mut();
        let bar_style = Style::default().bg(theme.canvas).fg(theme.fg);
        fill_rect(
            buf,
            Rect::new(inside.x, inside.y, inside.width, 1),
            bar_style,
        );
        let prefix = format!(
            " {} Filter: ",
            theme::chrome_icon(ChromeIcon::Search, icons)
        );
        let prefix_w = UnicodeWidthStr::width(prefix.as_str()) as u16;
        write_clipped(
            buf,
            inside.x,
            inside.y,
            inside.width as usize,
            &prefix,
            Style::default()
                .bg(theme.canvas)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        let field_rect = Rect::new(
            inside.x.saturating_add(prefix_w),
            inside.y,
            inside.width.saturating_sub(prefix_w + 1),
            1,
        );
        render_field_inline(buf, field_rect, &app.explorer_filter, true, theme, icons);
        list_area = Rect::new(inside.x, inside.y + 1, inside.width, inside.height - 1);
    }

    let (rows_rect, rail_opt) = scroll_rows(list_area);
    if let Some(rail) = rail_opt {
        let view = usize::from(rows_rect.height);
        let total = app.explorer_items.len();
        hits.rails.push(ScrollRail {
            target: ScrollTarget::Explorer,
            rail,
            total,
            view,
            offset: app.explorer_scroll.min(total.saturating_sub(view)),
        });
    }
    let buf = frame.buffer_mut();
    let base_style = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, rows_rect, base_style);

    let items = &app.explorer_items;
    if items.is_empty() {
        let msg = fit_str_with_ellipsis("(no containers)", rows_rect.width as usize, icons);
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            msg.as_ref(),
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let view_h = usize::from(rows_rect.height);
        let max_scroll = items.len().saturating_sub(view_h);
        let top = app.explorer_scroll.min(max_scroll);
        let slot_w = theme::icon_slot(icons);

        for row_idx in 0..rows_rect.height {
            let idx = top + usize::from(row_idx);
            if idx >= items.len() {
                break;
            }
            let y = rows_rect.y + row_idx;
            let is_selected = idx == app.explorer_selected;
            let row_style = if is_selected {
                let s = theme.selection_style();
                if focused {
                    s.add_modifier(Modifier::BOLD)
                } else {
                    s
                }
            } else {
                base_style
            };
            if is_selected {
                fill_rect(
                    buf,
                    Rect::new(rows_rect.x, y, rows_rect.width, 1),
                    row_style,
                );
            }

            let right = rows_rect.right();
            let mut x = rows_rect.x;
            let marker = if is_selected && focused { ">" } else { " " };
            x += write_clipped(
                buf,
                x,
                y,
                right.saturating_sub(x) as usize,
                marker,
                row_style,
            );

            match &items[idx] {
                ExplorerItem::ComposeHeader {
                    project,
                    running,
                    total,
                    expanded,
                    ..
                } => {
                    let chev = theme::chevron(*expanded, icons);
                    let chev_style = if is_selected {
                        row_style
                    } else {
                        Style::default().bg(theme.canvas).fg(theme.muted)
                    };
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        2.min(right.saturating_sub(x) as usize),
                        chev,
                        chev_style,
                    );
                    x = x.saturating_add(1).min(right);

                    let c_icon = theme::compose_icon(*expanded, icons);
                    let c_style = if is_selected {
                        row_style.add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    };
                    let icon_avail = (slot_w as usize).min(right.saturating_sub(x) as usize);
                    if icon_avail > 0 {
                        write_clipped(buf, x, y, icon_avail, c_icon, c_style);
                        x = x.saturating_add(slot_w).min(right);
                    }

                    let badge = format!("[{running}/{total}]");
                    let badge_w = UnicodeWidthStr::width(badge.as_str()) as u16;
                    let badge_color = if *total > 0 && *running == *total {
                        theme.success
                    } else if *running > 0 {
                        theme.warning
                    } else {
                        theme.muted
                    };
                    let badge_style = if is_selected {
                        row_style
                    } else {
                        Style::default().bg(theme.canvas).fg(badge_color)
                    };

                    let avail = right.saturating_sub(x);
                    let show_badge = avail > badge_w + 4;
                    let name_budget = if show_badge {
                        avail.saturating_sub(badge_w + 1) as usize
                    } else {
                        avail as usize
                    };
                    let clean_proj = sanitize_ui_cow(project);
                    let fitted = fit_str_with_ellipsis(clean_proj.as_ref(), name_budget, icons);
                    write_clipped(
                        buf,
                        x,
                        y,
                        name_budget,
                        fitted.as_ref(),
                        row_style.add_modifier(Modifier::BOLD),
                    );

                    if show_badge {
                        let bx = right.saturating_sub(badge_w);
                        write_clipped(buf, bx, y, badge_w as usize, &badge, badge_style);
                    }
                }
                ExplorerItem::StandaloneHeader { count, expanded } => {
                    let chev = theme::chevron(*expanded, icons);
                    let chev_style = if is_selected {
                        row_style
                    } else {
                        Style::default().bg(theme.canvas).fg(theme.muted)
                    };
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        2.min(right.saturating_sub(x) as usize),
                        chev,
                        chev_style,
                    );
                    x = x.saturating_add(1).min(right);

                    let g_icon = match icons {
                        IconMode::Nerd => "\u{F01A7}",
                        IconMode::Unicode => "▫",
                        IconMode::Ascii => "[G]",
                    };
                    let g_style = if is_selected {
                        row_style.add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.muted)
                            .add_modifier(Modifier::BOLD)
                    };
                    let icon_avail = (slot_w as usize).min(right.saturating_sub(x) as usize);
                    if icon_avail > 0 {
                        write_clipped(buf, x, y, icon_avail, g_icon, g_style);
                        x = x.saturating_add(slot_w).min(right);
                    }

                    let badge = format!("[{count}]");
                    let badge_w = badge.len() as u16;
                    let avail = right.saturating_sub(x);
                    let show_badge = avail > badge_w + 4;
                    let name_budget = if show_badge {
                        avail.saturating_sub(badge_w + 1) as usize
                    } else {
                        avail as usize
                    };
                    let fitted = fit_str_with_ellipsis("standalone", name_budget, icons);
                    write_clipped(buf, x, y, name_budget, fitted.as_ref(), row_style);
                    if show_badge {
                        let bx = right.saturating_sub(badge_w);
                        write_clipped(
                            buf,
                            bx,
                            y,
                            badge_w as usize,
                            &badge,
                            if is_selected {
                                row_style
                            } else {
                                Style::default().bg(theme.canvas).fg(theme.muted)
                            },
                        );
                    }
                }
                ExplorerItem::Container(index) => {
                    let c = &app.containers[*index];
                    // Indent 2 spaces under group
                    x = x.saturating_add(2).min(right);

                    // Container status icon
                    let st_icon =
                        theme::container_status_icon(&c.state, c.healthy_or_zero_exit, icons);
                    let st_style = if is_selected {
                        row_style.add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .bg(theme.canvas)
                            .fg(container_status_color(
                                &c.state,
                                c.healthy_or_zero_exit,
                                theme,
                            ))
                            .add_modifier(Modifier::BOLD)
                    };
                    if x + slot_w <= right {
                        write_clipped(buf, x, y, slot_w as usize, st_icon, st_style);
                        x = x.saturating_add(slot_w + 1).min(right);
                    }

                    // Auto-classified image icon
                    let cat = theme::classify_image(&c.image);
                    let im_icon = theme::image_icon(&c.image, icons);
                    let im_style = if is_selected {
                        row_style.add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .bg(theme.canvas)
                            .fg(image_category_color(cat, theme))
                            .add_modifier(Modifier::BOLD)
                    };
                    if x + slot_w <= right {
                        write_clipped(buf, x, y, slot_w as usize, im_icon, im_style);
                        x = x.saturating_add(slot_w + 1).min(right);
                    }

                    // Optional active PTY session badge
                    let has_pty = app.pty_sessions.contains_key(&c.id);
                    if has_pty && x + slot_w <= right {
                        let pty_sym = theme::chrome_icon(ChromeIcon::FloatingTerminal, icons);
                        let pty_style = if is_selected {
                            row_style.add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .bg(theme.canvas)
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        };
                        write_clipped(buf, x, y, slot_w as usize, pty_sym, pty_style);
                        x = x.saturating_add(slot_w + 1).min(right);
                    }

                    // Right hint: port summary while running, otherwise Docker's
                    // uptime/exit status text (e.g. "Up 4 hours" / "Exited (0)").
                    let hint_raw =
                        if !c.ports_summary.is_empty() && c.state.eq_ignore_ascii_case("running") {
                            sanitize_ui_cow(&c.ports_summary)
                        } else if !c.status.is_empty() {
                            sanitize_ui_cow(&c.status)
                        } else {
                            sanitize_ui_cow(&c.state)
                        };
                    let hint = fit_str_with_ellipsis(hint_raw.as_ref(), 12, icons);
                    let hint_w = UnicodeWidthStr::width(hint.as_ref()) as u16;
                    let avail = right.saturating_sub(x);
                    let show_hint = !hint.is_empty() && avail > hint_w + 6;
                    let name_budget = if show_hint {
                        avail.saturating_sub(hint_w + 1) as usize
                    } else {
                        avail as usize
                    };

                    let clean_name = sanitize_ui_cow(&c.name);
                    let fitted_name =
                        fit_str_with_ellipsis(clean_name.as_ref(), name_budget, icons);
                    write_clipped(buf, x, y, name_budget, fitted_name.as_ref(), row_style);

                    if show_hint {
                        let hx = right.saturating_sub(hint_w);
                        let hint_style = if is_selected {
                            row_style
                        } else {
                            Style::default().bg(theme.canvas).fg(theme.muted)
                        };
                        write_clipped(buf, hx, y, hint_w as usize, hint.as_ref(), hint_style);
                    }
                }
            }
        }
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(
            buf,
            rail,
            items.len(),
            usize::from(rows_rect.height),
            app.explorer_scroll,
            focused,
            theme,
            icons,
        );
    }
}

// ---------------------------------------------------------------------------
// Card 2: Live Stats (CPU, MEM, Net I/O, Block I/O, PIDs)
// ---------------------------------------------------------------------------

fn gauge_color(percent: f64, normal: Color, theme: &Theme) -> (Color, &'static str, bool) {
    if percent >= 90.0 {
        (theme.error, "!!", true)
    } else if percent >= 70.0 {
        (theme.warning, "!", false)
    } else {
        (normal, "", false)
    }
}

fn render_bar(
    buf: &mut Buffer,
    area: Rect,
    pct: f64,
    color: Color,
    theme: &Theme,
    icons: IconMode,
) {
    let Rect { x, y, width, .. } = area;
    if width < 3 {
        return;
    }
    let (fill_ch, empty_ch) = if icons == IconMode::Ascii {
        ("#", "-")
    } else {
        ("━", "─")
    };
    let bracket_style = Style::default().bg(theme.canvas).fg(theme.muted);
    write_clipped(buf, x, y, 1, "[", bracket_style);
    write_clipped(buf, x + width - 1, y, 1, "]", bracket_style);

    let bar_w = width - 2;
    let clamped = pct.clamp(0.0, 100.0);
    let filled = ((clamped / 100.0) * f64::from(bar_w)).round() as u16;
    let filled = filled.min(bar_w);

    let fill_style = Style::default()
        .bg(theme.canvas)
        .fg(color)
        .add_modifier(Modifier::BOLD);
    let empty_style = Style::default().bg(theme.canvas).fg(theme.border);

    for i in 0..bar_w {
        let (sym, st) = if i < filled {
            (fill_ch, fill_style)
        } else {
            (empty_ch, empty_style)
        };
        if let Some(cell) = buf.cell_mut((x + 1 + i, y)) {
            cell.set_symbol(sym).set_style(st);
        }
    }
}

fn draw_live_stats_card(frame: &mut Frame, area: Rect, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let title = match selected_container(app) {
        Some(c) => format!(
            "Live Stats: {} ({})",
            sanitize_ui_cow(&c.name),
            sanitize_ui_cow(&c.short_id)
        ),
        None => "Live Stats".to_string(),
    };

    render_card_frame(frame, area, PaneId::LiveStats, title, None, app);

    let inside = inner(area);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    let muted = Style::default().bg(theme.canvas).fg(theme.muted);
    fill_rect(buf, inside, base);

    if selected_container(app).is_none() {
        let msg = fit_str_with_ellipsis(
            "Select a container in Explorer to stream live stats",
            inside.width.saturating_sub(2) as usize,
            icons,
        );
        write_clipped(
            buf,
            inside.x + 1,
            inside.y,
            inside.width.saturating_sub(1) as usize,
            msg.as_ref(),
            muted,
        );
        return;
    }

    let snap = &app.stats.current;
    let right_col_w: u16 = if inside.width >= 60 { 22 } else { 0 };
    let left_w = inside.width.saturating_sub(right_col_w + 2);
    let bar_w: u16 = if left_w >= 38 {
        20
    } else if left_w >= 26 {
        12
    } else {
        0
    };

    // Row 0: CPU + NET RX
    let y0 = inside.y;
    let (cpu_col, cpu_warn, cpu_bold) = gauge_color(snap.cpu_percent, theme.accent, theme);
    let mut cpu_num_style = Style::default().bg(theme.canvas).fg(cpu_col);
    if cpu_bold {
        cpu_num_style = cpu_num_style.add_modifier(Modifier::BOLD);
    }
    let mut x = inside.x + 1;
    write_clipped(buf, x, y0, 4, "CPU ", muted.add_modifier(Modifier::BOLD));
    x += 4;
    if bar_w > 0 {
        render_bar(
            buf,
            Rect::new(x, y0, bar_w, 1),
            snap.cpu_percent,
            cpu_col,
            theme,
            icons,
        );
        x += bar_w + 1;
    }
    let cpu_label = if snap.cpu_cores > 0 {
        format!(
            "{:5.1}%{} ({}c)",
            snap.cpu_percent, cpu_warn, snap.cpu_cores
        )
    } else {
        format!("{:5.1}%{}", snap.cpu_percent, cpu_warn)
    };
    let avail0 = (inside.x + 1 + left_w).saturating_sub(x) as usize;
    write_clipped(buf, x, y0, avail0, &cpu_label, cpu_num_style);

    if right_col_w > 0 {
        let rx = inside.right().saturating_sub(right_col_w);
        write_clipped(buf, rx, y0, 7, "NET RX ", muted);
        write_clipped(
            buf,
            rx + 7,
            y0,
            right_col_w.saturating_sub(7) as usize,
            &format_rate(snap.net_rx_rate),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.syntax(SyntaxToken::Number)),
        );
    }

    // Row 1: MEM + NET TX
    if inside.height >= 2 {
        let y1 = inside.y + 1;
        let (mem_col, mem_warn, mem_bold) = gauge_color(snap.mem_percent, theme.success, theme);
        let mut mem_num_style = Style::default().bg(theme.canvas).fg(mem_col);
        if mem_bold {
            mem_num_style = mem_num_style.add_modifier(Modifier::BOLD);
        }
        let mut x1 = inside.x + 1;
        write_clipped(buf, x1, y1, 4, "MEM ", muted.add_modifier(Modifier::BOLD));
        x1 += 4;
        if bar_w > 0 {
            render_bar(
                buf,
                Rect::new(x1, y1, bar_w, 1),
                snap.mem_percent,
                mem_col,
                theme,
                icons,
            );
            x1 += bar_w + 1;
        }
        let mem_label = if snap.mem_limit_bytes > 0 {
            format!(
                "{} / {} {:.0}%{}",
                format_bytes(snap.mem_used_bytes),
                format_bytes(snap.mem_limit_bytes),
                snap.mem_percent,
                mem_warn
            )
        } else {
            format!(
                "{} {:.0}%{}",
                format_bytes(snap.mem_used_bytes),
                snap.mem_percent,
                mem_warn
            )
        };
        let avail1 = (inside.x + 1 + left_w).saturating_sub(x1) as usize;
        write_clipped(buf, x1, y1, avail1, &mem_label, mem_num_style);

        if right_col_w > 0 {
            let rx = inside.right().saturating_sub(right_col_w);
            write_clipped(buf, rx, y1, 7, "NET TX ", muted);
            write_clipped(
                buf,
                rx + 7,
                y1,
                right_col_w.saturating_sub(7) as usize,
                &format_rate(snap.net_tx_rate),
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.syntax(SyntaxToken::Number)),
            );
        }
    }

    // Row 2: BLK I/O + PIDs
    if inside.height >= 3 {
        let y2 = inside.y + 2;
        let blk = format!(
            "BLK R: {}  W: {}",
            format_bytes(snap.blk_read_bytes),
            format_bytes(snap.blk_write_bytes)
        );
        write_clipped(buf, inside.x + 1, y2, left_w as usize, &blk, base);

        if right_col_w > 0 {
            let rx = inside.right().saturating_sub(right_col_w);
            write_clipped(buf, rx, y2, 7, "PIDs   ", muted);
            write_clipped(
                buf,
                rx + 7,
                y2,
                right_col_w.saturating_sub(7) as usize,
                &snap.pids.to_string(),
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    // Row 3: Healthcheck status from the inspect payload.
    if inside.height >= 4 {
        let y3 = inside.y + 3;
        let raw = if app.inspect.health_status.is_empty() {
            "n/a"
        } else {
            app.inspect.health_status.as_str()
        };
        let label = format!("Health: {raw}");
        let health = fit_str_with_ellipsis(&label, inside.width.saturating_sub(2) as usize, icons);
        let style = match raw {
            "healthy" => Style::default().bg(theme.canvas).fg(theme.success),
            "unhealthy" => Style::default().bg(theme.canvas).fg(theme.error),
            "starting" => Style::default().bg(theme.canvas).fg(theme.warning),
            _ => muted,
        };
        write_clipped(
            buf,
            inside.x + 1,
            y3,
            inside.width.saturating_sub(1) as usize,
            health.as_ref(),
            style,
        );
    }
}

// ---------------------------------------------------------------------------
// Card 3: Live Logs & Inspector (Logs / Env / Inspect/Mounts tabs)
// ---------------------------------------------------------------------------

fn draw_logs_inspector_card(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == PaneId::LogsInspector;

    let right_title = if !app.logs.filter_query.is_empty() {
        let clean_q = sanitize_ui_cow(&app.logs.filter_query);
        let fitted_q = fit_str_with_ellipsis(clean_q.as_ref(), 18, icons);
        let matches = app.logs.visible_lines().len();
        let plural = if matches == 1 { "match" } else { "matches" };
        Some(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!("[/] \"{fitted_q}\" · {matches} {plural}"),
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
    } else {
        let follow_txt = if app.logs.follow_tail {
            "Follow:ON"
        } else {
            "Follow:OFF"
        };
        let json_txt = if app.logs.json_pretty { " JSON" } else { "" };
        let wrap_txt = if app.logs.word_wrap { " Wrap" } else { "" };
        Some(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!("[{follow_txt}{json_txt}{wrap_txt}]"),
                Style::default().bg(theme.canvas).fg(theme.muted),
            ),
            Span::raw(" "),
        ]))
    };

    render_card_frame(
        frame,
        area,
        PaneId::LogsInspector,
        "Live Logs & Inspector".to_string(),
        right_title,
        app,
    );

    let inside = inner(area);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    // Row 0: Internal Tab Bar
    let tab_y = inside.y;
    let visible_log_count = app.logs.visible_lines().len();
    let env_count = app.inspect.env_vars.len();
    let mut tx = inside.x + 1;
    // Reserve the right edge of the tab row for the clickable filter affordance.
    let filter_chip = if inside.height >= 3 && app.inspector_tab == InspectorTab::Logs {
        let icon = theme::chrome_icon(ChromeIcon::Search, icons);
        let label = format!("{icon} Filter ");
        let width = UnicodeWidthStr::width(label.as_str()) as u16;
        (inside.width > width.saturating_add(4)).then_some((width, label))
    } else {
        None
    };
    let tab_right = filter_chip
        .as_ref()
        .map(|(width, _)| inside.right().saturating_sub(width + 1))
        .unwrap_or_else(|| inside.right());

    for tab in InspectorTab::ALL {
        let active = app.inspector_tab == tab;
        let icon = match tab {
            InspectorTab::Logs => theme::chrome_icon(ChromeIcon::LiveLogs, icons),
            InspectorTab::Env => theme::chrome_icon(ChromeIcon::Status, icons),
            InspectorTab::InspectMounts => theme::chrome_icon(ChromeIcon::InspectMounts, icons),
        };
        let label = match tab {
            InspectorTab::Logs => format!("{icon} {} ({visible_log_count})", tab.label()),
            InspectorTab::Env => format!("{icon} {} ({env_count})", tab.label()),
            InspectorTab::InspectMounts => format!("{icon} {}", tab.label()),
        };
        let text = if active {
            format!("[> {label} ]")
        } else {
            format!("  {label}  ")
        };
        let style = if active {
            let s = theme.selection_style();
            if focused {
                s.add_modifier(Modifier::BOLD)
            } else {
                s
            }
        } else {
            Style::default().bg(theme.canvas).fg(theme.muted)
        };
        let start = tx;
        let avail = tab_right.saturating_sub(tx) as usize;
        if avail == 0 {
            break;
        }
        let written = write_clipped(buf, tx, tab_y, avail, &text, style);
        let end = start.saturating_add(written);
        if end > start {
            hits.tabs
                .push((Rect::new(start, tab_y, end - start, 1), tab));
        }
        tx = end.saturating_add(1).min(tab_right);
    }
    if let Some((width, label)) = filter_chip {
        let fx = inside.right().saturating_sub(width);
        let style =
            Style::default()
                .bg(theme.canvas)
                .fg(if focused { theme.accent } else { theme.muted });
        write_clipped(buf, fx, tab_y, usize::from(width), &label, style);
        hits.filter = Some(Rect::new(fx, tab_y, width, 1));
    }

    let mut content_y = inside.y + 1;

    // Optional inline filter input bar when editing filter
    if app.filter_editing && inside.height >= 3 {
        let fy = content_y;
        let search_icon = theme::chrome_icon(ChromeIcon::Search, icons);
        let prefix = format!(" {search_icon} Filter: ");
        let prefix_w = UnicodeWidthStr::width(prefix.as_str()) as u16;
        write_clipped(
            buf,
            inside.x,
            fy,
            inside.width as usize,
            &prefix,
            Style::default()
                .bg(theme.canvas)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        let field_rect = Rect::new(
            inside.x + prefix_w,
            fy,
            inside.width.saturating_sub(prefix_w + 1),
            1,
        );
        render_field_inline(buf, field_rect, &app.filter_field, true, theme, icons);
        content_y += 1;
    }

    let content_h = inside.bottom().saturating_sub(content_y);
    if content_h == 0 {
        return;
    }
    let body_area = Rect::new(inside.x, content_y, inside.width, content_h);
    let (rows_rect, rail_opt) = scroll_rows(body_area);

    match app.inspector_tab {
        InspectorTab::Logs => draw_logs_tab(buf, rows_rect, rail_opt, app, focused, hits),
        InspectorTab::Env => draw_env_tab(buf, rows_rect, rail_opt, app, focused, hits),
        InspectorTab::InspectMounts => {
            draw_inspect_tab(buf, rows_rect, rail_opt, app, focused, hits)
        }
    }
}

fn draw_logs_tab(
    buf: &mut Buffer,
    rows_rect: Rect,
    rail_opt: Option<Rect>,
    app: &App,
    focused: bool,
    hits: &mut RenderHits,
) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let lines = app.logs.visible_lines();
    let total = lines.len();
    let view_h = usize::from(rows_rect.height);

    if total == 0 {
        let msg = if app.logs.filter_query.is_empty() {
            "(no log output yet)"
        } else {
            "(no log lines match current filter)"
        };
        let fitted = fit_str_with_ellipsis(msg, rows_rect.width.saturating_sub(1) as usize, icons);
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            fitted.as_ref(),
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let max_scroll = total.saturating_sub(view_h);
        let start = if app.logs.follow_tail {
            max_scroll
        } else {
            app.logs.scroll_top.min(max_scroll)
        };
        let sep = if icons == IconMode::Ascii { "|" } else { "│" };
        let gutter_digits = total.max(1).ilog10() as usize + 1;
        let gutter_digits = gutter_digits.clamp(3, 6);
        let gutter_w = (gutter_digits + 2) as u16; // digits + "│" + " "

        let mut row_cursor = 0u16;
        let mut idx = start;
        while row_cursor < rows_rect.height && idx < total {
            let line = lines[idx];
            let selected = app.log_selected == Some(line.seq);
            render_single_log_line(
                buf,
                rows_rect,
                &mut row_cursor,
                line,
                gutter_digits,
                gutter_w,
                sep,
                selected,
                app,
            );
            idx += 1;
        }

        if let Some(rail) = rail_opt {
            hits.rails.push(ScrollRail {
                target: ScrollTarget::Logs,
                rail,
                total,
                view: view_h,
                offset: start,
            });
            scrollbar::render_vertical(buf, rail, total, view_h, start, focused, theme, icons);
        }
        return;
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, 0, view_h, 0, focused, theme, icons);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_log_line(
    buf: &mut Buffer,
    rows_rect: Rect,
    row_cursor: &mut u16,
    line: &SanitizedLogLine,
    gutter_digits: usize,
    gutter_w: u16,
    sep: &str,
    selected: bool,
    app: &App,
) {
    let theme = &app.theme;
    let y = rows_rect.y + *row_cursor;
    let right = rows_rect.right();
    let mut x = rows_rect.x;

    // Gutter line number; the selected row replaces the separator with a marker.
    if rows_rect.width > gutter_w + 4 {
        let (gutter_sep, gutter_style) = if selected {
            (if sep == "|" { "*" } else { "▸" }, theme.focus_style())
        } else {
            (sep, Style::default().bg(theme.canvas).fg(theme.muted))
        };
        let num_str = format!("{:>width$}{gutter_sep} ", line.seq, width = gutter_digits);
        x += write_clipped(buf, x, y, gutter_w as usize, &num_str, gutter_style);
    }

    // Optional timestamp
    if app.logs.show_timestamps
        && let Some(ts) = &line.timestamp
        && x + 12 < right
    {
        let clean_ts = sanitize_ui_cow(ts);
        let short_ts = fit_str_with_ellipsis(clean_ts.as_ref(), 12, app.options.icons);
        x += write_clipped(
            buf,
            x,
            y,
            right.saturating_sub(x) as usize,
            short_ts.as_ref(),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.syntax(SyntaxToken::Comment)),
        );
        x = x.saturating_add(1).min(right);
    }

    // Severity badge
    let (badge, badge_color) = match line.severity {
        LogSeverity::Info => (Some("INFO "), theme.accent),
        LogSeverity::Warn => (Some("WARN "), theme.warning),
        LogSeverity::Error => (Some("ERR! "), theme.error),
        LogSeverity::Debug => (Some("DBG  "), theme.muted),
        LogSeverity::Plain => (None, theme.fg),
    };
    if let Some(b) = badge
        && x + 6 < right
    {
        x += write_clipped(
            buf,
            x,
            y,
            right.saturating_sub(x) as usize,
            b,
            Style::default()
                .bg(theme.canvas)
                .fg(badge_color)
                .add_modifier(Modifier::BOLD),
        );
    }

    let body_raw = if app.logs.json_pretty {
        line.json_pretty.as_deref().unwrap_or(&line.raw_sanitized)
    } else {
        &line.raw_sanitized
    };
    let text_style = if line.severity == LogSeverity::Error || line.is_stderr {
        Style::default().bg(theme.canvas).fg(theme.error)
    } else if line.severity == LogSeverity::Debug {
        Style::default()
            .bg(theme.canvas)
            .fg(theme.syntax(SyntaxToken::Comment))
    } else {
        Style::default()
            .bg(theme.canvas)
            .fg(theme.syntax(SyntaxToken::Plain))
    };

    let avail = right.saturating_sub(x) as usize;
    if avail == 0 {
        *row_cursor += 1;
        return;
    }

    // Split multi-line JSON pretty output across rows; every row shares one
    // lexical highlighter so a pretty object stays uniform.
    let mut sublines = body_raw.lines();
    if let Some(first) = sublines.next() {
        let clean = sanitize_ui_cow(first);
        let shifted = slice_from_col(clean.as_ref(), app.logs.horizontal_scroll);
        if app.logs.word_wrap && UnicodeWidthStr::width(shifted) > avail {
            for chunk in wrap_text_chunks(shifted, avail) {
                if *row_cursor >= rows_rect.height {
                    return;
                }
                let cy = rows_rect.y + *row_cursor;
                write_log_text(buf, x, cy, avail, &chunk, text_style, theme);
                *row_cursor += 1;
            }
        } else {
            write_log_text(buf, x, y, avail, shifted, text_style, theme);
            *row_cursor += 1;
        }
    } else {
        *row_cursor += 1;
    }

    for extra in sublines {
        if *row_cursor >= rows_rect.height {
            return;
        }
        let cy = rows_rect.y + *row_cursor;
        let clean = sanitize_ui_cow(extra);
        let shifted = slice_from_col(clean.as_ref(), app.logs.horizontal_scroll);
        write_log_text(buf, x, cy, avail, shifted, text_style, theme);
        *row_cursor += 1;
    }
}

fn draw_env_tab(
    buf: &mut Buffer,
    rows_rect: Rect,
    rail_opt: Option<Rect>,
    app: &App,
    focused: bool,
    hits: &mut RenderHits,
) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let filtered = app.filtered_env_entries();

    let total = filtered.len();
    let view_h = usize::from(rows_rect.height);

    if total == 0 {
        let msg = "(no environment variables)";
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            msg,
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let max_scroll = total.saturating_sub(view_h);
        let top = app.env_scroll.min(max_scroll);
        let mask_placeholder = if icons == IconMode::Ascii {
            "********"
        } else {
            "••••••••"
        };

        for row_idx in 0..rows_rect.height {
            let idx = top + usize::from(row_idx);
            if idx >= total {
                break;
            }
            let entry = filtered[idx];
            let y = rows_rect.y + row_idx;
            let right = rows_rect.right();
            let mut x = rows_rect.x + 1;
            let selected = idx == app.env_selected.min(total.saturating_sub(1));
            let selected_style = {
                let style = theme.selection_style();
                if focused {
                    style.add_modifier(Modifier::BOLD)
                } else {
                    style
                }
            };
            if selected {
                fill_rect(
                    buf,
                    Rect::new(rows_rect.x, y, rows_rect.width, 1),
                    selected_style,
                );
            }
            let key_style = if selected {
                selected_style
            } else {
                Style::default()
                    .bg(theme.canvas)
                    .fg(theme.syntax(SyntaxToken::Function))
                    .add_modifier(Modifier::BOLD)
            };
            let eq_style = if selected {
                selected_style
            } else {
                Style::default().bg(theme.canvas).fg(theme.muted)
            };

            let key_clean = sanitize_ui_cow(&entry.key);
            x += write_clipped(
                buf,
                x,
                y,
                right.saturating_sub(x) as usize,
                key_clean.as_ref(),
                key_style,
            );
            x += write_clipped(buf, x, y, right.saturating_sub(x) as usize, "=", eq_style);

            let (val_text, val_style) = if entry.is_sensitive && app.env_masked {
                (
                    Cow::Borrowed(mask_placeholder),
                    Style::default().bg(theme.canvas).fg(theme.muted),
                )
            } else {
                (
                    sanitize_ui_cow(&entry.value),
                    Style::default()
                        .bg(theme.canvas)
                        .fg(theme.syntax(SyntaxToken::String)),
                )
            };
            let val_style = if selected { selected_style } else { val_style };
            let avail = right.saturating_sub(x) as usize;
            let fitted = fit_str_with_ellipsis(val_text.as_ref(), avail, icons);
            write_clipped(buf, x, y, avail, fitted.as_ref(), val_style);
        }

        if let Some(rail) = rail_opt {
            hits.rails.push(ScrollRail {
                target: ScrollTarget::Env,
                rail,
                total,
                view: view_h,
                offset: top,
            });
            scrollbar::render_vertical(buf, rail, total, view_h, top, focused, theme, icons);
        }
        return;
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, 0, view_h, 0, focused, theme, icons);
    }
}

fn draw_inspect_tab(
    buf: &mut Buffer,
    rows_rect: Rect,
    rail_opt: Option<Rect>,
    app: &App,
    focused: bool,
    hits: &mut RenderHits,
) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let view_h = usize::from(rows_rect.height);

    let lines = app.inspect_lines();

    let total = lines.len();
    if total == 0 {
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            "(no inspect data available)",
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let max_scroll = total.saturating_sub(view_h);
        let top = app.inspect_scroll.min(max_scroll);
        let avail = rows_rect.width.saturating_sub(1) as usize;

        for row_idx in 0..rows_rect.height {
            let idx = top + usize::from(row_idx);
            if idx >= total {
                break;
            }
            let y = rows_rect.y + row_idx;
            let shifted = slice_from_col(&lines[idx], app.logs.horizontal_scroll);
            render_inspect_line(buf, rows_rect.x + 1, y, avail, shifted, theme);
        }

        if let Some(rail) = rail_opt {
            hits.rails.push(ScrollRail {
                target: ScrollTarget::Inspect,
                rail,
                total,
                view: view_h,
                offset: top,
            });
            scrollbar::render_vertical(buf, rail, total, view_h, top, focused, theme, icons);
        }
        return;
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, 0, view_h, 0, focused, theme, icons);
    }
}

fn token_style(kind: LogToken, base: Style, theme: &Theme) -> Style {
    let color = match kind {
        LogToken::Plain => return base,
        LogToken::Key => theme.syntax(SyntaxToken::Function),
        LogToken::String => theme.syntax(SyntaxToken::String),
        LogToken::Number => theme.syntax(SyntaxToken::Number),
        LogToken::Keyword => theme.syntax(SyntaxToken::Keyword),
        LogToken::Punct => theme.syntax(SyntaxToken::Comment),
        LogToken::Path => theme.syntax(SyntaxToken::Type),
        LogToken::Time => theme.syntax(SyntaxToken::Comment),
    };
    base.fg(color)
}

/// Writes sanitized log text with lexical highlighting, clipping to `max_width`.
///
/// Plain runs are written in bulk with `base`, so a line without recognizable
/// tokens costs the same one `write_clipped` call it did before highlighting.
fn write_log_text(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: usize,
    text: &str,
    base: Style,
    theme: &Theme,
) -> u16 {
    if max_width == 0 {
        return 0;
    }
    let mut cursor = 0usize;
    let mut plain_start = 0usize;
    let mut written = 0u16;
    while let Some((range, kind)) = highlight::next_token(text, &mut cursor) {
        if kind == LogToken::Plain {
            continue;
        }
        if range.start > plain_start {
            written += write_clipped(
                buf,
                x + written,
                y,
                max_width.saturating_sub(written as usize),
                &text[plain_start..range.start],
                base,
            );
        }
        written += write_clipped(
            buf,
            x + written,
            y,
            max_width.saturating_sub(written as usize),
            &text[range.start..range.end],
            token_style(kind, base, theme),
        );
        plain_start = range.end;
        if written as usize >= max_width {
            return written;
        }
    }
    if plain_start < text.len() {
        written += write_clipped(
            buf,
            x + written,
            y,
            max_width.saturating_sub(written as usize),
            &text[plain_start..],
            base,
        );
    }
    written
}

fn render_inspect_line(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: usize,
    line: &str,
    theme: &Theme,
) {
    let plain = Style::default()
        .bg(theme.canvas)
        .fg(theme.syntax(SyntaxToken::Plain));
    let Some((key, value)) = line.split_once(" : ") else {
        write_clipped(buf, x, y, max_width, line, plain);
        return;
    };
    let key_style = Style::default()
        .bg(theme.canvas)
        .fg(theme.syntax(SyntaxToken::Function))
        .add_modifier(Modifier::BOLD);
    let label = format!("{key} : ");
    let written = write_clipped(buf, x, y, max_width, &label, key_style);
    let remaining = max_width.saturating_sub(written as usize);
    if remaining > 0 {
        write_clipped(
            buf,
            x + written,
            y,
            remaining,
            value,
            Style::default()
                .bg(theme.canvas)
                .fg(theme.syntax(SyntaxToken::String)),
        );
    }
}

// ---------------------------------------------------------------------------
// Card 4: Images
// ---------------------------------------------------------------------------

fn draw_images_card(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == PaneId::Images;

    render_card_frame(
        frame,
        area,
        PaneId::Images,
        format!("Images ({})", app.images.len()),
        None,
        app,
    );

    let inside = inner(area);
    if inside.is_empty() {
        return;
    }
    let (rows_rect, rail_opt) = scroll_rows(inside);
    let total = app.images.len();
    let view_h = usize::from(rows_rect.height);
    if let Some(rail) = rail_opt {
        hits.rails.push(ScrollRail {
            target: ScrollTarget::Images,
            rail,
            total,
            view: view_h,
            offset: app.image_scroll.min(total.saturating_sub(view_h)),
        });
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, rows_rect, base);

    if total == 0 {
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            "(no local images)",
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let max_scroll = total.saturating_sub(view_h);
        let top = app.image_scroll.min(max_scroll);
        let slot_w = theme::icon_slot(icons);

        for row_idx in 0..rows_rect.height {
            let idx = top + usize::from(row_idx);
            if idx >= total {
                break;
            }
            let img = &app.images[idx];
            let y = rows_rect.y + row_idx;
            let is_selected = idx == app.image_selected;
            let row_style = if is_selected {
                let s = theme.selection_style();
                if focused {
                    s.add_modifier(Modifier::BOLD)
                } else {
                    s
                }
            } else {
                base
            };
            if is_selected {
                fill_rect(
                    buf,
                    Rect::new(rows_rect.x, y, rows_rect.width, 1),
                    row_style,
                );
            }

            let right = rows_rect.right();
            let mut x = rows_rect.x;
            let marker = if is_selected && focused { ">" } else { " " };
            x += write_clipped(
                buf,
                x,
                y,
                right.saturating_sub(x) as usize,
                marker,
                row_style,
            );

            let cat = theme::classify_image(&img.repo_tag);
            let icon = theme::image_icon(&img.repo_tag, icons);
            let icon_style = if is_selected {
                row_style.add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .bg(theme.canvas)
                    .fg(image_category_color(cat, theme))
                    .add_modifier(Modifier::BOLD)
            };
            if x + slot_w <= right {
                write_clipped(buf, x, y, slot_w as usize, icon, icon_style);
                x = x.saturating_add(slot_w + 1).min(right);
            }

            let size_str = format_bytes(img.size_bytes);
            let size_w = UnicodeWidthStr::width(size_str.as_str()) as u16;
            let avail = right.saturating_sub(x);
            let show_size = avail > size_w + 6;
            let name_budget = if show_size {
                avail.saturating_sub(size_w + 1) as usize
            } else {
                avail as usize
            };

            let clean_tag = sanitize_ui_cow(&img.repo_tag);
            let fitted = fit_str_with_ellipsis(clean_tag.as_ref(), name_budget, icons);
            if !is_selected && let Some(colon) = fitted.as_ref().rfind(':') {
                let (repo, tag) = fitted.as_ref().split_at(colon);
                let w1 = write_clipped(buf, x, y, name_budget, repo, row_style);
                let rem = name_budget.saturating_sub(w1 as usize);
                if rem > 0 {
                    write_clipped(
                        buf,
                        x + w1,
                        y,
                        rem,
                        tag,
                        Style::default().bg(theme.canvas).fg(if img.dangling {
                            theme.warning
                        } else {
                            theme.syntax(SyntaxToken::Type)
                        }),
                    );
                }
            } else {
                write_clipped(buf, x, y, name_budget, fitted.as_ref(), row_style);
            }

            if show_size {
                let sx = right.saturating_sub(size_w);
                let size_style = if is_selected {
                    row_style
                } else {
                    Style::default()
                        .bg(theme.canvas)
                        .fg(theme.syntax(SyntaxToken::Number))
                };
                write_clipped(buf, sx, y, size_w as usize, &size_str, size_style);
            }
        }

        if let Some(rail) = rail_opt {
            scrollbar::render_vertical(buf, rail, total, view_h, top, focused, theme, icons);
        }
        return;
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, 0, view_h, 0, focused, theme, icons);
    }
}

// ---------------------------------------------------------------------------
// Card 5: Networks & Mounts
// ---------------------------------------------------------------------------

fn draw_networks_mounts_card(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == PaneId::NetworksMounts;

    let title = if app.resources.tab == crate::resources::ResourceTab::Context {
        match selected_container(app) {
            Some(c) => format!("Networks & Mounts ({})", sanitize_ui_cow(&c.name)),
            None => "Networks & Mounts".to_string(),
        }
    } else {
        "Networks & Mounts".to_string()
    };

    render_card_frame(frame, area, PaneId::NetworksMounts, title, None, app);

    let inside = inner(area);
    if inside.is_empty() {
        return;
    }
    resources::draw_tabs(frame, area, app);
    if app.resources.tab != crate::resources::ResourceTab::Context {
        resources::draw_list(frame, area, app);
        return;
    }
    let (rows_rect, rail_opt) = crate::chrome::resource_rows_rect(area, true);
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, rows_rect, base);

    // Flatten networks + mounts into display rows
    enum NetMountRow {
        Net {
            name: String,
            driver: String,
        },
        Ip {
            ip: String,
        },
        Port {
            mapping: String,
        },
        Mount {
            kind: String,
            path: String,
            rw: bool,
        },
    }
    let mut rows: Vec<NetMountRow> = Vec::new();
    for net in &app.inspect.networks {
        let driver = if net.driver.is_empty() {
            resource_network_driver(app, &net.network_name)
        } else {
            net.driver.clone()
        };
        rows.push(NetMountRow::Net {
            name: sanitize_ui_cow(&net.network_name).into_owned(),
            driver: sanitize_ui_cow(&driver).into_owned(),
        });
        let mut ip = sanitize_ui_cow(&net.ipv4).into_owned();
        if !net.ipv6.is_empty() {
            ip.push_str(" ipv6=");
            ip.push_str(&sanitize_ui_cow(&net.ipv6));
        }
        if !net.dns_names.is_empty() {
            let names = net
                .dns_names
                .iter()
                .map(|name| sanitize_ui_cow(name).into_owned())
                .collect::<Vec<_>>()
                .join(",");
            ip.push_str(" dns=");
            ip.push_str(&names);
        }
        rows.push(NetMountRow::Ip { ip });
    }
    for mapping in &app.inspect.ports {
        rows.push(NetMountRow::Port {
            mapping: sanitize_ui_cow(mapping).into_owned(),
        });
    }
    for m in &app.inspect.mounts {
        let kind = if m.kind.eq_ignore_ascii_case("volume") {
            "VOL".to_string()
        } else {
            "MNT".to_string()
        };
        let path = format!(
            "{} -> {}",
            sanitize_ui_cow(&m.source),
            sanitize_ui_cow(&m.destination)
        );
        rows.push(NetMountRow::Mount {
            kind,
            path,
            rw: m.rw,
        });
    }

    let total = rows.len();
    let view_h = usize::from(rows_rect.height);
    if let Some(rail) = rail_opt {
        hits.rails.push(ScrollRail {
            target: ScrollTarget::ContextList,
            rail,
            total,
            view: view_h,
            offset: app.networks_scroll.min(total.saturating_sub(view_h)),
        });
    }

    if total == 0 {
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            "(no networks or mounts)",
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
    } else {
        let max_scroll = total.saturating_sub(view_h);
        let top = app.networks_scroll.min(max_scroll);

        for row_idx in 0..rows_rect.height {
            let idx = top + usize::from(row_idx);
            if idx >= total {
                break;
            }
            let y = rows_rect.y + row_idx;
            let right = rows_rect.right();
            let mut x = rows_rect.x + 1;

            match &rows[idx] {
                NetMountRow::Net { name, driver } => {
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        4,
                        "NET ",
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::Function))
                            .add_modifier(Modifier::BOLD),
                    );
                    let rest = if driver.is_empty() {
                        name.clone()
                    } else {
                        format!("{name} ({driver})")
                    };
                    let avail = right.saturating_sub(x) as usize;
                    let fitted = fit_str_with_ellipsis(&rest, avail, icons);
                    write_clipped(
                        buf,
                        x,
                        y,
                        avail,
                        fitted.as_ref(),
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::Type)),
                    );
                }
                NetMountRow::Ip { ip } => {
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        4,
                        "IP  ",
                        Style::default().bg(theme.canvas).fg(theme.muted),
                    );
                    let avail = right.saturating_sub(x) as usize;
                    let fitted = fit_str_with_ellipsis(ip, avail, icons);
                    write_clipped(
                        buf,
                        x,
                        y,
                        avail,
                        fitted.as_ref(),
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::Number)),
                    );
                }
                NetMountRow::Port { mapping } => {
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        4,
                        "PRT ",
                        Style::default().bg(theme.canvas).fg(theme.muted),
                    );
                    let avail = right.saturating_sub(x) as usize;
                    let fitted = fit_str_with_ellipsis(mapping, avail, icons);
                    write_clipped(
                        buf,
                        x,
                        y,
                        avail,
                        fitted.as_ref(),
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::Number)),
                    );
                }
                NetMountRow::Mount { kind, path, rw } => {
                    x += write_clipped(
                        buf,
                        x,
                        y,
                        4,
                        &format!("{kind} "),
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::Type))
                            .add_modifier(Modifier::BOLD),
                    );
                    let badge = if *rw { "[rw]" } else { "[ro]" };
                    let badge_w = 4u16;
                    let avail = right.saturating_sub(x);
                    let show_badge = avail > badge_w + 5;
                    let path_budget = if show_badge {
                        avail.saturating_sub(badge_w + 1) as usize
                    } else {
                        avail as usize
                    };
                    let fitted = fit_str_with_ellipsis(path, path_budget, icons);
                    write_clipped(
                        buf,
                        x,
                        y,
                        path_budget,
                        fitted.as_ref(),
                        Style::default()
                            .bg(theme.canvas)
                            .fg(theme.syntax(SyntaxToken::String)),
                    );
                    if show_badge {
                        write_clipped(
                            buf,
                            right.saturating_sub(badge_w),
                            y,
                            badge_w as usize,
                            badge,
                            Style::default()
                                .bg(theme.canvas)
                                .fg(theme.syntax(SyntaxToken::Keyword)),
                        );
                    }
                }
            }
        }

        if let Some(rail) = rail_opt {
            scrollbar::render_vertical(buf, rail, total, view_h, top, focused, theme, icons);
        }
        return;
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, 0, view_h, 0, focused, theme, icons);
    }
}

// ---------------------------------------------------------------------------
// Card 6: Tasks & Pulling
// ---------------------------------------------------------------------------

fn draw_tasks_pulling_card(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    let theme = &app.theme;
    let icons = app.options.icons;
    let focused = app.focused_pane == PaneId::TasksPulling;

    let active_count = app
        .tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Running)
        .count();

    render_card_frame(
        frame,
        area,
        PaneId::TasksPulling,
        format!("Tasks & Pulling ({active_count})"),
        None,
        app,
    );

    let inside = inner(area);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    let muted = Style::default().bg(theme.canvas).fg(theme.muted);
    fill_rect(buf, inside, base);

    // Reserve the bottom rows for the disk breakdown and reclaimable summary.
    let summary_rows = if inside.height >= 3 && app.disk_usage.is_some() {
        2
    } else if inside.height >= 2 {
        1
    } else {
        0
    };
    let (tasks_area, summary_y) = if summary_rows > 0 {
        (
            Rect::new(
                inside.x,
                inside.y,
                inside.width,
                inside.height - summary_rows,
            ),
            Some(inside.bottom() - summary_rows),
        )
    } else {
        (inside, None)
    };

    let (rows_rect, rail_opt) = scroll_rows(tasks_area);
    let view_h = usize::from(rows_rect.height);
    if let Some(rail) = rail_opt {
        let total = app.tasks.len();
        hits.rails.push(ScrollRail {
            target: ScrollTarget::Tasks,
            rail,
            total,
            view: view_h,
            offset: app.task_scroll.min(total.saturating_sub(view_h)),
        });
    }

    if app.tasks.is_empty() {
        let msg = fit_str_with_ellipsis(
            "(idle - press [p] to pull image)",
            rows_rect.width.saturating_sub(1) as usize,
            icons,
        );
        write_clipped(
            buf,
            rows_rect.x + 1,
            rows_rect.y,
            rows_rect.width.saturating_sub(1) as usize,
            msg.as_ref(),
            muted,
        );
    } else {
        let total = app.tasks.len();
        let max_scroll = total.saturating_sub(view_h);
        let top = app.task_scroll.min(max_scroll);
        let mut y_cursor = rows_rect.y;
        let mut idx = top;

        while y_cursor < rows_rect.bottom() && idx < total {
            let task = &app.tasks[idx];
            let is_selected = idx == app.task_selected;
            let row_style = if is_selected {
                let s = theme.selection_style();
                if focused {
                    s.add_modifier(Modifier::BOLD)
                } else {
                    s
                }
            } else {
                base
            };
            if is_selected {
                fill_rect(
                    buf,
                    Rect::new(rows_rect.x, y_cursor, rows_rect.width, 1),
                    row_style,
                );
            }

            let (st_sym, st_color) = match task.status {
                TaskStatus::Running => (
                    if icons == IconMode::Ascii {
                        "[~]"
                    } else {
                        "●"
                    },
                    theme.accent,
                ),
                TaskStatus::Completed => (
                    if icons == IconMode::Ascii {
                        "[+]"
                    } else {
                        "✓"
                    },
                    theme.success,
                ),
                TaskStatus::Failed => (
                    if icons == IconMode::Ascii {
                        "[X]"
                    } else {
                        "×"
                    },
                    theme.error,
                ),
                TaskStatus::Cancelled => (
                    if icons == IconMode::Ascii {
                        "[-]"
                    } else {
                        "○"
                    },
                    theme.warning,
                ),
            };
            let right = rows_rect.right();
            let mut x = rows_rect.x + 1;
            let sym_style = if is_selected {
                row_style.add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .bg(theme.canvas)
                    .fg(st_color)
                    .add_modifier(Modifier::BOLD)
            };
            x += write_clipped(
                buf,
                x,
                y_cursor,
                right.saturating_sub(x) as usize,
                st_sym,
                sym_style,
            );
            x = x.saturating_add(1).min(right);

            let clean_title = sanitize_ui_cow(&task.title);
            let avail = right.saturating_sub(x) as usize;
            let fitted = fit_str_with_ellipsis(clean_title.as_ref(), avail, icons);
            write_clipped(buf, x, y_cursor, avail, fitted.as_ref(), row_style);
            y_cursor += 1;

            // Optional progress bar row for running/pulling task
            if y_cursor < rows_rect.bottom()
                && let Some(pct) = task.progress_percent
            {
                let bar_w = rows_rect.width.saturating_sub(9).min(18);
                if bar_w >= 5 {
                    render_bar(
                        buf,
                        Rect::new(rows_rect.x + 2, y_cursor, bar_w, 1),
                        f64::from(pct),
                        st_color,
                        theme,
                        icons,
                    );
                    let pct_str = format!(" {pct:>3}%");
                    write_clipped(
                        buf,
                        rows_rect.x + 2 + bar_w,
                        y_cursor,
                        5,
                        &pct_str,
                        Style::default().bg(theme.canvas).fg(st_color),
                    );
                    y_cursor += 1;
                }
            }

            // Optional last output / active layer status
            if y_cursor < rows_rect.bottom() && !task.last_output.is_empty() {
                let clean_out = sanitize_ui_cow(&task.last_output);
                let avail_out = rows_rect.width.saturating_sub(2) as usize;
                let fitted_out = fit_str_with_ellipsis(clean_out.as_ref(), avail_out, icons);
                write_clipped(
                    buf,
                    rows_rect.x + 2,
                    y_cursor,
                    avail_out,
                    fitted_out.as_ref(),
                    muted,
                );
                y_cursor += 1;
            }

            idx += 1;
        }

        if let Some(rail) = rail_opt {
            scrollbar::render_vertical(buf, rail, total, view_h, top, focused, theme, icons);
        }
    }

    if let Some(mut row_y) = summary_y {
        if summary_rows == 2
            && let Some(disk) = app.disk_usage
        {
            let breakdown = format!(
                "Disk: IMG {} · CTR {} · VOL {} · CACHE {}",
                format_bytes_compact(disk.images),
                format_bytes_compact(disk.containers),
                format_bytes_compact(disk.volumes),
                format_bytes_compact(disk.build_cache)
            );
            let fitted =
                fit_str_with_ellipsis(&breakdown, inside.width.saturating_sub(2) as usize, icons);
            write_clipped(
                buf,
                inside.x + 1,
                row_y,
                inside.width.saturating_sub(1) as usize,
                fitted.as_ref(),
                muted,
            );
            row_y = row_y.saturating_add(1);
        }
        let disk_txt = format!("Disk reclaimable: {}", format_bytes(app.reclaimable_bytes));
        let fitted =
            fit_str_with_ellipsis(&disk_txt, inside.width.saturating_sub(2) as usize, icons);
        write_clipped(
            buf,
            inside.x + 1,
            row_y,
            inside.width.saturating_sub(1) as usize,
            fitted.as_ref(),
            muted,
        );
    }
}

// ---------------------------------------------------------------------------
// Status Dock & Helper Bar
// ---------------------------------------------------------------------------

fn draw_status_dock(frame: &mut Frame, area: Rect, framed: bool, app: &App) {
    if area.is_empty() {
        return;
    }
    let theme = &app.theme;
    let icons = app.options.icons;

    if framed {
        let icon = theme::chrome_icon(ChromeIcon::Status, icons);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_set(border_set(icons))
            .border_style(Style::default().bg(theme.canvas).fg(theme.border))
            .style(Style::default().bg(theme.canvas).fg(theme.fg))
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    icon,
                    Style::default()
                        .bg(theme.canvas)
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    "Status",
                    Style::default()
                        .bg(theme.canvas)
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ]));
        frame.render_widget(block, area);
    }

    let inside = if framed { inner(area) } else { area };
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    let muted = Style::default().bg(theme.canvas).fg(theme.muted);
    fill_rect(buf, inside, base);

    let (badge, badge_color) = if matches!(app.modal, Modal::PtyBash { .. }) {
        ("PTY FOCUS", theme.accent)
    } else if app.pending_escape_hint {
        ("ESC...", theme.warning)
    } else if app.status_is_error {
        ("ERROR", theme.error)
    } else {
        ("READY", theme.success)
    };

    let y = inside.y;
    let right = inside.right();
    let mut x = inside.x + 1;

    x += write_clipped(
        buf,
        x,
        y,
        right.saturating_sub(x) as usize,
        badge,
        Style::default()
            .bg(theme.canvas)
            .fg(badge_color)
            .add_modifier(Modifier::BOLD),
    );
    x += write_clipped(buf, x, y, right.saturating_sub(x) as usize, "  ", base);

    let sep = if icons == IconMode::Ascii {
        " | "
    } else {
        " │ "
    };

    // Build right-hand telemetry summary
    let mut right_parts: Vec<String> = Vec::new();
    let background_ptys = app
        .pty_sessions
        .values()
        .filter(|session| session.minimized)
        .count();
    let pty_icon = theme::chrome_icon(ChromeIcon::FloatingTerminal, icons);
    if background_ptys > 0 {
        right_parts.push(format!("{pty_icon} PTY: {background_ptys} bg"));
    } else if let Some(cid) = &app.active_pty_container
        && let Some(pty) = app.pty_sessions.get(cid)
    {
        right_parts.push(format!(
            "{pty_icon} PTY: {}",
            sanitize_ui_cow(&pty.container_name)
        ));
    }
    right_parts.push(if app.logs.follow_tail {
        "Follow: ON".to_string()
    } else {
        "Follow: OFF".to_string()
    });
    right_parts.push("UTF-8".to_string());
    let right_str = right_parts.join(sep);
    let right_w = UnicodeWidthStr::width(right_str.as_str()) as u16;

    let msg_text = if !app.status_message.is_empty() {
        sanitize_ui_cow(&app.status_message).into_owned()
    } else if let Some(c) = selected_container(app) {
        format!(
            "{} ({} · {})",
            sanitize_ui_cow(&c.name),
            sanitize_ui_cow(&c.state),
            sanitize_ui_cow(&c.status)
        )
    } else {
        "Ready".to_string()
    };

    let avail = right.saturating_sub(x);
    let show_right = avail > right_w + 10;
    let msg_budget = if show_right {
        avail.saturating_sub(right_w + 2) as usize
    } else {
        avail as usize
    };
    let fitted_msg = fit_str_with_ellipsis(&msg_text, msg_budget, icons);
    write_clipped(buf, x, y, msg_budget, fitted_msg.as_ref(), base);

    if show_right {
        let rx = right.saturating_sub(right_w + 1);
        write_clipped(buf, rx, y, right_w as usize, &right_str, muted);
    }
}

/// Shortcut chip emitted by the helper bar; kept const-friendly so the chip
/// tables stay static while mouse hits are recorded during rendering.
#[derive(Clone, Copy)]
enum QuickKey {
    Char(char),
    Ctrl(char),
    Esc,
    Enter,
    F(u8),
}

impl QuickKey {
    fn event(self) -> KeyEvent {
        match self {
            QuickKey::Char(c) => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            QuickKey::Ctrl(c) => KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL),
            QuickKey::Esc => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            QuickKey::Enter => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            QuickKey::F(n) => KeyEvent::new(KeyCode::F(n), KeyModifiers::NONE),
        }
    }
}

fn draw_helper_bar(frame: &mut Frame, area: Rect, app: &App, hits: &mut RenderHits) {
    if area.is_empty() {
        return;
    }
    let theme = &app.theme;
    let icons = app.options.icons;
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.muted);
    fill_rect(buf, area, base);

    let sep = if icons == IconMode::Ascii {
        " | "
    } else {
        " · "
    };
    let key_style = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().bg(theme.canvas).fg(theme.fg);

    use QuickKey::{Char, Ctrl, Enter, Esc, F};
    let chips: &[(&str, &str, Option<QuickKey>)] = match &app.modal {
        Modal::PtyBash { .. } => &[
            ("[Ctrl+G]", "Hide Popup", Some(Ctrl('g'))),
            ("[F1]", "Help", None),
            ("[Shift+PgUp/PgDn]", "Scrollback", None),
            ("[exit/Ctrl+D]", "Close Shell", None),
        ],
        Modal::ConfirmDestructive(_) => &[
            ("[Tab/Arrows]", "Switch", None),
            ("[Enter]", "Select", None),
            ("[Esc]", "Cancel", Some(Esc)),
        ],
        Modal::Appearance(_) => &[
            ("[Up/Down]", "Row", None),
            ("[Left/Right]", "Cycle", None),
            ("[Enter]", "Apply", None),
            ("[Esc]", "Cancel", Some(Esc)),
        ],
        Modal::PullImage => &[("[Enter]", "Pull", None), ("[Esc]", "Cancel", Some(Esc))],
        Modal::ComposeMenu { .. } => &[
            ("[Up/Down]", "Action", None),
            ("[Enter]", "Run", None),
            ("[Esc]", "Close", Some(Esc)),
        ],
        Modal::PruneMenu { .. } => &[
            ("[Up/Down]", "Scope", None),
            ("[Enter]", "Run", None),
            ("[Esc]", "Close", Some(Esc)),
        ],
        Modal::Help => &[
            ("[Up/Down/PgUp/PgDn]", "Scroll", None),
            ("[Esc/F1]", "Back", Some(Esc)),
        ],
        Modal::ResourceDetail { .. } => &[
            ("[Up/Down/PgUp/PgDn]", "Scroll", None),
            ("[Left/Right]", "Long values", None),
            ("[F5]", "Refresh", Some(F(5))),
            ("[Esc]", "Close", Some(Esc)),
        ],
        Modal::None => match app.focused_pane {
            PaneId::Explorer => &[
                ("[s]", "Start", Some(Char('s'))),
                ("[x]", "Stop", Some(Char('x'))),
                ("[r]", "Restart", Some(Char('r'))),
                ("[u]", "Pause", Some(Char('u'))),
                ("[K]", "Kill", Some(Char('K'))),
                ("[d]", "Remove", Some(Char('d'))),
                ("[b]", "Bash", Some(Char('b'))),
                ("[c]", "Compose", Some(Char('c'))),
                ("[p]", "Pull", Some(Char('p'))),
                ("[z]", "Zoom", Some(Char('z'))),
                ("[F1]", "All", Some(F(1))),
                ("[Ctrl+Q]", "Quit", Some(Ctrl('q'))),
            ],
            PaneId::LogsInspector => &[
                ("[F1]", "All", Some(F(1))),
                ("[Ctrl+Q]", "Quit", Some(Ctrl('q'))),
                ("[ / ]", "Tab", Some(Char(']'))),
                ("[f]", "Follow", Some(Char('f'))),
                ("[j]", "JSON", Some(Char('j'))),
                ("[/]", "Filter", Some(Char('/'))),
                ("[m]", "Mask", Some(Char('m'))),
                ("[z]", "Zoom", Some(Char('z'))),
            ],
            PaneId::Images => &[
                ("[p]", "Pull", Some(Char('p'))),
                ("[d]", "Remove", Some(Char('d'))),
                ("[P]", "Prune", Some(Char('P'))),
                ("[z]", "Zoom", Some(Char('z'))),
                ("[F1]", "All", Some(F(1))),
                ("[Ctrl+Q]", "Quit", Some(Ctrl('q'))),
                ("[F10]", "Pane", Some(F(10))),
            ],
            PaneId::NetworksMounts => &[
                ("[F1]", "All", Some(F(1))),
                ("[Ctrl+Q]", "Quit", Some(Ctrl('q'))),
                ("[ / ]", "Tab", Some(Char(']'))),
                ("[Enter]", "Detail", Some(Enter)),
                ("[F5]", "Refresh", Some(F(5))),
                ("[z]", "Zoom", Some(Char('z'))),
            ],
            PaneId::LiveStats | PaneId::TasksPulling => &[
                ("[F1]", "All", Some(F(1))),
                ("[Ctrl+Q]", "Quit", Some(Ctrl('q'))),
                ("[F10]", "Pane", Some(F(10))),
                ("[z]", "Zoom", Some(Char('z'))),
            ],
        },
    };

    let mut x = area.x + 1;
    let right = area.right();
    for (i, (key, label, action)) in chips.iter().enumerate() {
        let sep_w = if i > 0 {
            UnicodeWidthStr::width(sep)
        } else {
            0
        };
        let chip_w = UnicodeWidthStr::width(*key) + 1 + UnicodeWidthStr::width(*label);
        if (x as usize) + sep_w + chip_w > right as usize {
            break;
        }
        if i > 0 {
            x += write_clipped(buf, x, area.y, sep_w, sep, base);
        }
        let start = x;
        x += write_clipped(buf, x, area.y, UnicodeWidthStr::width(*key), key, key_style);
        x += write_clipped(buf, x, area.y, 1, " ", base);
        x += write_clipped(
            buf,
            x,
            area.y,
            UnicodeWidthStr::width(*label),
            label,
            label_style,
        );
        if let Some(action) = action {
            hits.helper
                .push((Rect::new(start, area.y, chip_w as u16, 1), action.event()));
        }
    }
}

// ---------------------------------------------------------------------------
// Active Modal Dispatcher
// ---------------------------------------------------------------------------

fn draw_active_modal(frame: &mut Frame, area: Rect, app: &App) {
    match &app.modal {
        Modal::None => {}
        Modal::PtyBash { container_id } => draw_pty_modal(frame, area, container_id, app),
        Modal::ConfirmDestructive(dialog) => draw_confirm_modal(frame, area, dialog, app),
        Modal::PullImage => draw_pull_image_modal(frame, area, app),
        Modal::ComposeMenu {
            project, selected, ..
        } => draw_compose_menu_modal(frame, area, project, *selected, app),
        Modal::Appearance(draft) => draw_appearance_modal(frame, area, draft, app),
        Modal::PruneMenu { selected } => draw_prune_menu_modal(frame, area, *selected, app),
        Modal::Help => draw_help_modal(frame, area, app),
        Modal::ResourceDetail {
            target,
            scroll,
            horizontal,
        } => {
            resources::draw_detail(frame, area, target, *scroll, *horizontal, app);
        }
    }
}

// ---------------------------------------------------------------------------
// Modal 1: Floating PTY Bash Terminal (`vt100::Screen` isolated renderer)
// ---------------------------------------------------------------------------

fn map_vt100_color(color: vt100::Color, default: Color, mode: ColorMode) -> Color {
    if mode == ColorMode::None {
        return Color::Reset;
    }
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(idx) => Color::Indexed(idx),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn draw_pty_modal(frame: &mut Frame, area: Rect, container_id: &str, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(modal_rect) = floating_pty_modal_rect(area) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal (min 40x12) or press Ctrl+G to hide PTY",
            theme,
            icons,
        );
        return;
    };

    frame.render_widget(Clear, modal_rect);
    let inside = inner(modal_rect);

    let pty_opt: Option<&PtySessionState> = app.pty_sessions.get(container_id);
    let (cname, shell, cols, rows, scrollback) = match pty_opt {
        Some(p) => (
            sanitize_ui_cow(&p.container_name).into_owned(),
            sanitize_ui_cow(&p.shell).into_owned(),
            p.cols,
            p.rows,
            p.scrollback_offset,
        ),
        None => (
            sanitize_ui_cow(container_id).into_owned(),
            "/bin/sh".to_string(),
            inside.width,
            inside.height,
            0,
        ),
    };

    let pty_icon = theme::chrome_icon(ChromeIcon::FloatingTerminal, icons);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);

    let left_title = Line::from(vec![
        Span::raw(" "),
        Span::styled(theme::focus_marker(icons), accent_bold),
        Span::raw(" "),
        Span::styled(pty_icon, accent_bold),
        Span::raw(" "),
        Span::styled(
            format!("Floating Bash Terminal: {cname} ({shell} · {cols}×{rows})"),
            accent_bold,
        ),
        Span::raw(" "),
    ]);

    let right_hint = if scrollback > 0 {
        format!("[SCROLLBACK +{scrollback}] [Ctrl+G] Hide · [exit] Close")
    } else {
        "[Ctrl+G] Hide · [exit] Close".to_string()
    };
    let right_title = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            right_hint,
            Style::default().bg(theme.canvas).fg(theme.muted),
        ),
        Span::raw(" "),
    ])
    .alignment(Alignment::Right);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(left_title)
        .title_top(right_title);
    frame.render_widget(block, modal_rect);

    if inside.is_empty() {
        return;
    }

    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    let Some(pty) = pty_opt else {
        write_clipped(
            buf,
            inside.x + 1,
            inside.y,
            inside.width.saturating_sub(1) as usize,
            "Connecting to container PTY...",
            Style::default().bg(theme.canvas).fg(theme.muted),
        );
        return;
    };

    let screen = pty.parser.screen();
    let (vrows, vcols) = screen.size();
    let max_r = inside.height.min(vrows);
    let max_c = inside.width.min(vcols);
    let color_mode = app.options.colors;

    for r in 0..max_r {
        let y = inside.y + r;
        let mut c = 0u16;
        while c < max_c {
            let Some(vcell) = screen.cell(r, c) else {
                c += 1;
                continue;
            };
            if vcell.is_wide_continuation() {
                c += 1;
                continue;
            }

            let fg = map_vt100_color(vcell.fgcolor(), theme.fg, color_mode);
            let bg = map_vt100_color(vcell.bgcolor(), theme.canvas, color_mode);
            let mut style = Style::default().fg(fg).bg(bg);
            if vcell.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if vcell.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if vcell.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if vcell.inverse() {
                style = style.add_modifier(Modifier::REVERSED);
            }

            let raw = vcell.contents();
            let clean = sanitize_ui_cow(raw.as_ref());
            let sym = if clean.is_empty() {
                " "
            } else {
                clean.as_ref()
            };
            let sym_w = UnicodeWidthStr::width(sym).max(1) as u16;
            let remaining = max_c.saturating_sub(c);

            if sym_w <= remaining {
                if let Some(cell) = buf.cell_mut((inside.x + c, y)) {
                    cell.set_symbol(sym).set_style(style);
                }
                for w in 1..sym_w {
                    if let Some(cell) = buf.cell_mut((inside.x + c + w, y)) {
                        cell.reset();
                        cell.set_style(style);
                    }
                }
                c += sym_w;
            } else {
                if let Some(cell) = buf.cell_mut((inside.x + c, y)) {
                    cell.set_symbol(" ").set_style(style);
                }
                c += 1;
            }
        }
    }

    // Virtual cursor highlight inside inner rect when at live bottom
    if pty.scrollback_offset == 0
        && let Some((cr, cc)) = pty.cursor_pos()
        && cr < inside.height
        && cc < inside.width
        && let Some(cell) = buf.cell_mut((inside.x + cc, inside.y + cr))
    {
        let cur_style = cell.style().add_modifier(Modifier::REVERSED);
        cell.set_style(cur_style);
    }

    if let Some(reason) = &pty.exited {
        let banner = format!(" [Session exited: {}] ", sanitize_ui_cow(reason));
        let fitted = fit_str_with_ellipsis(&banner, inside.width as usize, icons);
        let y = inside.bottom().saturating_sub(1);
        write_clipped(
            buf,
            inside.x,
            y,
            inside.width as usize,
            fitted.as_ref(),
            Style::default()
                .bg(theme.canvas)
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD),
        );
    }
}

// ---------------------------------------------------------------------------
// Modal 2: ConfirmDestructive (with 36x8 Security Guard & Cancel-first default)
// ---------------------------------------------------------------------------

fn draw_confirm_modal(frame: &mut Frame, area: Rect, dialog: &ConfirmDialog, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(modal_rect) = confirm_modal_rect(area) else {
        // Security guard per docs/SECURITY.md: never render destructive buttons if < 36x8
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal or press Esc to cancel",
            theme,
            icons,
        );
        return;
    };

    frame.render_widget(Clear, modal_rect);
    let border_color = match dialog.kind {
        DestructiveKind::CancelTask | DestructiveKind::Quit => theme.warning,
        _ => theme.error,
    };
    let border_style = Style::default()
        .bg(theme.canvas)
        .fg(border_color)
        .add_modifier(Modifier::BOLD);

    let title_clean = sanitize_ui_cow(&dialog.title);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(border_style)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), border_style),
            Span::raw(" "),
            Span::styled(title_clean.into_owned(), border_style),
            Span::raw(" "),
        ]));
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    let target_label = match &dialog.target {
        TargetId::Application => format!(
            "Active: {} PTY, {} Compose",
            app.active_pty_count(),
            app.running_compose_count(),
        ),
        TargetId::Container { id, name } => {
            let short = &id[..id.len().min(12)];
            format!(
                "Target: {} ({})",
                sanitize_ui_cow(name),
                sanitize_ui_cow(short)
            )
        }
        TargetId::Image { id, repo_tag } => {
            let short = &id[..id.len().min(12)];
            format!(
                "Image: {} ({})",
                sanitize_ui_cow(repo_tag),
                sanitize_ui_cow(short)
            )
        }
        TargetId::ComposeProject { project, .. } => {
            format!("Compose project: {}", sanitize_ui_cow(project))
        }
        TargetId::PruneScope(scope) => {
            let mut parts: Vec<&str> = Vec::new();
            if scope.images {
                parts.push("images");
            }
            if scope.containers {
                parts.push("stopped containers");
            }
            if scope.networks {
                parts.push("networks");
            }
            format!("Scope: {}", parts.join(", "))
        }
        TargetId::TaskCancel { task_id, title } => {
            format!("Task #{task_id}: {}", sanitize_ui_cow(title))
        }
    };

    let content_w = inside.width.saturating_sub(2) as usize;
    let mut y = inside.y;
    let fitted_target = fit_str_with_ellipsis(&target_label, content_w, icons);
    write_clipped(
        buf,
        inside.x + 1,
        y,
        content_w,
        fitted_target.as_ref(),
        Style::default()
            .bg(theme.canvas)
            .fg(border_color)
            .add_modifier(Modifier::BOLD),
    );
    y += 1;

    let clean_msg = sanitize_ui_cow(&dialog.message);
    let has_vol_toggle = matches!(
        dialog.kind,
        DestructiveKind::RemoveContainer { .. } | DestructiveKind::ComposeDown { .. }
    );
    let btn_row = inside.bottom().saturating_sub(1);
    let vol_row = if has_vol_toggle && btn_row > y + 1 {
        Some(btn_row - 1)
    } else {
        None
    };
    let msg_limit_y = vol_row.unwrap_or(btn_row);
    for chunk in wrap_text_chunks(clean_msg.as_ref(), content_w) {
        if y >= msg_limit_y {
            break;
        }
        write_clipped(buf, inside.x + 1, y, content_w, &chunk, base);
        y += 1;
    }

    if let Some(vy) = vol_row {
        let remove_vols = matches!(
            dialog.kind,
            DestructiveKind::RemoveContainer {
                remove_volumes: true
            } | DestructiveKind::ComposeDown {
                remove_volumes: true
            }
        );
        let toggle_txt = if remove_vols {
            "[v] Remove volumes (-v): [x] ON (CAUTION)"
        } else {
            "[v] Remove volumes (-v): [ ] OFF"
        };
        let toggle_style = if remove_vols {
            Style::default()
                .bg(theme.canvas)
                .fg(theme.error)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(theme.canvas).fg(theme.muted)
        };
        let fitted = fit_str_with_ellipsis(toggle_txt, content_w, icons);
        write_clipped(
            buf,
            inside.x + 1,
            vy,
            content_w,
            fitted.as_ref(),
            toggle_style,
        );
    }

    // Buttons: [ Cancel ] (default when !focus_confirm) and [ Confirm ]
    let cancel_label = ConfirmDialog::CANCEL_LABEL;
    let confirm_label = dialog.confirm_label();

    let cancel_style = if !dialog.focus_confirm {
        theme.focus_style()
    } else {
        Style::default().bg(theme.canvas).fg(theme.muted)
    };
    let confirm_style = if dialog.focus_confirm {
        Style::default()
            .bg(theme.canvas)
            .fg(border_color)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default().bg(theme.canvas).fg(border_color)
    };

    let Some((cancel_rect, confirm_rect)) =
        confirm_button_rects(area, cancel_label.len() as u16, confirm_label.len() as u16)
    else {
        return;
    };
    write_clipped(
        buf,
        cancel_rect.x,
        cancel_rect.y,
        cancel_label.len(),
        cancel_label,
        cancel_style,
    );
    write_clipped(
        buf,
        confirm_rect.x,
        confirm_rect.y,
        confirm_label.len(),
        confirm_label,
        confirm_style,
    );
}

// ---------------------------------------------------------------------------
// Modal 3: Pull Image Input
// ---------------------------------------------------------------------------

fn draw_pull_image_modal(frame: &mut Frame, area: Rect, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(geometry) = pull_image_geometry(area) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal (min 40x7) or Esc",
            theme,
            icons,
        );
        return;
    };
    let modal_rect = geometry.modal;

    frame.render_widget(Clear, modal_rect);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let img_icon = theme::chrome_icon(ChromeIcon::Images, icons);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), accent_bold),
            Span::raw(" "),
            Span::styled(img_icon, accent_bold),
            Span::raw(" "),
            Span::styled("Pull Docker Image", accent_bold),
            Span::raw(" "),
        ]));
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    fill_rect(buf, inside, Style::default().bg(theme.canvas).fg(theme.fg));

    let prompt = "Image reference:";
    write_clipped(
        buf,
        inside.x + 1,
        inside.y,
        inside.width.saturating_sub(2) as usize,
        prompt,
        Style::default().bg(theme.canvas).fg(theme.muted),
    );

    render_field_inline(buf, geometry.field, &app.pull_field, true, theme, icons);
    write_clipped(
        buf,
        geometry.pull.x,
        geometry.pull.y,
        usize::from(geometry.pull.width),
        PullImageGeometry::PULL_LABEL,
        accent_bold,
    );
    write_clipped(
        buf,
        geometry.cancel.x,
        geometry.cancel.y,
        usize::from(geometry.cancel.width),
        PullImageGeometry::CANCEL_LABEL,
        Style::default().bg(theme.canvas).fg(theme.muted),
    );
}

// ---------------------------------------------------------------------------
// Modal 4: Compose Quick Actions Menu
// ---------------------------------------------------------------------------

fn draw_compose_menu_modal(
    frame: &mut Frame,
    area: Rect,
    project: &str,
    selected: usize,
    app: &App,
) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(geometry) = compose_menu_geometry(area, ComposeAction::MENU.len()) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal (min 40x10) or Esc",
            theme,
            icons,
        );
        return;
    };
    let modal_rect = geometry.modal;

    frame.render_widget(Clear, modal_rect);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let c_icon = theme::compose_icon(true, icons);
    let clean_proj = sanitize_ui_cow(project);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), accent_bold),
            Span::raw(" "),
            Span::styled(c_icon, accent_bold),
            Span::raw(" "),
            Span::styled(format!("Compose: {clean_proj}"), accent_bold),
            Span::raw(" "),
        ]));
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    for (idx, (action, desc)) in ComposeAction::MENU.iter().enumerate() {
        let y = geometry.rows.y + idx as u16;
        let cmd = action.label();
        let is_sel = idx == selected;
        let row_style = if is_sel { theme.focus_style() } else { base };
        if is_sel {
            fill_rect(
                buf,
                Rect::new(geometry.rows.x, y, geometry.rows.width, 1),
                row_style,
            );
        }

        let marker = if is_sel { "> " } else { "  " };
        let line = format!("{marker}{cmd:<8}  {desc}");
        let fitted = fit_str_with_ellipsis(&line, inside.width.saturating_sub(1) as usize, icons);
        let style = if !is_sel && matches!(action, ComposeAction::Down { .. }) {
            Style::default().bg(theme.canvas).fg(theme.error)
        } else {
            row_style
        };
        write_clipped(
            buf,
            inside.x + 1,
            y,
            inside.width.saturating_sub(1) as usize,
            fitted.as_ref(),
            style,
        );
    }

    write_clipped(
        buf,
        geometry.run.x,
        geometry.run.y,
        usize::from(geometry.run.width),
        ComposeMenuGeometry::RUN_LABEL,
        accent_bold,
    );
    write_clipped(
        buf,
        geometry.close.x,
        geometry.close.y,
        usize::from(geometry.close.width),
        ComposeMenuGeometry::CLOSE_LABEL,
        Style::default().bg(theme.canvas).fg(theme.muted),
    );
}

// ---------------------------------------------------------------------------
// Modal: Targeted Prune (`P`)
// ---------------------------------------------------------------------------

fn draw_prune_menu_modal(frame: &mut Frame, area: Rect, selected: usize, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(geometry) = compose_menu_geometry(area, PruneAction::MENU.len()) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal (min 40x10) or Esc",
            theme,
            icons,
        );
        return;
    };
    let modal_rect = geometry.modal;

    frame.render_widget(Clear, modal_rect);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), accent_bold),
            Span::raw(" "),
            Span::styled("Prune (P)", accent_bold),
            Span::raw(" "),
        ]));
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    for (idx, (_, label, desc)) in PruneAction::MENU.iter().enumerate() {
        let y = geometry.rows.y + idx as u16;
        let is_sel = idx == selected;
        let row_style = if is_sel { theme.focus_style() } else { base };
        if is_sel {
            fill_rect(
                buf,
                Rect::new(geometry.rows.x, y, geometry.rows.width, 1),
                row_style,
            );
        }
        let marker = if is_sel { "> " } else { "  " };
        let line = format!("{marker}{label:<12}  {desc}");
        let fitted = fit_str_with_ellipsis(&line, inside.width.saturating_sub(1) as usize, icons);
        write_clipped(
            buf,
            inside.x + 1,
            y,
            inside.width.saturating_sub(1) as usize,
            fitted.as_ref(),
            row_style,
        );
    }

    write_clipped(
        buf,
        geometry.run.x,
        geometry.run.y,
        usize::from(geometry.run.width),
        ComposeMenuGeometry::RUN_LABEL,
        accent_bold,
    );
    write_clipped(
        buf,
        geometry.close.x,
        geometry.close.y,
        usize::from(geometry.close.width),
        ComposeMenuGeometry::CLOSE_LABEL,
        Style::default().bg(theme.canvas).fg(theme.muted),
    );
}

// ---------------------------------------------------------------------------
// Modal 5: Appearance (`Alt+P`)
// ---------------------------------------------------------------------------
fn draw_appearance_modal(frame: &mut Frame, area: Rect, draft: &AppearanceDraft, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(modal_rect) = appearance_modal_rect(area) else {
        draw_small_modal_notice(
            frame,
            area,
            "Resize terminal (min 40x10) or Esc",
            theme,
            icons,
        );
        return;
    };

    frame.render_widget(Clear, modal_rect);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), accent_bold),
            Span::raw(" "),
            Span::styled("Appearance (Alt+P)", accent_bold),
            Span::raw(" "),
        ]));
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, inside, base);

    let theme_label = match draft.options.theme {
        ThemeKind::Dark => "Notefart Dark",
        ThemeKind::Light => "Notefart Light",
        ThemeKind::Terminal => "Terminal",
    };
    let color_label = match draft.options.colors {
        ColorMode::Auto => "Auto",
        ColorMode::Truecolor => "Truecolor",
        ColorMode::Ansi256 => "256",
        ColorMode::Ansi16 => "16",
        ColorMode::None => "None",
    };
    let icon_label = match draft.options.icons {
        IconMode::Nerd => "Nerd (default)",
        IconMode::Unicode => "Unicode",
        IconMode::Ascii => "ASCII",
    };

    let rows = [
        ("[T]heme  ", theme_label),
        ("[C]olors ", color_label),
        ("[I]cons  ", icon_label),
    ];
    let controls = appearance_control_rects(modal_rect);

    for (i, (label, val)) in rows.iter().enumerate() {
        let row = controls.option_rows[i];
        let is_sel = draft.selected_row == i;
        let row_style = if is_sel { theme.focus_style() } else { base };
        if is_sel {
            fill_rect(buf, row, row_style);
        }
        let marker = if is_sel { "> " } else { "  " };
        let line = format!("{marker}{label}  < {val} >");
        let fitted = fit_str_with_ellipsis(&line, inside.width.saturating_sub(2) as usize, icons);
        write_clipped(
            buf,
            row.x,
            row.y,
            usize::from(row.width),
            fitted.as_ref(),
            row_style,
        );
    }

    if let Some(err) = &draft.error
        && inside.height >= 4
    {
        let clean = sanitize_ui_cow(err);
        let fitted = fit_str_with_ellipsis(
            clean.as_ref(),
            inside.width.saturating_sub(2) as usize,
            icons,
        );
        write_clipped(
            buf,
            inside.x + 1,
            inside.bottom().saturating_sub(2),
            inside.width.saturating_sub(2) as usize,
            fitted.as_ref(),
            Style::default().bg(theme.canvas).fg(theme.error),
        );
    }

    let apply_label = AppearanceControls::APPLY_LABEL;
    let cancel_label = AppearanceControls::CANCEL_LABEL;
    let buttons_focused = draft.selected_row >= 3;
    let apply_style = if buttons_focused && draft.focus_apply {
        theme.focus_style()
    } else {
        Style::default().bg(theme.canvas).fg(theme.accent)
    };
    let cancel_style = if buttons_focused && !draft.focus_apply {
        theme.focus_style()
    } else {
        Style::default().bg(theme.canvas).fg(theme.muted)
    };

    write_clipped(
        buf,
        controls.apply.x,
        controls.apply.y,
        usize::from(controls.apply.width),
        apply_label,
        apply_style,
    );
    write_clipped(
        buf,
        controls.cancel.x,
        controls.cancel.y,
        usize::from(controls.cancel.width),
        cancel_label,
        cancel_style,
    );
}

// ---------------------------------------------------------------------------
// Modal 6: Help Overlay (`F1`)
// ---------------------------------------------------------------------------

fn draw_help_modal(frame: &mut Frame, area: Rect, app: &App) {
    let theme = &app.theme;
    let icons = app.options.icons;

    let Some(modal_rect) = help_modal_rect(area) else {
        draw_small_modal_notice(frame, area, "Resize terminal or press Esc/F1", theme, icons);
        return;
    };

    frame.render_widget(Clear, modal_rect);
    let accent_bold = Style::default()
        .bg(theme.canvas)
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let help_icon = theme::chrome_icon(ChromeIcon::Help, icons);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(border_set(icons))
        .border_style(accent_bold)
        .style(Style::default().bg(theme.canvas).fg(theme.fg))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(theme::focus_marker(icons), accent_bold),
            Span::raw(" "),
            Span::styled(help_icon, accent_bold),
            Span::raw(" "),
            Span::styled("Dockenk Shortcuts & Help", accent_bold),
            Span::raw(" "),
        ]))
        .title_top(
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    "[Esc / F1] Close",
                    Style::default().bg(theme.canvas).fg(theme.muted),
                ),
                Span::raw(" "),
            ])
            .alignment(Alignment::Right),
        );
    frame.render_widget(block, modal_rect);

    let inside = inner(modal_rect);
    if inside.is_empty() {
        return;
    }
    let (rows_rect, rail_opt) = scroll_rows(inside);
    let buf = frame.buffer_mut();
    let base = Style::default().bg(theme.canvas).fg(theme.fg);
    fill_rect(buf, rows_rect, base);

    enum HelpRow {
        Header(&'static str),
        Item {
            key: &'static str,
            desc: &'static str,
        },
        Blank,
    }
    let mut rows: Vec<HelpRow> = Vec::new();
    for (i, sec) in help_sections().iter().enumerate() {
        if i > 0 {
            rows.push(HelpRow::Blank);
        }
        rows.push(HelpRow::Header(sec.title));
        for item in sec.items {
            rows.push(HelpRow::Item {
                key: item.key,
                desc: item.description,
            });
        }
    }

    let total = rows.len();
    let view_h = usize::from(rows_rect.height);
    let max_scroll = total.saturating_sub(view_h);
    let top = app.help_scroll.min(max_scroll);
    let key_col_w = 24usize.min(rows_rect.width.saturating_sub(10) as usize);

    for row_idx in 0..rows_rect.height {
        let idx = top + usize::from(row_idx);
        if idx >= total {
            break;
        }
        let y = rows_rect.y + row_idx;
        let x = rows_rect.x + 1;
        let avail = rows_rect.width.saturating_sub(2) as usize;

        match rows[idx] {
            HelpRow::Blank => {}
            HelpRow::Header(title) => {
                let fitted = fit_str_with_ellipsis(title, avail, icons);
                write_clipped(buf, x, y, avail, fitted.as_ref(), accent_bold);
            }
            HelpRow::Item { key, desc } => {
                let fitted_key = fit_str_with_ellipsis(key, key_col_w, icons);
                write_clipped(
                    buf,
                    x,
                    y,
                    key_col_w,
                    fitted_key.as_ref(),
                    Style::default()
                        .bg(theme.canvas)
                        .fg(theme.syntax(SyntaxToken::Function))
                        .add_modifier(Modifier::BOLD),
                );
                let desc_x = x + key_col_w as u16 + 1;
                let desc_avail = rows_rect.right().saturating_sub(desc_x) as usize;
                if desc_avail > 0 {
                    let fitted_desc = fit_str_with_ellipsis(desc, desc_avail, icons);
                    write_clipped(buf, desc_x, y, desc_avail, fitted_desc.as_ref(), base);
                }
            }
        }
    }

    if let Some(rail) = rail_opt {
        scrollbar::render_vertical(buf, rail, total, view_h, top, true, theme, icons);
    }
}

// ---------------------------------------------------------------------------
// Shared Helpers (Inline Field, Small Modal Notice, Text Wrapping)
// ---------------------------------------------------------------------------

fn render_field_inline(
    buf: &mut Buffer,
    rect: Rect,
    field: &Field,
    focused: bool,
    theme: &Theme,
    icons: IconMode,
) {
    if rect.is_empty() {
        return;
    }
    let field_style = Style::default().bg(theme.canvas).fg(theme.fg);
    let gutter_style = Style::default()
        .bg(theme.canvas)
        .fg(theme.warning)
        .add_modifier(Modifier::BOLD);
    fill_rect(buf, rect, field_style);

    let win = field.visible_window_with_icons(rect.width, icons);
    let mut x = rect.x;
    if win.gutter_width > 0 {
        write_clipped(buf, x, rect.y, 1, win.left_indicator, gutter_style);
        x += 1;
    }
    let content_w = rect.width.saturating_sub(win.gutter_width * 2);
    let clean_vis = sanitize_ui_cow(&win.visible_text);
    write_clipped(
        buf,
        x,
        rect.y,
        content_w as usize,
        clean_vis.as_ref(),
        field_style,
    );

    if let Some(sel) = win.selection_cols {
        let sel_style = theme.selection_style();
        for c in sel.start..sel.end.min(content_w) {
            if let Some(cell) = buf.cell_mut((x + c, rect.y)) {
                cell.set_style(sel_style);
            }
        }
    }

    if focused
        && win.cursor_col < content_w
        && let Some(cell) = buf.cell_mut((x + win.cursor_col, rect.y))
    {
        let st = cell.style().add_modifier(Modifier::REVERSED);
        cell.set_style(st);
    }

    if win.gutter_width > 0 {
        let rx = rect.right().saturating_sub(1);
        write_clipped(buf, rx, rect.y, 1, win.right_indicator, gutter_style);
    }
}

fn draw_small_modal_notice(
    frame: &mut Frame,
    area: Rect,
    message: &str,
    theme: &Theme,
    icons: IconMode,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(Clear, area);
    let buf = frame.buffer_mut();
    fill_rect(buf, area, Style::default().bg(theme.canvas).fg(theme.fg));
    let fitted = fit_str_with_ellipsis(message, area.width as usize, icons);
    let w = UnicodeWidthStr::width(fitted.as_ref()) as u16;
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height / 2;
    write_clipped(
        buf,
        x,
        y,
        area.right().saturating_sub(x) as usize,
        fitted.as_ref(),
        Style::default()
            .bg(theme.canvas)
            .fg(theme.warning)
            .add_modifier(Modifier::BOLD),
    );
}

fn slice_from_col(s: &str, skip_cols: usize) -> &str {
    if skip_cols == 0 {
        return s;
    }
    let mut col = 0usize;
    for (byte_idx, g) in s.grapheme_indices(true) {
        if col >= skip_cols {
            return &s[byte_idx..];
        }
        col += UnicodeWidthStr::width(g);
    }
    ""
}

fn wrap_text_chunks(s: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut cur_w = 0usize;

    for g in s.graphemes(true) {
        let gw = UnicodeWidthStr::width(g);
        if gw > max_width {
            continue;
        }
        if cur_w + gw > max_width && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            cur_w = 0;
        }
        current.push_str(g);
        cur_w += gw;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorMode, ThemeKind};

    fn fg_at(buf: &Buffer, x: u16, y: u16) -> Color {
        buf.cell((x, y)).expect("buffer cell").fg
    }

    #[test]
    fn log_highlight_uses_semantic_token_colors() {
        let theme = Theme::new(ThemeKind::Dark, ColorMode::Truecolor);
        let base = Style::default()
            .bg(theme.canvas)
            .fg(theme.syntax(SyntaxToken::Plain));
        let text = "user=alice count=42 https://x.test/a ERROR";
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 1));

        write_log_text(&mut buf, 0, 0, 80, text, base, &theme);

        assert_eq!(fg_at(&buf, 0, 0), theme.syntax(SyntaxToken::Function));
        assert_eq!(fg_at(&buf, 5, 0), theme.syntax(SyntaxToken::Plain));
        assert_eq!(fg_at(&buf, 17, 0), theme.syntax(SyntaxToken::Number));
        assert_eq!(fg_at(&buf, 20, 0), theme.syntax(SyntaxToken::Type));
        assert_eq!(fg_at(&buf, 37, 0), theme.syntax(SyntaxToken::Keyword));
    }

    #[test]
    fn log_highlight_never_writes_past_the_clip() {
        let theme = Theme::new(ThemeKind::Dark, ColorMode::Truecolor);
        let base = Style::default()
            .bg(theme.canvas)
            .fg(theme.syntax(SyntaxToken::Plain));
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 1));

        write_log_text(&mut buf, 0, 0, 6, "user=alice count=42", base, &theme);

        assert_eq!(buf.cell((5, 0)).unwrap().symbol(), "a");
        assert_eq!(buf.cell((6, 0)).unwrap().symbol(), " ");
    }
}
