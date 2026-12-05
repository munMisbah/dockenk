//! Single-line grapheme-aware editable text field (max 4096 UTF-8 bytes) with local undo/redo
//! and horizontal overflow windowing (`‹`/`›` or `<`/`>`).

use std::collections::VecDeque;
use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    text::{display_width, sanitize_ui_cow},
    theme::IconMode,
};

/// Hard UTF-8 byte cap for single-line input fields (`/` log filter, `Ctrl+F`, Pull Image `p`).
pub const MAX_FIELD_BYTES: usize = 4096;

const HISTORY_TRANSACTIONS: usize = 128;
const HISTORY_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit {
    start: usize,
    removed: String,
    inserted: String,
    before: (usize, Option<usize>),
    after: (usize, Option<usize>),
}

impl Edit {
    fn payload(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

/// Horizontal viewport slice computed by [`Field::visible_window`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldWindow {
    /// Safe display text visible inside the content region (excluding gutter indicators).
    pub visible_text: String,
    /// 0-based display column of the cursor relative to `visible_text`.
    pub cursor_col: u16,
    /// Whether text overflows to the left of the visible window.
    pub left_overflow: bool,
    /// Whether text overflows to the right of the visible window.
    pub right_overflow: bool,
    /// Left gutter width (`1` when overflow gutters are active, `0` otherwise).
    pub gutter_width: u16,
    /// Left overflow marker (`"‹"` / `"<"` when `left_overflow`, `" "` if gutter active, `""` otherwise).
    pub left_indicator: &'static str,
    /// Right overflow marker (`"›"` / `">"` when `right_overflow`, `" "` if gutter active, `""` otherwise).
    pub right_indicator: &'static str,
    /// Highlighted selection columns relative to `visible_text`, if any.
    pub selection_cols: Option<Range<u16>>,
}

impl FieldWindow {
    /// Returns the left/right overflow marker pair for the given icon mode.
    pub fn markers(icons: IconMode) -> (&'static str, &'static str) {
        match icons {
            IconMode::Ascii => ("<", ">"),
            IconMode::Nerd | IconMode::Unicode => ("‹", "›"),
        }
    }
}

struct FieldViewport {
    columns: Range<usize>,
    total_width: usize,
    cursor_col: u16,
    gutter_width: u16,
    selection_cols: Option<Range<u16>>,
}

/// Single-line grapheme-cluster-aware text input field.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Field {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    revision: u64,
    undo_stack: VecDeque<Edit>,
    redo_stack: Vec<Edit>,
    history_bytes: usize,
}

impl Field {
    /// Creates a new field initialized with `text` (truncated to [`MAX_FIELD_BYTES`] on a
    /// grapheme boundary if necessary) and places the cursor at the end.
    pub fn new(text: impl Into<String>) -> Self {
        let mut field = Self::default();
        field.set_text(&text.into());
        field.revision = 0;
        field
    }

    /// Returns the current field text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Alias for [`Field::text`].
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Replaces the entire field text (capped at [`MAX_FIELD_BYTES`] on a grapheme boundary),
    /// places the cursor at the end, and clears local undo/redo history.
    pub fn set_text(&mut self, s: &str) {
        let bounded = truncate_to_max_bytes(s, MAX_FIELD_BYTES);
        self.text.clear();
        self.text.push_str(bounded);
        self.cursor = self.text.len();
        self.anchor = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.history_bytes = 0;
        self.revision = self.revision.saturating_add(1);
    }

    /// Clears the field via an undoable edit.
    pub fn clear(&mut self) {
        self.replace(0..self.text.len(), "");
    }

    /// Returns `true` if the field is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the current cursor byte offset (always on a valid grapheme boundary).
    pub fn cursor_byte(&self) -> usize {
        self.cursor
    }

