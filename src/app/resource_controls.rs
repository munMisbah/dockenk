use super::*;
use crate::{
    chrome::{
        help_modal_rect, resource_close_rect, resource_detail_rows_rect, resource_refresh_rect,
        resource_rows_rect, resource_tab_rects,
    },
    logs::sanitize_untrusted_text_cow,
    scrollbar::{self, ScrollbarHit},
};
use unicode_width::UnicodeWidthStr;

impl App {
    fn resource_card_rect(&self) -> Option<Rect> {
        let geometry = self
            .geometry
            .filter(|_| self.geometry_valid)
            .unwrap_or_else(|| {
                compute_bento_geometry(
                    self.current_terminal_area(),
                    self.ratios,
                    self.focused_pane,
                    self.zoomed_pane,
                )
            });
        geometry.pane_rect(PaneId::NetworksMounts)
    }

    pub(super) fn resource_viewport_rows(&self) -> usize {
        self.resource_card_rect()
            .map(|area| usize::from(resource_rows_rect(area, false).0.height))
            .unwrap_or(1)
            .max(1)
    }

    pub(super) fn request_refresh(&mut self) {
        let queued = self.send_cmd(BackendCommand::RefreshAll);
        self.resources.refreshing = queued;
        self.status_message = if queued {
            "Refreshing Docker snapshot..."
        } else {
            "Could not queue Docker refresh"
        }
        .to_string();
        self.status_is_error = !queued;
    }

    fn switch_resource_tab(&mut self, tab: ResourceTab) {
        self.resources.tab = tab;
        self.resources.ensure_visible(self.resource_viewport_rows());
        self.resource_scroll_drag = None;
        self.geometry_valid = false;
    }

    fn open_resource_detail(&mut self) {
        if let Some(target) = self.resources.selected_target() {
            self.modal = Modal::ResourceDetail {
                target,
                scroll: 0,
                horizontal: 0,
            };
            self.resource_scroll_drag = None;
            self.geometry_valid = false;
        }
    }

