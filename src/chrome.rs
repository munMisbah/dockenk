use ratatui::layout::Rect;

use crate::theme::ChromeIcon;

pub const MIN_LEFT_COL_WIDTH: u16 = 22;
pub const MAX_LEFT_COL_WIDTH: u16 = 50;
pub const MIN_BOTTOM_ROW_HEIGHT: u16 = 5;
pub const MAX_BOTTOM_ROW_HEIGHT: u16 = 14;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum PaneId {
    Explorer,
    LiveStats,
    LogsInspector,
    Images,
    NetworksMounts,
    TasksPulling,
}

impl PaneId {
    pub const ALL: [PaneId; 6] = [
        PaneId::Explorer,
        PaneId::LiveStats,
        PaneId::LogsInspector,
        PaneId::Images,
        PaneId::NetworksMounts,
        PaneId::TasksPulling,
    ];

    pub const fn number(self) -> u8 {
        match self {
            PaneId::Explorer => 1,
            PaneId::LiveStats => 2,
            PaneId::LogsInspector => 3,
            PaneId::Images => 4,
            PaneId::NetworksMounts => 5,
            PaneId::TasksPulling => 6,
        }
    }

    pub const fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(PaneId::Explorer),
            2 => Some(PaneId::LiveStats),
            3 => Some(PaneId::LogsInspector),
            4 => Some(PaneId::Images),
            5 => Some(PaneId::NetworksMounts),
            6 => Some(PaneId::TasksPulling),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            PaneId::Explorer => PaneId::LiveStats,
            PaneId::LiveStats => PaneId::LogsInspector,
            PaneId::LogsInspector => PaneId::Images,
            PaneId::Images => PaneId::NetworksMounts,
            PaneId::NetworksMounts => PaneId::TasksPulling,
            PaneId::TasksPulling => PaneId::Explorer,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            PaneId::Explorer => PaneId::TasksPulling,
            PaneId::LiveStats => PaneId::Explorer,
            PaneId::LogsInspector => PaneId::LiveStats,
            PaneId::Images => PaneId::LogsInspector,
            PaneId::NetworksMounts => PaneId::Images,
            PaneId::TasksPulling => PaneId::NetworksMounts,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            PaneId::Explorer => "Explorer",
            PaneId::LiveStats => "Live Stats",
            PaneId::LogsInspector => "Live Logs & Inspector",
            PaneId::Images => "Images",
            PaneId::NetworksMounts => "Networks & Mounts",
            PaneId::TasksPulling => "Tasks & Pulling",
        }
    }

    pub const fn chrome_icon(self) -> ChromeIcon {
        match self {
            PaneId::Explorer => ChromeIcon::Explorer,
            PaneId::LiveStats => ChromeIcon::LiveStats,
            PaneId::LogsInspector => ChromeIcon::LiveLogs,
            PaneId::Images => ChromeIcon::Images,
            PaneId::NetworksMounts => ChromeIcon::NetworksMounts,
            PaneId::TasksPulling => ChromeIcon::TasksPulling,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum InspectorTab {
    Logs,
    Env,
    InspectMounts,
}

impl InspectorTab {
    pub const ALL: [InspectorTab; 3] = [
        InspectorTab::Logs,
        InspectorTab::Env,
        InspectorTab::InspectMounts,
    ];

    pub const fn next(self) -> Self {
        match self {
            InspectorTab::Logs => InspectorTab::Env,
            InspectorTab::Env => InspectorTab::InspectMounts,
            InspectorTab::InspectMounts => InspectorTab::Logs,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            InspectorTab::Logs => InspectorTab::InspectMounts,
            InspectorTab::Env => InspectorTab::Logs,
            InspectorTab::InspectMounts => InspectorTab::Env,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            InspectorTab::Logs => "Logs",
            InspectorTab::Env => "Env",
            InspectorTab::InspectMounts => "Inspect/Mounts",
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BentoSplitRatios {
    pub left_col_width: u16,
    pub bottom_row_height: u16,
}

impl BentoSplitRatios {
    pub const MIN_LEFT_COL_WIDTH: u16 = MIN_LEFT_COL_WIDTH;
    pub const MAX_LEFT_COL_WIDTH: u16 = MAX_LEFT_COL_WIDTH;
    pub const MIN_BOTTOM_ROW_HEIGHT: u16 = MIN_BOTTOM_ROW_HEIGHT;
    pub const MAX_BOTTOM_ROW_HEIGHT: u16 = MAX_BOTTOM_ROW_HEIGHT;
}

impl Default for BentoSplitRatios {
    fn default() -> Self {
        Self {
            left_col_width: 34,
            bottom_row_height: 7,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LayoutMode {
    FullBento,
    CompactTier1,
    CompactTier2AutoZoom,
    TooSmall,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BentoGeometry {
    pub terminal_area: Rect,
    pub mode: LayoutMode,
    pub header: Option<Rect>,
    pub body: Rect,
    pub status: Rect,
    pub helper: Option<Rect>,
    pub explorer: Option<Rect>,
    pub live_stats: Option<Rect>,
    pub logs_inspector: Option<Rect>,
    pub images: Option<Rect>,
    pub networks_mounts: Option<Rect>,
    pub tasks_pulling: Option<Rect>,
    pub vertical_divider: Option<Rect>,
    pub horizontal_bottom_border_y: Option<u16>,
}

impl BentoGeometry {
    pub fn pane_rect(&self, pane: PaneId) -> Option<Rect> {
        match pane {
            PaneId::Explorer => self.explorer,
            PaneId::LiveStats => self.live_stats,
            PaneId::LogsInspector => self.logs_inspector,
            PaneId::Images => self.images,
            PaneId::NetworksMounts => self.networks_mounts,
            PaneId::TasksPulling => self.tasks_pulling,
        }
    }

    pub fn pane_at(&self, col: u16, row: u16) -> Option<PaneId> {
        for pane in PaneId::ALL {
            if let Some(rect) = self.pane_rect(pane)
                && rect_contains(rect, col, row)
            {
                return Some(pane);
            }
        }
        None
    }

    fn set_single_pane(&mut self, pane: PaneId, rect: Rect) {
        self.explorer = None;
        self.live_stats = None;
        self.logs_inspector = None;
        self.images = None;
        self.networks_mounts = None;
        self.tasks_pulling = None;
        self.vertical_divider = None;
        self.horizontal_bottom_border_y = None;
        match pane {
            PaneId::Explorer => self.explorer = Some(rect),
            PaneId::LiveStats => self.live_stats = Some(rect),
            PaneId::LogsInspector => self.logs_inspector = Some(rect),
            PaneId::Images => self.images = Some(rect),
            PaneId::NetworksMounts => self.networks_mounts = Some(rect),
            PaneId::TasksPulling => self.tasks_pulling = Some(rect),
        }
    }
}

fn bounded(area: Rect) -> Rect {
    Rect::new(
        area.x,
        area.y,
        area.width.min(u16::MAX - area.x),
        area.height.min(u16::MAX - area.y),
    )
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    !rect.is_empty() && col >= rect.x && col < rect.right() && row >= rect.y && row < rect.bottom()
}

pub fn inner(area: Rect) -> Rect {
    let area = bounded(area);
    Rect::new(
        area.x + u16::from(area.width > 0),
        area.y + u16::from(area.height > 0),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    )
}

/// Reserves 1 rightmost column for a vertical scrollbar when width >= 3 and height >= 2.
pub fn scroll_rows(area: Rect) -> (Rect, Option<Rect>) {
    let area = bounded(area);
    if area.width < 3 || area.height < 2 {
        return (area, None);
    }
    let rows = Rect::new(area.x, area.y, area.width - 1, area.height);
    let rail = Rect::new(rows.right(), rows.y, 1, rows.height);
    (rows, Some(rail))
}

/// Card 5 tabs and viewports shared by rendering and mouse hit-testing.
pub fn resource_tab_rects(area: Rect) -> [Rect; 3] {
    let inside = inner(area);
    let third = inside.width / 3;
    [
        Rect::new(inside.x, inside.y, third, inside.height.min(1)),
        Rect::new(inside.x + third, inside.y, third, inside.height.min(1)),
        Rect::new(
            inside.x + third * 2,
            inside.y,
            inside.width - third * 2,
            inside.height.min(1),
        ),
    ]
}

pub fn resource_rows_rect(area: Rect, context: bool) -> (Rect, Option<Rect>) {
    let inside = inner(area);
    let header = inside.height.min(if context { 1 } else { 2 });
    scroll_rows(Rect::new(
        inside.x,
        inside.y + header,
        inside.width,
        inside.height - header,
    ))
}

pub fn resource_refresh_rect(area: Rect) -> Option<Rect> {
    let inside = inner(area);
    (inside.height >= 2 && inside.width >= 6)
        .then(|| Rect::new(inside.right() - 5, inside.y + 1, 4, 1))
}

pub fn resource_close_rect(area: Rect) -> Option<Rect> {
    let modal = help_modal_rect(area)?;
    Some(Rect::new(modal.right() - 13, modal.y, 11, 1))
}

pub fn resource_detail_rows_rect(area: Rect) -> Option<(Rect, Option<Rect>)> {
    let inside = inner(help_modal_rect(area)?);
    Some(scroll_rows(Rect::new(
        inside.x,
        inside.y + 1,
        inside.width,
        inside.height.saturating_sub(1),
    )))
}

pub fn compute_bento_geometry(
    area: Rect,
    ratios: BentoSplitRatios,
    focused: PaneId,
    zoomed: Option<PaneId>,
) -> BentoGeometry {
    let area = bounded(area);

    if area.width < 40 || area.height < 10 {
        let status_h = area.height.min(1);
        let status = Rect::new(
            area.x,
            area.bottom().saturating_sub(status_h),
            area.width,
            status_h,
        );
        return BentoGeometry {
            terminal_area: area,
            mode: LayoutMode::TooSmall,
            header: None,
            body: area,
            status,
            helper: None,
            explorer: None,
            live_stats: None,
            logs_inspector: None,
            images: None,
            networks_mounts: None,
            tasks_pulling: None,
            vertical_divider: None,
            horizontal_bottom_border_y: None,
        };
    }

    let mode = if area.width >= 100 && area.height >= 26 {
        LayoutMode::FullBento
    } else if area.width >= 80 && area.height >= 18 {
        LayoutMode::CompactTier1
    } else {
        LayoutMode::CompactTier2AutoZoom
    };

    let (header_h, status_h, helper_h) = match mode {
        LayoutMode::FullBento => (3u16, 3u16, 1u16),
        LayoutMode::CompactTier1 | LayoutMode::CompactTier2AutoZoom => (1u16, 1u16, 1u16),
        LayoutMode::TooSmall => unreachable!(),
    };

    let header = Some(Rect::new(area.x, area.y, area.width, header_h));
    let dock_h = status_h + helper_h;
    let body_h = area.height.saturating_sub(header_h + dock_h);
    let body = Rect::new(area.x, area.y + header_h, area.width, body_h);
    let status = Rect::new(
        area.x,
        area.bottom().saturating_sub(dock_h),
        area.width,
        status_h,
    );
    let helper = Some(Rect::new(
        area.x,
        area.bottom().saturating_sub(helper_h),
        area.width,
        helper_h,
    ));

    let mut geom = BentoGeometry {
        terminal_area: area,
        mode,
        header,
        body,
        status,
        helper,
        explorer: None,
        live_stats: None,
        logs_inspector: None,
        images: None,
        networks_mounts: None,
        tasks_pulling: None,
        vertical_divider: None,
        horizontal_bottom_border_y: None,
    };

    if let Some(zoom_pane) = zoomed {
        geom.set_single_pane(zoom_pane, body);
        return geom;
    }

    match mode {
        LayoutMode::TooSmall => unreachable!(),
        LayoutMode::CompactTier2AutoZoom => {
            geom.set_single_pane(focused, body);
        }
        LayoutMode::CompactTier1 => {
            if matches!(
                focused,
                PaneId::Images | PaneId::NetworksMounts | PaneId::TasksPulling
            ) {
                geom.set_single_pane(focused, body);
                return geom;
            }

            let min_right = 44u16.min(body.width.saturating_sub(MIN_LEFT_COL_WIDTH + 1));
            let max_left = body
                .width
                .saturating_sub(min_right + 1)
                .clamp(MIN_LEFT_COL_WIDTH, MAX_LEFT_COL_WIDTH);
            let left_w = ratios.left_col_width.clamp(MIN_LEFT_COL_WIDTH, max_left);

            let right_x = body.x + left_w + 1;
            let right_w = body.width.saturating_sub(left_w + 1);

            geom.explorer = Some(Rect::new(body.x, body.y, left_w, body.height));
            geom.vertical_divider = Some(Rect::new(body.x + left_w, body.y, 1, body.height));

            if body.height >= 12 {
                let stats_h = if body.height >= 18 { 5u16 } else { 4u16 };
                geom.live_stats = Some(Rect::new(right_x, body.y, right_w, stats_h));
                geom.logs_inspector = Some(Rect::new(
                    right_x,
                    body.y + stats_h,
                    right_w,
                    body.height.saturating_sub(stats_h),
                ));
            } else if focused == PaneId::LiveStats {
                geom.live_stats = Some(Rect::new(right_x, body.y, right_w, body.height));
            } else {
                geom.logs_inspector = Some(Rect::new(right_x, body.y, right_w, body.height));
            }
        }
        LayoutMode::FullBento => {
            let max_bottom = body
                .height
                .saturating_sub(11)
                .clamp(MIN_BOTTOM_ROW_HEIGHT, MAX_BOTTOM_ROW_HEIGHT);
            let bottom_h = ratios
                .bottom_row_height
                .clamp(MIN_BOTTOM_ROW_HEIGHT, max_bottom);
            let top_h = body.height.saturating_sub(bottom_h);
            let bottom_y = body.y + top_h;

            let min_right = 44u16.min(body.width.saturating_sub(MIN_LEFT_COL_WIDTH + 1));
            let max_left = body
                .width
                .saturating_sub(min_right + 1)
                .clamp(MIN_LEFT_COL_WIDTH, MAX_LEFT_COL_WIDTH);
            let left_w = ratios.left_col_width.clamp(MIN_LEFT_COL_WIDTH, max_left);

            let right_x = body.x + left_w + 1;
            let right_w = body.width.saturating_sub(left_w + 1);

            let stats_h = if top_h >= 11 { 5u16 } else { 4u16 };
            let logs_h = top_h.saturating_sub(stats_h);

            geom.explorer = Some(Rect::new(body.x, body.y, left_w, top_h));
            geom.vertical_divider = Some(Rect::new(body.x + left_w, body.y, 1, top_h));
            geom.live_stats = Some(Rect::new(right_x, body.y, right_w, stats_h));
            geom.logs_inspector = Some(Rect::new(right_x, body.y + stats_h, right_w, logs_h));

            geom.horizontal_bottom_border_y = Some(bottom_y);
            geom.images = Some(Rect::new(body.x, bottom_y, left_w, bottom_h));

            let net_w = right_w.saturating_sub(1) / 2;
            let tasks_x = right_x + net_w + 1;
            let tasks_w = right_w.saturating_sub(net_w + 1);
            geom.networks_mounts = Some(Rect::new(right_x, bottom_y, net_w, bottom_h));
            geom.tasks_pulling = Some(Rect::new(tasks_x, bottom_y, tasks_w, bottom_h));
        }
    }

    geom
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

pub fn floating_pty_modal_rect(area: Rect) -> Option<Rect> {
    let area = bounded(area);
    if area.width < 40 || area.height < 12 {
        return None;
    }
    let w = (((u32::from(area.width) * 80) / 100) as u16)
        .max(40)
        .min(area.width);
    let h = (((u32::from(area.height) * 75) / 100) as u16)
        .max(12)
        .min(area.height);
    Some(centered_rect(area, w, h))
}

pub fn confirm_modal_rect(area: Rect) -> Option<Rect> {
    let area = bounded(area);
    if area.width < 36 || area.height < 8 {
        return None;
    }
    let w = 56u16
        .min(area.width.saturating_sub(2))
        .max(36)
        .min(area.width);
    let h = 10u16
        .min(area.height.saturating_sub(2))
        .max(8)
        .min(area.height);
    Some(centered_rect(area, w, h))
}

/// Button rectangles shared by confirmation rendering and mouse input.
pub fn confirm_button_rects(
    area: Rect,
    cancel_width: u16,
    confirm_width: u16,
) -> Option<(Rect, Rect)> {
    centered_button_rects(
        inner(confirm_modal_rect(area)?),
        cancel_width,
        confirm_width,
    )
}

fn centered_button_rects(
    inside: Rect,
    cancel_width: u16,
    confirm_width: u16,
) -> Option<(Rect, Rect)> {
    let total = cancel_width.checked_add(3)?.checked_add(confirm_width)?;
    if total > inside.width {
        return None;
    }
    let x = inside.x + (inside.width - total) / 2;
    let y = inside.bottom() - 1;
    Some((
        Rect::new(x, y, cancel_width, 1),
        Rect::new(x + cancel_width + 3, y, confirm_width, 1),
    ))
}

pub fn appearance_modal_rect(area: Rect) -> Option<Rect> {
    let area = bounded(area);
    if area.width < 40 || area.height < 10 {
        return None;
    }
    let w = 48u16
        .min(area.width.saturating_sub(2))
        .max(40)
        .min(area.width);
    let h = 12u16
        .min(area.height.saturating_sub(2))
        .max(10)
        .min(area.height);
    Some(centered_rect(area, w, h))
}

/// Hit targets within a valid `appearance_modal_rect`, shared by rendering and input.
pub struct AppearanceControls {
    pub option_rows: [Rect; 3],
    pub apply: Rect,
    pub cancel: Rect,
}

impl AppearanceControls {
    pub const APPLY_LABEL: &'static str = "[ Apply ]";
    pub const CANCEL_LABEL: &'static str = "[ Cancel ]";
}

pub fn appearance_control_rects(modal: Rect) -> AppearanceControls {
    let inside = inner(modal);
    let option_rows = std::array::from_fn(|index| {
        Rect::new(
            inside.x + 1,
            inside.y + 1 + index as u16 * 2,
            inside.width.saturating_sub(2),
            1,
        )
    });
    let apply_width = AppearanceControls::APPLY_LABEL.len() as u16;
    let cancel_width = AppearanceControls::CANCEL_LABEL.len() as u16;
    let total_width = apply_width + 3 + cancel_width;
    let x = inside.x + inside.width.saturating_sub(total_width) / 2;
    let y = inside.bottom() - 1;
    AppearanceControls {
        option_rows,
        apply: Rect::new(x, y, apply_width, 1),
        cancel: Rect::new(x + apply_width + 3, y, cancel_width, 1),
    }
}

pub fn input_modal_rect(area: Rect) -> Option<Rect> {
    let area = bounded(area);
    if area.width < 40 || area.height < 7 {
        return None;
    }
    let w = 54u16
        .min(area.width.saturating_sub(2))
        .max(40)
        .min(area.width);
    let h = 7u16.min(area.height);
    Some(centered_rect(area, w, h))
}

pub struct PullImageGeometry {
    pub modal: Rect,
    pub field: Rect,
    pub pull: Rect,
    pub cancel: Rect,
}

impl PullImageGeometry {
    pub const PULL_LABEL: &'static str = "[ Pull ]";
    pub const CANCEL_LABEL: &'static str = "[ Cancel ]";
}

pub fn pull_image_geometry(area: Rect) -> Option<PullImageGeometry> {
    let modal = input_modal_rect(area)?;
    let inside = inner(modal);
    let (pull, cancel) = centered_button_rects(
        inside,
        PullImageGeometry::PULL_LABEL.len() as u16,
        PullImageGeometry::CANCEL_LABEL.len() as u16,
    )?;
    Some(PullImageGeometry {
        modal,
        field: Rect::new(inside.x + 1, inside.y + 2, inside.width - 2, 1),
        pull,
        cancel,
    })
}

pub struct ComposeMenuGeometry {
    pub modal: Rect,
    pub rows: Rect,
    pub run: Rect,
    pub close: Rect,
}

impl ComposeMenuGeometry {
    pub const RUN_LABEL: &'static str = "[ Run ]";
    pub const CLOSE_LABEL: &'static str = "[ Close ]";
}

pub fn compose_menu_geometry(area: Rect, item_count: usize) -> Option<ComposeMenuGeometry> {
    let modal = appearance_modal_rect(area)?;
    let inside = inner(modal);
    let rows = u16::try_from(item_count).ok()?;
    if rows > inside.height.saturating_sub(2) {
        return None;
    }
    let (run, close) = centered_button_rects(
        inside,
        ComposeMenuGeometry::RUN_LABEL.len() as u16,
        ComposeMenuGeometry::CLOSE_LABEL.len() as u16,
    )?;
    Some(ComposeMenuGeometry {
        modal,
        rows: Rect::new(inside.x, inside.y, inside.width, rows),
        run,
        close,
    })
}

pub fn help_modal_rect(area: Rect) -> Option<Rect> {
    let area = bounded(area);
    if area.width < 40 || area.height < 10 {
        return None;
    }
    let w = (((u32::from(area.width) * 76) / 100) as u16)
        .max(40)
        .min(area.width);
    let h = (((u32::from(area.height) * 80) / 100) as u16)
        .max(10)
        .min(area.height);
    Some(centered_rect(area, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_bento_geometry_120x36_has_all_six_panes_non_overlapping() {
        let area = Rect::new(0, 0, 120, 36);
        let geom =
            compute_bento_geometry(area, BentoSplitRatios::default(), PaneId::Explorer, None);

        assert_eq!(geom.mode, LayoutMode::FullBento);
        assert_eq!(geom.header, Some(Rect::new(0, 0, 120, 3)));
        assert_eq!(geom.status, Rect::new(0, 32, 120, 3));
        assert_eq!(geom.helper, Some(Rect::new(0, 35, 120, 1)));
        assert_eq!(geom.body, Rect::new(0, 3, 120, 29));

        let panes: Vec<Rect> = PaneId::ALL
            .iter()
            .map(|&p| {
                geom.pane_rect(p)
                    .expect("all 6 panes must exist in FullBento")
            })
            .collect();

        for (i, a) in panes.iter().enumerate() {
            assert!(!a.is_empty());
            assert_eq!(a.intersection(geom.body), *a);
            for b in panes.iter().skip(i + 1) {
                assert!(
                    a.intersection(*b).is_empty(),
                    "panes overlap: {a:?} vs {b:?}"
                );
            }
        }

        let div = geom.vertical_divider.expect("vertical divider must exist");
        assert_eq!(div.width, 1);
        assert_eq!(div.x, geom.explorer.unwrap().right());
        assert!(geom.horizontal_bottom_border_y.is_some());

        // pane_at hit-testing
        let exp = geom.explorer.unwrap();
        assert_eq!(geom.pane_at(exp.x + 1, exp.y + 1), Some(PaneId::Explorer));
        let tasks = geom.tasks_pulling.unwrap();
        assert_eq!(
            geom.pane_at(tasks.x + 1, tasks.y + 1),
            Some(PaneId::TasksPulling)
        );
        assert_eq!(geom.pane_at(div.x, div.y), None);
    }

    #[test]
    fn compact_tier1_80x22_uses_compact_bars_and_hides_bottom_row() {
        let area = Rect::new(0, 0, 80, 22);
        let geom =
            compute_bento_geometry(area, BentoSplitRatios::default(), PaneId::Explorer, None);

        assert_eq!(geom.mode, LayoutMode::CompactTier1);
        assert_eq!(geom.header.unwrap().height, 1);
        assert_eq!(geom.status.height, 1);
        assert_eq!(geom.helper.unwrap().height, 1);
        assert!(geom.explorer.is_some());
        assert!(geom.live_stats.is_some());
        assert!(geom.logs_inspector.is_some());
        assert!(geom.images.is_none());
        assert!(geom.networks_mounts.is_none());
        assert!(geom.tasks_pulling.is_none());

        // Focusing a bottom-row pane auto-zooms it into body in CompactTier1
        let geom_img =
            compute_bento_geometry(area, BentoSplitRatios::default(), PaneId::Images, None);
        assert_eq!(geom_img.images, Some(geom_img.body));
        assert!(geom_img.explorer.is_none());
    }

    #[test]
    fn compact_tier2_50x14_auto_zooms_focused_pane() {
        let area = Rect::new(0, 0, 50, 14);
        let geom = compute_bento_geometry(
            area,
            BentoSplitRatios::default(),
            PaneId::LogsInspector,
            None,
        );

        assert_eq!(geom.mode, LayoutMode::CompactTier2AutoZoom);
        assert_eq!(geom.logs_inspector, Some(geom.body));
        assert!(geom.explorer.is_none());
        assert!(geom.live_stats.is_none());
        assert!(geom.images.is_none());
        assert!(geom.networks_mounts.is_none());
        assert!(geom.tasks_pulling.is_none());
        assert!(geom.vertical_divider.is_none());
    }

    #[test]
    fn too_small_30x8_returns_guard_mode() {
        let area = Rect::new(0, 0, 30, 8);
        let geom =
            compute_bento_geometry(area, BentoSplitRatios::default(), PaneId::Explorer, None);

        assert_eq!(geom.mode, LayoutMode::TooSmall);
        assert!(geom.header.is_none());
        assert!(geom.helper.is_none());
        for p in PaneId::ALL {
            assert!(geom.pane_rect(p).is_none());
        }
    }

    #[test]
    fn zoom_mode_expands_target_pane_to_full_body() {
        let area = Rect::new(0, 0, 120, 36);
        let geom = compute_bento_geometry(
            area,
            BentoSplitRatios::default(),
            PaneId::Explorer,
            Some(PaneId::LogsInspector),
        );

        assert_eq!(geom.mode, LayoutMode::FullBento);
        assert_eq!(geom.logs_inspector, Some(geom.body));
        assert!(geom.explorer.is_none());
        assert!(geom.live_stats.is_none());
        assert!(geom.images.is_none());
        assert!(geom.networks_mounts.is_none());
        assert!(geom.tasks_pulling.is_none());
        assert!(geom.vertical_divider.is_none());
    }

    #[test]
    fn confirm_modal_rect_enforces_36x8_security_guard() {
        assert!(confirm_modal_rect(Rect::new(0, 0, 35, 8)).is_none());
        assert!(confirm_modal_rect(Rect::new(0, 0, 36, 7)).is_none());

        let exact = confirm_modal_rect(Rect::new(0, 0, 36, 8)).expect("36x8 must succeed");
        assert_eq!(exact, Rect::new(0, 0, 36, 8));

        let large = confirm_modal_rect(Rect::new(0, 0, 120, 36)).expect("large must succeed");
        assert_eq!(large.width, 56);
        assert_eq!(large.height, 10);
        assert!(large.x > 0 && large.y > 0);
    }

    #[test]
    fn confirmation_buttons_fit_at_minimum_and_have_no_small_screen_targets() {
        for area in [Rect::new(0, 0, 35, 8), Rect::new(0, 0, 36, 7)] {
            assert!(confirm_button_rects(area, 10, 8).is_none());
        }
        for area in [Rect::new(0, 0, 36, 8), Rect::new(5, 7, 120, 36)] {
            let (cancel, confirm) = confirm_button_rects(area, 10, 8).unwrap();
            let inside = inner(confirm_modal_rect(area).unwrap());
            assert_eq!(cancel.intersection(inside), cancel);
            assert_eq!(confirm.intersection(inside), confirm);
            assert_eq!(cancel.width, 10);
            assert_eq!(confirm.width, 8);
            assert_eq!(confirm.x - cancel.right(), 3);
            assert_eq!(cancel.y, inside.bottom() - 1);
            assert_eq!(confirm.y, cancel.y);
        }
    }

    #[test]
    fn scroll_rows_reserves_one_column_only_when_large_enough() {
        assert_eq!(scroll_rows(Rect::new(0, 0, 2, 5)).1, None);
        assert_eq!(scroll_rows(Rect::new(0, 0, 10, 1)).1, None);
        let (rows, rail) = scroll_rows(Rect::new(1, 2, 10, 5));
        assert_eq!(rows, Rect::new(1, 2, 9, 5));
        assert_eq!(rail, Some(Rect::new(10, 2, 1, 5)));
    }
}