    /// Returns the active byte selection range, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        self.anchor
            .filter(|&anchor| anchor != self.cursor)
            .map(|anchor| anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    /// Returns the currently selected slice, if any.
    pub fn selected(&self) -> Option<&str> {
        self.selection().map(|range| &self.text[range])
    }

    /// Returns the monotonic edit revision counter.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Inserts a single character at the cursor (replacing any active selection).
    /// Returns `false` if the resulting UTF-8 length would exceed [`MAX_FIELD_BYTES`].
    pub fn insert_char(&mut self, ch: char) -> bool {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        self.insert_str(s)
    }

    /// Inserts a string slice at the cursor (replacing any active selection).
    /// Returns `false` atomically if the resulting UTF-8 length would exceed [`MAX_FIELD_BYTES`].
    pub fn insert_str(&mut self, s: &str) -> bool {
        let sel = self.selection();
        let sel_len = sel.as_ref().map_or(0, |r| r.len());
        let new_len = self
            .text
            .len()
            .saturating_sub(sel_len)
            .saturating_add(s.len());
        if new_len > MAX_FIELD_BYTES {
            return false;
        }
        let range = sel.unwrap_or(self.cursor..self.cursor);
        self.replace(range, s);
        true
    }

    /// Deletes the active selection or the grapheme cluster immediately before the cursor.
    /// Returns `true` if the field changed.
    pub fn backspace(&mut self) -> bool {
        self.delete_internal(true, false)
    }

    /// Deletes the active selection or the grapheme cluster immediately after the cursor.
    /// Returns `true` if the field changed.
    pub fn delete(&mut self) -> bool {
        self.delete_internal(false, false)
    }

    /// Deletes the active selection or the word before the cursor.
    pub fn backspace_word(&mut self) -> bool {
        self.delete_internal(true, true)
    }

    /// Deletes the active selection or the word after the cursor.
    pub fn delete_word(&mut self) -> bool {
        self.delete_internal(false, true)
    }

    fn delete_internal(&mut self, backward: bool, word: bool) -> bool {
        let range = self.selection().unwrap_or_else(|| {
            if backward {
                let start = if word {
                    prev_word_boundary(&self.text, self.cursor)
                } else {
                    self.text[..self.cursor]
                        .grapheme_indices(true)
                        .next_back()
                        .map_or(0, |(i, _)| i)
                };
                start..self.cursor
            } else {
                let end = if word {
                    next_word_boundary(&self.text, self.cursor)
                } else {
                    self.text[self.cursor..]
                        .graphemes(true)
                        .next()
                        .map_or(self.cursor, |g| self.cursor + g.len())
                };
                self.cursor..end
            }
        });
        if range.is_empty() {
            return false;
        }
        self.replace(range, "");
        true
    }

    /// Moves the cursor one grapheme cluster left, extending selection when `select` is `true`.
    pub fn move_left(&mut self, select: bool) {
        if !select && let Some(range) = self.selection() {
            self.cursor = range.start;
            self.anchor = None;
            return;
        }
        let prev = self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(idx, _)| idx);
        self.move_to(prev, select);
    }

    /// Moves the cursor one grapheme cluster right, extending selection when `select` is `true`.
    pub fn move_right(&mut self, select: bool) {
        if !select && let Some(range) = self.selection() {
            self.cursor = range.end;
            self.anchor = None;
            return;
        }
        let next = self.text[self.cursor..]
            .grapheme_indices(true)
            .next()
            .map_or(self.text.len(), |(_, g)| self.cursor + g.len());
        self.move_to(next, select);
    }

    /// Moves the cursor one word left, extending selection when `select` is `true`.
    pub fn move_word_left(&mut self, select: bool) {
        if !select && let Some(range) = self.selection() {
            self.cursor = range.start;
            self.anchor = None;
            return;
        }
        let next_pos = prev_word_boundary(&self.text, self.cursor);
        self.move_to(next_pos, select);
    }

    /// Moves the cursor one word right, extending selection when `select` is `true`.
    pub fn move_word_right(&mut self, select: bool) {
        if !select && let Some(range) = self.selection() {
            self.cursor = range.end;
            self.anchor = None;
            return;
        }
        let next_pos = next_word_boundary(&self.text, self.cursor);
        self.move_to(next_pos, select);
    }

    /// Moves the cursor to the start of the text, extending selection when `select` is `true`.
    pub fn move_home(&mut self, select: bool) {
        self.move_to(0, select);
    }

    /// Moves the cursor to the end of the text, extending selection when `select` is `true`.
    pub fn move_end(&mut self, select: bool) {
        let len = self.text.len();
        self.move_to(len, select);
    }

    /// Selects the entire field text.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// Moves the cursor to `byte` snapped to the nearest grapheme cluster boundary.
    pub fn move_to(&mut self, byte: usize, extend: bool) {
        let snapped = snap_to_grapheme_boundary(&self.text, byte);
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = snapped;
    }