    pub(super) fn handle_networks_key(&mut self, key: KeyEvent) {
        let forward = match key.code {
            KeyCode::Char('[')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(false)
            }
            KeyCode::Char(']')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                Some(true)
            }
            KeyCode::Left if key.modifiers == KeyModifiers::ALT => Some(false),
            KeyCode::Right if key.modifiers == KeyModifiers::ALT => Some(true),
            _ => None,
        };
        if let Some(forward) = forward {
            self.switch_resource_tab(self.resources.tab.cycle(forward));
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        if self.resources.tab == ResourceTab::Context {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.scroll_resources(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_resources(1),
                KeyCode::PageUp => self
                    .scroll_resources(-(self.pane_viewport_rows(PaneId::NetworksMounts) as isize)),
                KeyCode::PageDown => {
                    self.scroll_resources(self.pane_viewport_rows(PaneId::NetworksMounts) as isize)
                }
                KeyCode::Home => {
                    self.networks_scroll = 0;
                    self.geometry_valid = false;
                }
                KeyCode::End => self.scroll_resources(isize::MAX),
                KeyCode::Enter => {
                    if let Some(net) = self.inspect.networks.first() {
                        self.status_message = format!(
                            "Network {} ({}) IP={} GW={} MAC={}",
                            sanitize_untrusted_text(&net.network_name),
                            sanitize_untrusted_text(&net.driver),
                            sanitize_untrusted_text(&net.ipv4),
                            sanitize_untrusted_text(&net.gateway),
                            sanitize_untrusted_text(&net.mac)
                        );
                        self.status_is_error = false;
                    } else if let Some(mount) = self.inspect.mounts.first() {
                        self.status_message = format!(
                            "Mount ({}) {} -> {} [{}]",
                            sanitize_untrusted_text(&mount.kind),
                            sanitize_untrusted_text(&mount.source),
                            sanitize_untrusted_text(&mount.destination),
                            if mount.rw { "rw" } else { "ro" }
                        );
                        self.status_is_error = false;
                    }
                }
                _ => {}
            }
            return;
        }
        let height = self.resource_viewport_rows();
        let selected = self.resources.selected();
        let next = match key.code {
            KeyCode::Up | KeyCode::Char('k') => Some(selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => Some(selected.saturating_add(1)),
            KeyCode::PageUp => Some(selected.saturating_sub(height)),
            KeyCode::PageDown => Some(selected.saturating_add(height)),
            KeyCode::Home => Some(0),
            KeyCode::End => Some(self.resources.count().saturating_sub(1)),
            KeyCode::Enter => {
                self.open_resource_detail();
                None
            }
            _ => None,
        };
        if let Some(next) = next {
            self.resources.select(next, height);
            self.resource_scroll_drag = None;
            self.geometry_valid = false;
        }
    }

    pub(super) fn scroll_resources(&mut self, delta: isize) {
        let height = self.pane_viewport_rows(PaneId::NetworksMounts);
        if self.resources.tab == ResourceTab::Context {
            let total = self
                .inspect
                .networks
                .len()
                .saturating_mul(2)
                .saturating_add(self.inspect.mounts.len());
            self.networks_scroll =
                shifted(self.networks_scroll, delta).min(total.saturating_sub(height));
        } else {
            self.resources
                .set_scroll(shifted(self.resources.scroll(), delta), height);
        }
        self.geometry_valid = false;
    }

    pub(super) fn handle_resource_card_click(&mut self, mouse: MouseEvent, area: Rect) {
        for (tab, rect) in ResourceTab::ALL.into_iter().zip(resource_tab_rects(area)) {
            if rect.width >= tab.label().len() as u16
                && rect.contains((mouse.column, mouse.row).into())
            {
                self.switch_resource_tab(tab);
                return;
            }
        }
        if self.resources.tab == ResourceTab::Context {
            return;
        }
        if resource_refresh_rect(area)
            .is_some_and(|rect| rect.contains((mouse.column, mouse.row).into()))
        {
            self.request_refresh();
            return;
        }
        let (rows, _) = resource_rows_rect(area, false);
        if rows.contains((mouse.column, mouse.row).into()) {
            let index = self
                .resources
                .scroll()
                .saturating_add(usize::from(mouse.row - rows.y));
            if index < self.resources.count() {
                self.resources.select(index, usize::from(rows.height));
                self.open_resource_detail();
            }
        }
    }

    // One capture slot is sufficient: a modal suspends its card, and all transitions clear capture.
    fn scrollbar_pointer(
        &mut self,
        mouse: MouseEvent,
        rail: Option<Rect>,
        total: usize,
        height: usize,
        offset: usize,
    ) -> Option<usize> {
        let rail = rail?;
        let metrics = scrollbar::compute_metrics(rail.height, total, height, offset)?;
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) if self.resource_scroll_drag.is_some() => {
                Some(scrollbar::offset_from_drag(
                    metrics,
                    i32::from(mouse.row) - i32::from(rail.y),
                    self.resource_scroll_drag.unwrap(),
                ))
            }
            MouseEventKind::Down(MouseButton::Left)
                if rail.contains((mouse.column, mouse.row).into()) =>
            {
                match scrollbar::hit_test(metrics, mouse.row - rail.y) {
                    ScrollbarHit::BeforeThumb => Some(offset.saturating_sub(height)),
                    ScrollbarHit::AfterThumb => {
                        Some(offset.saturating_add(height).min(metrics.max_offset))
                    }
                    ScrollbarHit::OnThumb { grab_offset } => {
                        self.resource_scroll_drag = Some(grab_offset);
                        Some(offset)
                    }
                }
            }
            _ => None,
        }
    }

    pub(super) fn handle_resource_scrollbar_mouse(
        &mut self,
        mouse: MouseEvent,
        geometry: BentoGeometry,
    ) -> bool {
        if self.resources.tab == ResourceTab::Context {
            return false;
        }
        let Some(area) = geometry.pane_rect(PaneId::NetworksMounts) else {
            return false;
        };
        let (rows, rail) = resource_rows_rect(area, false);
        let old = self.resources.scroll();
        let Some(offset) = self.scrollbar_pointer(
            mouse,
            rail,
            self.resources.count(),
            usize::from(rows.height),
            old,
        ) else {
            return false;
        };
        self.resources.set_scroll(offset, usize::from(rows.height));
        if old != self.resources.scroll() {
            self.geometry_valid = false;
        }
        true
    }

    pub(super) fn reconcile_resource_detail(&mut self) {
        let Some((rows, _)) = resource_detail_rows_rect(self.current_terminal_area()) else {
            return;
        };
        let Modal::ResourceDetail {
            target, horizontal, ..
        } = &self.modal
        else {
            return;
        };
        let detail = self.resources.detail(target);
        let total = detail.as_ref().map_or(0, |detail| detail.field_count());
        let max_horizontal = if *horizontal == 0 {
            0
        } else {
            detail
                .as_ref()
                .map(|detail| {
                    (0..detail.field_count())
                        .filter_map(|index| detail.field(index))
                        .map(|(_, value)| {
                            UnicodeWidthStr::width(sanitize_untrusted_text_cow(&value).as_ref())
                        })
                        .max()
                        .unwrap_or(0)
                        .saturating_sub(usize::from(rows.width.saturating_sub(15)))
                })
                .unwrap_or(0)
        };
        if let Modal::ResourceDetail {
            scroll, horizontal, ..
        } = &mut self.modal
        {
            *scroll = (*scroll).min(total.saturating_sub(usize::from(rows.height)));
            *horizontal = (*horizontal).min(max_horizontal);
        }
    }

    pub(super) fn handle_resource_detail_key(&mut self, key: KeyEvent) {
        if is_ctrl_char(key, 'q') {
            self.request_quit();
            return;
        }
        if key.code == KeyCode::F(1) {
            self.resource_scroll_drag = None;
            let current = std::mem::replace(&mut self.modal, Modal::None);
            self.open_help(Some(current));
            return;
        }
        if key.code == KeyCode::F(5) {
            self.request_refresh();
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
            self.modal = Modal::None;
            self.resource_scroll_drag = None;
            self.geometry_valid = false;
            return;
        }
        let Some((rows, _)) = resource_detail_rows_rect(self.current_terminal_area()) else {
            return;
        };
        let Modal::ResourceDetail { target, .. } = &self.modal else {
            return;
        };
        let detail = self.resources.detail(target);
        let total = detail.as_ref().map_or(0, |detail| detail.field_count());
        let max_horizontal = if key.code == KeyCode::Right {
            detail
                .as_ref()
                .map(|detail| {
                    (0..detail.field_count())
                        .filter_map(|index| detail.field(index))
                        .map(|(_, value)| {
                            UnicodeWidthStr::width(sanitize_untrusted_text_cow(&value).as_ref())
                        })
                        .max()
                        .unwrap_or(0)
                        .saturating_sub(usize::from(rows.width.saturating_sub(15)))
                })
                .unwrap_or(0)
        } else {
            0
        };
        let height = usize::from(rows.height).max(1);
        if let Modal::ResourceDetail {
            scroll, horizontal, ..
        } = &mut self.modal
        {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll = scroll.saturating_add(1),
                KeyCode::PageUp => *scroll = scroll.saturating_sub(height),
                KeyCode::PageDown => *scroll = scroll.saturating_add(height),
                KeyCode::Home => {
                    *scroll = 0;
                    *horizontal = 0;
                }
                KeyCode::End => *scroll = total.saturating_sub(height),
                KeyCode::Left => *horizontal = horizontal.saturating_sub(4),
                KeyCode::Right => *horizontal = horizontal.saturating_add(4).min(max_horizontal),
                _ => return,
            }
            *scroll = (*scroll).min(total.saturating_sub(height));
        }
        self.resource_scroll_drag = None;
        self.geometry_valid = false;
    }

    pub(super) fn handle_resource_detail_mouse(&mut self, mouse: MouseEvent) {
        if matches!(mouse.kind, MouseEventKind::Up(MouseButton::Left)) {
            self.resource_scroll_drag = None;
            return;
        }
        if !self.geometry_valid {
            return;
        }
        let area = self.current_terminal_area();
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && resource_close_rect(area)
                .is_some_and(|rect| rect.contains((mouse.column, mouse.row).into()))
        {
            self.modal = Modal::None;
            self.resource_scroll_drag = None;
            self.geometry_valid = false;
            return;
        }
        let Some(modal) = help_modal_rect(area) else {
            return;
        };
        let Some((rows, rail)) = resource_detail_rows_rect(area) else {
            return;
        };
        let Modal::ResourceDetail { target, scroll, .. } = &self.modal else {
            return;
        };
        let total = self
            .resources
            .detail(target)
            .map_or(0, |detail| detail.field_count());
        let old = (*scroll).min(total.saturating_sub(usize::from(rows.height)));
        let offset = if modal.contains((mouse.column, mouse.row).into())
            && matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ) {
            Some(shifted(
                old,
                if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                },
            ))
        } else {
            self.scrollbar_pointer(mouse, rail, total, usize::from(rows.height), old)
        };
        if let Some(offset) = offset {
            if let Modal::ResourceDetail { scroll, .. } = &mut self.modal {
                *scroll = offset.min(total.saturating_sub(usize::from(rows.height)));
                if *scroll != old {
                    self.geometry_valid = false;
                }
            }
        }
    }
}

fn shifted(offset: usize, delta: isize) -> usize {
    if delta < 0 {
        offset.saturating_sub(delta.unsigned_abs())
    } else {
        offset.saturating_add(delta as usize)
    }
}
