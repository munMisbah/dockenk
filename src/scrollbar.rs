//! Internal 1-column scrollbar metrics, hit-testing, drag mapping, and rendering.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};

use crate::theme::{IconMode, Theme};

/// Precomputed vertical/linear scrollbar geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarMetrics {
    pub track_len: u16,
    pub thumb_start: u16,
    pub thumb_len: u16,
    pub max_offset: usize,
}

/// Result of hit-testing a track-relative coordinate against a scrollbar thumb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarHit {
    BeforeThumb,
    OnThumb { grab_offset: u16 },
    AfterThumb,
}

/// Computes scrollbar thumb geometry for a track of length `track_len`.
///
/// Returns `None` when the track is shorter than 2 cells, the viewport is empty,
/// or all items fit within the viewport (`total_items <= viewport_items`).
pub fn compute_metrics(
    track_len: u16,
    total_items: usize,
    viewport_items: usize,
    offset: usize,
) -> Option<ScrollbarMetrics> {
    if track_len < 2 || viewport_items == 0 || total_items <= viewport_items {
        return None;
    }

    let max_offset = total_items - viewport_items;
    let thumb_len = ((u128::from(track_len) * viewport_items as u128 / total_items as u128) as u16)
        .max(1)
        .min(track_len.saturating_sub(1));
    let travel = track_len - thumb_len;
    let clamped_offset = offset.min(max_offset);
    let thumb_start = ((clamped_offset as u128 * u128::from(travel) + max_offset as u128 / 2)
        / max_offset as u128) as u16;

    Some(ScrollbarMetrics {
        track_len,
        thumb_start,
        thumb_len,
        max_offset,
    })
}

/// Classifies a 0-based track coordinate `pos_in_track` relative to the thumb.
pub fn hit_test(metrics: ScrollbarMetrics, pos_in_track: u16) -> ScrollbarHit {
    if pos_in_track < metrics.thumb_start {
        ScrollbarHit::BeforeThumb
    } else if pos_in_track < metrics.thumb_start.saturating_add(metrics.thumb_len) {
        ScrollbarHit::OnThumb {
            grab_offset: pos_in_track - metrics.thumb_start,
        }
    } else {
        ScrollbarHit::AfterThumb
    }
}

/// Maps a pointer drag coordinate (`pointer_in_track`, relative to track start and
/// allowed to be negative or beyond `track_len`) back to a clamped scroll offset.
pub fn offset_from_drag(
    metrics: ScrollbarMetrics,
    pointer_in_track: i32,
    grab_offset: u16,
) -> usize {
    let travel = metrics.track_len.saturating_sub(metrics.thumb_len);
    if travel == 0 || metrics.max_offset == 0 {
        return 0;
    }

    let desired_start = pointer_in_track - i32::from(grab_offset);
    if desired_start <= 0 {
        return 0;
    }
    if desired_start >= i32::from(travel) {
        return metrics.max_offset;
    }

    let travel_u128 = u128::from(travel);
    ((desired_start as u128 * metrics.max_offset as u128 + travel_u128 / 2) / travel_u128) as usize
}