    /// Undoes the most recent edit. Returns `true` if an edit was undone.
    pub fn undo(&mut self) -> bool {
        if let Some(edit) = self.undo_stack.pop_back() {
            self.text
                .replace_range(edit.start..edit.start + edit.inserted.len(), &edit.removed);
            (self.cursor, self.anchor) = edit.before;
            self.revision = self.revision.saturating_add(1);
            self.redo_stack.push(edit);
            true
        } else {
            false
        }
    }

    /// Redoes the most recently undone edit. Returns `true` if an edit was redone.
    pub fn redo(&mut self) -> bool {
        if let Some(edit) = self.redo_stack.pop() {
            self.text
                .replace_range(edit.start..edit.start + edit.removed.len(), &edit.inserted);
            (self.cursor, self.anchor) = edit.after;
            self.revision = self.revision.saturating_add(1);
            self.undo_stack.push_back(edit);
            true
        } else {
            false
        }
    }

    /// Handles common single-line editing `KeyEvent`s, returning `true` if consumed.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if alt {
            return false;
        }

        if control {
            match key.code {
                KeyCode::Char('z') | KeyCode::Char('Z') => {
                    if shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
                    return true;
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.redo();
                    return true;
                }
                KeyCode::Backspace => {
                    self.backspace_word();
                    return true;
                }
                KeyCode::Delete => {
                    self.delete_word();
                    return true;
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.select_all();
                    return true;
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    self.clear();
                    return true;
                }
                KeyCode::Left => {
                    self.move_word_left(shift);
                    return true;
                }
                KeyCode::Right => {
                    self.move_word_right(shift);
                    return true;
                }
                KeyCode::Home => {
                    self.move_home(shift);
                    return true;
                }
                KeyCode::End => {
                    self.move_end(shift);
                    return true;
                }
                _ => return false,
            }
        }

        match key.code {
            KeyCode::Left => {
                self.move_left(shift);
                true
            }
            KeyCode::Right => {
                self.move_right(shift);
                true
            }
            KeyCode::Home => {
                self.move_home(shift);
                true
            }
            KeyCode::End => {
                self.move_end(shift);
                true
            }
            KeyCode::Backspace => {
                self.backspace();
                true
            }
            KeyCode::Delete => {
                self.delete();
                true
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                self.insert_char(ch);
                true
            }
            _ => false,
        }
    }

    /// Computes a horizontal display window for a field of `width` terminal columns,
    /// using `‹`/`›` overflow indicators when content exceeds `width`.
    pub fn visible_window(&self, width: u16) -> FieldWindow {
        self.visible_window_with_icons(width, IconMode::Nerd)
    }

    /// Computes a horizontal display window for a field of `width` terminal columns
    /// using overflow indicators tailored to `icons` (`‹`/`›` or `<`/`>`).
    pub fn visible_window_with_icons(&self, width: u16, icons: IconMode) -> FieldWindow {
        let (left_sym, right_sym) = FieldWindow::markers(icons);
        if width == 0 {
            return FieldWindow {
                visible_text: String::new(),
                cursor_col: 0,
                left_overflow: !self.text.is_empty(),
                right_overflow: !self.text.is_empty(),
                gutter_width: 0,
                left_indicator: "",
                right_indicator: "",
                selection_cols: None,
            };
        }

        let viewport = self.viewport(width);
        let win_start = viewport.columns.start;
        let win_end = viewport.columns.end;
        let left_overflow = win_start > 0;
        let right_overflow = viewport.total_width > win_end;
        let has_overflow = viewport.gutter_width > 0;

        let mut visible_text = String::new();
        let mut cur_col = 0usize;
        for (_, grapheme) in self.text.grapheme_indices(true) {
            let gw = display_width(grapheme);
            let next_col = cur_col + gw;
            if next_col <= win_start {
                cur_col = next_col;
                continue;
            }
            if cur_col >= win_end {
                break;
            }
            if cur_col >= win_start && next_col <= win_end {
                visible_text.push_str(sanitize_ui_cow(grapheme).as_ref());
            } else {
                // Partially clipped wide grapheme at boundary: pad with space to preserve column grid.
                let vis_start = cur_col.max(win_start);
                let vis_end = next_col.min(win_end);
                for _ in vis_start..vis_end {
                    visible_text.push(' ');
                }
            }
            cur_col = next_col;
        }

        FieldWindow {
            visible_text,
            cursor_col: viewport.cursor_col,
            left_overflow,
            right_overflow,
            gutter_width: viewport.gutter_width,
            left_indicator: if !has_overflow {
                ""
            } else if left_overflow {
                left_sym
            } else {
                " "
            },
            right_indicator: if !has_overflow {
                ""
            } else if right_overflow {
                right_sym
            } else {
                " "
            },
            selection_cols: viewport.selection_cols,
        }
    }

    /// Places the cursor at the nearest grapheme boundary in the rendered field.
    /// `column` includes overflow gutters; a zero-width viewport has no hit target.
    pub fn move_to_column(&mut self, width: u16, column: u16, extend: bool) {
        if width == 0 {
            return;
        }
        let viewport = self.viewport(width);
        let relative = usize::from(column.saturating_sub(viewport.gutter_width))
            .min(viewport.columns.end - viewport.columns.start);
        let target = viewport.columns.start + relative;
        let mut display_column = 0;
        let mut byte = self.text.len();
        for (index, grapheme) in self.text.grapheme_indices(true) {
            let grapheme_width = display_width(grapheme);
            let next = display_column + grapheme_width;
            if target < next {
                byte = if (target - display_column) * 2 < grapheme_width {
                    index
                } else {
                    index + grapheme.len()
                };
                break;
            }
            display_column = next;
        }
        self.move_to(byte, extend);
    }

    fn viewport(&self, width: u16) -> FieldViewport {
        let sel = self.selection();
        let mut total_width = 0usize;
        let mut cursor_col_abs = 0usize;
        let mut cursor_found = self.cursor == 0;
        let mut sel_start_abs = None;
        let mut sel_end_abs = None;
        for (byte_idx, grapheme) in self.text.grapheme_indices(true) {
            if !cursor_found && byte_idx >= self.cursor {
                cursor_col_abs = total_width;
                cursor_found = true;
            }
            if let Some(ref range) = sel {
                if sel_start_abs.is_none() && byte_idx >= range.start {
                    sel_start_abs = Some(total_width);
                }
                if sel_end_abs.is_none() && byte_idx >= range.end {
                    sel_end_abs = Some(total_width);
                }
            }
            total_width += display_width(grapheme);
        }
        if !cursor_found {
            cursor_col_abs = total_width;
        }
        if let Some(ref range) = sel {
            if sel_start_abs.is_none() && range.start <= self.text.len() {
                sel_start_abs = Some(total_width);
            }
            if sel_end_abs.is_none() && range.end <= self.text.len() {
                sel_end_abs = Some(total_width);
            }
        }
        let window_start = |window_width: usize| {
            cursor_col_abs
                .saturating_sub(window_width / 2)
                .min((total_width + 1).saturating_sub(window_width))
        };
        let full_width = usize::from(width);
        let full_start = window_start(full_width);
        let has_overflow = width >= 3 && (full_start > 0 || total_width > full_start + full_width);
        let gutter = usize::from(has_overflow);
        let content_width = full_width - 2 * gutter;
        let start = window_start(content_width);
        let end = start + content_width;
        let selection_cols = match (sel_start_abs, sel_end_abs) {
            (Some(s), Some(e)) if s < e => {
                let left = s.max(start).min(end).saturating_sub(start) as u16;
                let right = e.max(start).min(end).saturating_sub(start) as u16;
                (left < right).then_some(left..right)
            }
            _ => None,
        };
        FieldViewport {
            columns: start..end,
            total_width,
            cursor_col: cursor_col_abs.saturating_sub(start).min(content_width) as u16,
            gutter_width: gutter as u16,
            selection_cols,
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        if &self.text[range.clone()] == text {
            if !range.is_empty() {
                self.cursor = range.end;
                self.anchor = None;
            }
            return;
        }
        let mut edit = Edit {
            start: range.start,
            removed: self.text[range.clone()].to_owned(),
            inserted: text.to_owned(),
            before: (self.cursor, self.anchor),
            after: (0, None),
        };
        self.text.replace_range(range, text);
        self.cursor = edit.start + text.len();
        self.anchor = None;
        self.clamp_cursor_and_anchor();
        edit.after = (self.cursor, self.anchor);
        self.revision = self.revision.saturating_add(1);

        for discarded in self.redo_stack.drain(..) {
            self.history_bytes -= discarded.payload();
        }
        let bytes = edit.payload();
        if bytes > HISTORY_BYTES {
            self.undo_stack.clear();
            self.history_bytes = 0;
            return;
        }
        while self.undo_stack.len() >= HISTORY_TRANSACTIONS
            || self.history_bytes + bytes > HISTORY_BYTES
        {
            if let Some(oldest) = self.undo_stack.pop_front() {
                self.history_bytes -= oldest.payload();
            }
        }
        self.history_bytes += bytes;
        self.undo_stack.push_back(edit);
    }

    fn clamp_cursor_and_anchor(&mut self) {
        self.cursor = snap_forward(&self.text, self.cursor);
        if let Some(anchor) = self.anchor {
            self.anchor = Some(snap_to_grapheme_boundary(
                &self.text,
                anchor.min(self.text.len()),
            ));
        }
    }
}

impl From<String> for Field {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for Field {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

fn truncate_to_max_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = 0;
    for (idx, grapheme) in s.grapheme_indices(true) {
        if idx + grapheme.len() > max_bytes {
            break;
        }
        end = idx + grapheme.len();
    }
    &s[..end]
}

fn snap_to_grapheme_boundary(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    if byte == 0 {
        return 0;
    }
    let mut prev = 0;
    for (idx, _) in text.grapheme_indices(true) {
        if idx == byte {
            return idx;
        }
        if idx > byte {
            return if byte - prev <= idx - byte { prev } else { idx };
        }
        prev = idx;
    }
    let last = text.len();
    if byte - prev <= last - byte {
        prev
    } else {
        last
    }
}

fn snap_forward(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .find(|&index| index >= byte)
        .unwrap_or(text.len())
}

fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    let valid_cursor = snap_to_grapheme_boundary(text, cursor);
    let slice = &text[..valid_cursor];
    let mut end = valid_cursor;
    for (idx, ch) in slice.char_indices().rev() {
        if ch.is_whitespace() {
            end = idx;
        } else {
            break;
        }
    }
    if end == 0 {
        return 0;
    }
    if let Some((idx, _)) = slice[..end].split_word_bound_indices().next_back() {
        snap_to_grapheme_boundary(text, idx)
    } else {
        0
    }
}