/// Renders the 1-column vertical scrollbar rail and thumb inside `rail`.
///
/// Uses `█`/`░` for `Nerd`/`Unicode` and `#`/`:` for `Ascii` on `theme.canvas` (`Color::Reset`).
/// When content fits without overflow, the reserved rail track is still drawn cleanly.
#[allow(clippy::too_many_arguments)]
pub fn render_vertical(
    buf: &mut Buffer,
    rail: Rect,
    total_items: usize,
    viewport_items: usize,
    offset: usize,
    focused: bool,
    theme: &Theme,
    icons: IconMode,
) {
    if rail.is_empty() {
        return;
    }

    let (rail_ch, thumb_ch) = match icons {
        IconMode::Ascii => (":", "#"),
        IconMode::Nerd | IconMode::Unicode => ("░", "█"),
    };

    let rail_style = Style::default().fg(theme.border).bg(theme.canvas);
    let thumb_style = Style::default()
        .fg(if focused { theme.accent } else { theme.muted })
        .bg(theme.canvas)
        .add_modifier(Modifier::BOLD);

    let metrics = compute_metrics(rail.height, total_items, viewport_items, offset);

    for row_idx in 0..rail.height {
        let y = rail.y + row_idx;
        let is_thumb = metrics.is_some_and(|m| {
            row_idx >= m.thumb_start && row_idx < m.thumb_start.saturating_add(m.thumb_len)
        });
        let (symbol, style) = if is_thumb {
            (thumb_ch, thumb_style)
        } else {
            (rail_ch, rail_style)
        };

        for x in rail.left()..rail.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(symbol).set_style(style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorMode, ThemeKind};

    #[test]
    fn compute_metrics_returns_none_when_not_scrollable() {
        assert_eq!(compute_metrics(1, 100, 10, 0), None);
        assert_eq!(compute_metrics(10, 10, 10, 0), None);
        assert_eq!(compute_metrics(10, 5, 10, 0), None);
        assert_eq!(compute_metrics(10, 50, 0, 0), None);
    }

    #[test]
    fn thumb_geometry_and_clamping() {
        let start = compute_metrics(10, 100, 20, 0).expect("scrollable");
        assert_eq!(start.track_len, 10);
        assert_eq!(start.thumb_len, 2);
        assert_eq!(start.thumb_start, 0);
        assert_eq!(start.max_offset, 80);

        let end = compute_metrics(10, 100, 20, 999).expect("scrollable");
        assert_eq!(end.thumb_start + end.thumb_len, 10);

        // Huge content does not overflow.
        let huge = compute_metrics(20, usize::MAX, 20, usize::MAX).expect("huge");
        assert_eq!(huge.thumb_len, 1);
        assert_eq!(huge.max_offset, usize::MAX - 20);
        assert_eq!(huge.thumb_start, 19);
    }

    #[test]
    fn hit_test_and_drag_clamping() {
        let metrics = compute_metrics(10, 100, 20, 40).expect("scrollable");
        // thumb_len = 2, travel = 8, offset 40/80 => thumb_start = 4
        assert_eq!(metrics.thumb_start, 4);
        assert_eq!(metrics.thumb_len, 2);

        assert_eq!(hit_test(metrics, 0), ScrollbarHit::BeforeThumb);
        assert_eq!(hit_test(metrics, 3), ScrollbarHit::BeforeThumb);
        assert_eq!(
            hit_test(metrics, 4),
            ScrollbarHit::OnThumb { grab_offset: 0 }
        );
        assert_eq!(
            hit_test(metrics, 5),
            ScrollbarHit::OnThumb { grab_offset: 1 }
        );
        assert_eq!(hit_test(metrics, 6), ScrollbarHit::AfterThumb);
        assert_eq!(hit_test(metrics, 9), ScrollbarHit::AfterThumb);

        // Dragging out of bounds clamps cleanly to [0, max_offset].
        assert_eq!(offset_from_drag(metrics, -5, 1), 0);
        assert_eq!(offset_from_drag(metrics, 0, 1), 0);
        assert_eq!(offset_from_drag(metrics, 5, 1), 40);
        assert_eq!(offset_from_drag(metrics, 9, 1), metrics.max_offset);
        assert_eq!(offset_from_drag(metrics, 50, 1), metrics.max_offset);
    }

    #[test]
    fn render_vertical_uses_mode_glyphs() {
        let theme = Theme::new(ThemeKind::Dark, ColorMode::Truecolor);
        let rail = Rect::new(0, 0, 1, 5);

        let mut buf_nerd = Buffer::empty(rail);
        render_vertical(&mut buf_nerd, rail, 20, 4, 0, true, &theme, IconMode::Nerd);
        assert_eq!(buf_nerd[(0, 0)].symbol(), "█");
        assert_eq!(buf_nerd[(0, 4)].symbol(), "░");

        let mut buf_ascii = Buffer::empty(rail);
        render_vertical(
            &mut buf_ascii,
            rail,
            20,
            4,
            0,
            false,
            &theme,
            IconMode::Ascii,
        );
        assert_eq!(buf_ascii[(0, 0)].symbol(), "#");
        assert_eq!(buf_ascii[(0, 4)].symbol(), ":");
    }
}