fn next_word_boundary(text: &str, cursor: usize) -> usize {
    if cursor >= text.len() {
        return text.len();
    }
    let valid_cursor = snap_to_grapheme_boundary(text, cursor);
    let slice = &text[valid_cursor..];
    let mut word_bounds = slice.split_word_bound_indices();
    let mut next_pos = if let Some((_, first_word)) = word_bounds.next() {
        first_word.len()
    } else {
        return text.len();
    };
    for (_, ch) in slice[next_pos..].char_indices() {
        if ch.is_whitespace() {
            next_pos += ch.len_utf8();
        } else {
            break;
        }
    }
    snap_to_grapheme_boundary(text, valid_cursor + next_pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_4096_bytes_cap_on_insert_and_set_text() {
        let mut f = Field::default();
        let exact = "a".repeat(MAX_FIELD_BYTES);
        assert!(f.insert_str(&exact));
        assert_eq!(f.text().len(), MAX_FIELD_BYTES);

        // One more character must be rejected atomically.
        assert!(!f.insert_char('b'));
        assert_eq!(f.text().len(), MAX_FIELD_BYTES);

        // Multi-byte emoji at boundary in set_text must truncate cleanly.
        let mut oversized = "x".repeat(MAX_FIELD_BYTES - 2);
        oversized.push('🦀'); // 4 bytes -> would exceed 4096
        f.set_text(&oversized);
        assert_eq!(f.text().len(), MAX_FIELD_BYTES - 2);
        assert_eq!(f.cursor_byte(), MAX_FIELD_BYTES - 2);
    }

    #[test]
    fn grapheme_navigation_selection_and_undo_redo() {
        let mut f = Field::new("e\u{301}b");
        assert_eq!(f.text().len(), 4);
        assert_eq!(f.cursor_byte(), 4);

        f.move_left(false);
        assert_eq!(f.cursor_byte(), 3);
        f.move_left(false);
        assert_eq!(f.cursor_byte(), 0);

        f.move_right(true);
        assert_eq!(f.selection(), Some(0..3));
        assert_eq!(f.selected(), Some("e\u{301}"));

        assert!(f.backspace());
        assert_eq!(f.text(), "b");
        assert_eq!(f.cursor_byte(), 0);

        assert!(f.undo());
        assert_eq!(f.text(), "e\u{301}b");
        assert_eq!(f.selection(), Some(0..3));

        assert!(f.redo());
        assert_eq!(f.text(), "b");
        assert!(!f.redo());

        f.move_home(false);
        assert!(f.delete());
        assert_eq!(f.text(), "");
        assert!(!f.delete());

        f.set_text("postgres:17-alpine");
        f.select_all();
        assert_eq!(f.selected(), Some("postgres:17-alpine"));
        f.clear();
        assert!(f.is_empty());
        assert!(f.undo());
        assert_eq!(f.text(), "postgres:17-alpine");
    }

    #[test]
    fn visible_window_overflow_indicators() {
        let mut f = Field::new("hello");
        let w = f.visible_window(10);
        assert_eq!(w.visible_text, "hello");
        assert_eq!(w.cursor_col, 5);
        assert!(!w.left_overflow);
        assert!(!w.right_overflow);
        assert_eq!(w.gutter_width, 0);

        f.set_text("abcdefghij");
        f.move_home(false);
        let at_start = f.visible_window(6);
        assert!(!at_start.left_overflow);
        assert!(at_start.right_overflow);
        assert_eq!(at_start.gutter_width, 1);
        assert_eq!(at_start.left_indicator, " ");
        assert_eq!(at_start.right_indicator, "›");
        assert_eq!(at_start.visible_text, "abcd");
        assert_eq!(at_start.cursor_col, 0);

        f.move_end(false);
        let at_end = f.visible_window_with_icons(6, IconMode::Ascii);
        assert!(at_end.left_overflow);
        assert!(!at_end.right_overflow);
        assert_eq!(at_end.left_indicator, "<");
        assert_eq!(at_end.right_indicator, " ");
        assert_eq!(at_end.visible_text, "hij");
        assert_eq!(at_end.cursor_col, 3);
    }

    #[test]
    fn click_columns_preserve_combining_wide_and_zwj_graphemes() {
        for (column, expected) in [
            (1, "a|e\u{301}界👩‍💻z"),
            (2, "ae\u{301}|界👩‍💻z"),
            (3, "ae\u{301}界|👩‍💻z"),
            (5, "ae\u{301}界👩‍💻|z"),
            (7, "ae\u{301}界👩‍💻z|"),
        ] {
            let mut field = Field::new("ae\u{301}界👩‍💻z");
            field.move_to_column(40, column, false);
            field.insert_str("|");
            assert_eq!(field.text(), expected);
        }
    }

    #[test]
    fn click_columns_follow_overflow_and_shift_selection() {
        let mut field = Field::new("abcdefghij");
        field.move_to_column(6, 2, false);
        field.insert_str("X");
        assert_eq!(field.text(), "abcdefghXij");
        field.set_text("alpine:old");
        field.move_to_column(30, 7, false);
        field.move_to_column(30, 10, true);
        field.insert_str("3.23");
        assert_eq!(field.text(), "alpine:3.23");
    }

    #[test]
    fn control_representation_and_clicks_share_display_columns() {
        let mut field = Field::new("a\x1bb");
        let window = field.visible_window(20);
        assert_eq!(window.visible_text, "a\\x1bb");
        assert_eq!(window.cursor_col, 6);
        field.move_to_column(20, 3, false);
        field.insert_str("X");
        assert_eq!(field.text(), "a\x1bXb");
    }

    #[test]
    fn tiny_field_clicks_do_not_split_text_or_change_an_absent_viewport() {
        let mut field = Field::new("界z");
        field.move_to_column(0, 0, false);
        assert_eq!(field.cursor_byte(), "界z".len());
        field.move_home(false);
        field.move_to_column(1, 0, false);
        field.delete();
        assert_eq!(field.text(), "z");
        field.move_end(false);
        field.move_to_column(2, 0, false);
        field.insert_str("a");
        assert_eq!(field.text(), "az");
    }
}
