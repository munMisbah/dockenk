use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;

/// Default virtual terminal scrollback capacity for a Floating PTY Bash session.
pub const DEFAULT_PTY_SCROLLBACK: usize = 2_000;

/// Single sanitized cell extracted from the isolated `vt100` virtual terminal screen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PtyCell {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

/// State of an isolated Floating PTY Bash session bound to a Docker container.
pub struct PtySessionState {
    pub container_id: String,
    pub container_name: String,
    pub shell: String,
    pub rows: u16,
    pub cols: u16,
    pub parser: vt100::Parser,
    pub minimized: bool,
    pub scrollback_offset: usize,
    pub exited: Option<String>,
}

impl PtySessionState {
    pub fn new(
        container_id: String,
        container_name: String,
        shell: String,
        rows: u16,
        cols: u16,
    ) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            container_id,
            container_name,
            shell,
            rows,
            cols,
            parser: vt100::Parser::new(rows, cols, DEFAULT_PTY_SCROLLBACK),
            minimized: false,
            scrollback_offset: 0,
            exited: None,
        }
    }

    /// Feeds raw PTY output bytes into the isolated in-memory `vt100::Parser`.
    /// Bytes never touch host stdout directly.
    pub fn process_bytes(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    /// Resizes the virtual terminal screen grid to match the Floating PTY modal viewport.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.rows = rows;
        self.cols = cols;
        self.parser.set_size(rows, cols);
        self.scrollback_offset = self.parser.screen().scrollback();
    }

    /// Scrolls up into virtual terminal history.
    pub fn scroll_up(&mut self, lines: usize) {
        let target = self.scrollback_offset.saturating_add(lines);
        self.parser.set_scrollback(target);
        self.scrollback_offset = self.parser.screen().scrollback();
    }

    /// Scrolls down toward the live bottom viewport.
    pub fn scroll_down(&mut self, lines: usize) {
        let target = self.scrollback_offset.saturating_sub(lines);
        self.parser.set_scrollback(target);
        self.scrollback_offset = self.parser.screen().scrollback();
    }

    /// Returns the viewport to the live bottom screen (`scrollback = 0`).
    pub fn reset_scrollback(&mut self) {
        self.parser.set_scrollback(0);
        self.scrollback_offset = 0;
    }

    /// Returns the active cursor position `(row, col)` within `(0..rows, 0..cols)` if visible.
    pub fn cursor_pos(&self) -> Option<(u16, u16)> {
        if self.scrollback_offset > 0 || self.exited.is_some() {
            return None;
        }
        let screen = self.parser.screen();
        if screen.hide_cursor() {
            return None;
        }
        let (r, c) = screen.cursor_position();
        Some((
            r.min(self.rows.saturating_sub(1)),
            c.min(self.cols.saturating_sub(1)),
        ))
    }

    /// Safely extracts a single rendered [`PtyCell`] from the virtual screen, stripping any
    /// residual control characters so host terminal state remains completely isolated.
    pub fn cell_at(&self, row: u16, col: u16) -> Option<PtyCell> {
        let cell = self.parser.screen().cell(row, col)?;
        if cell.is_wide_continuation() {
            return None;
        }
        let raw_text = cell.contents();
        let text: String = raw_text.chars().filter(|c| !c.is_control()).collect();
        Some(PtyCell {
            text,
            fg: map_vt100_color(cell.fgcolor()),
            bg: map_vt100_color(cell.bgcolor()),
            bold: cell.bold(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        })
    }
}

/// Converts a `vt100::Color` into a `ratatui::style::Color`.
pub fn map_vt100_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(idx) => Color::Indexed(idx),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn xterm_modifier_code(mods: KeyModifiers) -> u8 {
    let mut code = 1u8;
    if mods.contains(KeyModifiers::SHIFT) {
        code += 1;
    }
    if mods.contains(KeyModifiers::ALT) {
        code += 2;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        code += 4;
    }
    code
}

fn encode_csi_cursor(letter: u8, mods: KeyModifiers) -> Vec<u8> {
    let m = xterm_modifier_code(mods);
    if m == 1 {
        vec![0x1b, b'[', letter]
    } else {
        format!("\x1b[1;{m}{}", letter as char).into_bytes()
    }
}

fn encode_csi_tilde(num: u8, mods: KeyModifiers) -> Vec<u8> {
    let m = xterm_modifier_code(mods);
    if m == 1 {
        format!("\x1b[{num}~").into_bytes()
    } else {
        format!("\x1b[{num};{m}~").into_bytes()
    }
}

/// Encodes a `crossterm::event::KeyEvent` into xterm-compatible bytes for container PTY stdin.
pub fn encode_key_event(key: KeyEvent) -> Vec<u8> {
    let mods = key.modifiers;
    match key.code {
        KeyCode::Enter => {
            if mods.contains(KeyModifiers::ALT) {
                vec![0x1b, b'\r']
            } else {
                vec![b'\r']
            }
        }
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => {
            if mods.contains(KeyModifiers::ALT) {
                vec![0x1b, 0x7f]
            } else if mods.contains(KeyModifiers::CONTROL) {
                vec![0x08]
            } else {
                vec![0x7f]
            }
        }
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => encode_csi_cursor(b'A', mods),
        KeyCode::Down => encode_csi_cursor(b'B', mods),
        KeyCode::Right => encode_csi_cursor(b'C', mods),
        KeyCode::Left => encode_csi_cursor(b'D', mods),
        KeyCode::Home => encode_csi_cursor(b'H', mods),
        KeyCode::End => encode_csi_cursor(b'F', mods),
        KeyCode::Insert => encode_csi_tilde(2, mods),
        KeyCode::Delete => encode_csi_tilde(3, mods),
        KeyCode::PageUp => encode_csi_tilde(5, mods),
        KeyCode::PageDown => encode_csi_tilde(6, mods),
        KeyCode::F(n) => match n {
            1 => b"\x1bOP".to_vec(),
            2 => b"\x1bOQ".to_vec(),
            3 => b"\x1bOR".to_vec(),
            4 => b"\x1bOS".to_vec(),
            5 => encode_csi_tilde(15, mods),
            6 => encode_csi_tilde(17, mods),
            7 => encode_csi_tilde(18, mods),
            8 => encode_csi_tilde(19, mods),
            9 => encode_csi_tilde(20, mods),
            10 => encode_csi_tilde(21, mods),
            11 => encode_csi_tilde(23, mods),
            12 => encode_csi_tilde(24, mods),
            _ => Vec::new(),
        },
        KeyCode::Char(c) => {
            if mods.contains(KeyModifiers::CONTROL) {
                let ctrl_byte = match c {
                    'a'..='z' => Some((c as u8) - b'a' + 1),
                    'A'..='Z' => Some((c as u8) - b'A' + 1),
                    ' ' | '@' | '2' => Some(0x00),
                    '[' | '3' => Some(0x1b),
                    '\\' | '4' => Some(0x1c),
                    ']' | '5' => Some(0x1d),
                    '^' | '6' => Some(0x1e),
                    '_' | '7' | '/' => Some(0x1f),
                    '?' | '8' => Some(0x7f),
                    _ => None,
                };
                if let Some(byte) = ctrl_byte {
                    if mods.contains(KeyModifiers::ALT) {
                        vec![0x1b, byte]
                    } else {
                        vec![byte]
                    }
                } else {
                    Vec::new()
                }
            } else if mods.contains(KeyModifiers::ALT) {
                let mut out = Vec::with_capacity(1 + c.len_utf8());
                out.push(0x1b);
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                out
            } else {
                let mut buf = [0u8; 4];
                c.encode_utf8(&mut buf).as_bytes().to_vec()
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vt100_isolates_cursor_clear_and_osc_sequences() {
        let mut pty = PtySessionState::new(
            "abc123".to_string(),
            "api-gateway".to_string(),
            "/bin/bash".to_string(),
            10,
            40,
        );

        // Emit OSC 52 clipboard hijack, OSC 0 window title, clear screen, out-of-bounds cursor move,
        // and colored text.
        pty.process_bytes(b"\x1b]52;c;SGVsbG8=\x07");
        pty.process_bytes(b"\x1b]0;Hijacked Title\x07");
        pty.process_bytes(b"\x1b[2J\x1b[999;999H");
        let (row, col) = pty.cursor_pos().expect("cursor should be visible");
        assert!(row < 10 && col < 40);

        pty.process_bytes(b"\x1b[1;1H\x1b[1;31mroot@app#\x1b[0m ls");
        let cell0 = pty.cell_at(0, 0).expect("cell (0,0) exists");
        assert_eq!(cell0.text, "r");
        assert!(cell0.bold);
        assert_eq!(cell0.fg, Color::Indexed(1));

        // Verify OSC payload never leaked onto any virtual screen cell.
        let full_text = pty.parser.screen().contents();
        assert!(full_text.contains("root@app# ls"));
        assert!(!full_text.contains("SGVsbG8"));
        assert!(!full_text.contains("Hijacked Title"));
    }

    #[test]
    fn vt100_scrollback_and_resize_behavior() {
        let mut pty = PtySessionState::new(
            "abc123".to_string(),
            "worker".to_string(),
            "/bin/sh".to_string(),
            4,
            20,
        );

        for i in 0..12 {
            pty.process_bytes(format!("line-{i}\r\n").as_bytes());
        }

        assert!(pty.cursor_pos().is_some());
        pty.scroll_up(3);
        assert_eq!(pty.scrollback_offset, 3);
        assert!(pty.cursor_pos().is_none());

        pty.scroll_down(2);
        assert_eq!(pty.scrollback_offset, 1);

        pty.reset_scrollback();
        assert_eq!(pty.scrollback_offset, 0);
        assert!(pty.cursor_pos().is_some());

        pty.resize(8, 50);
        assert_eq!(pty.rows, 8);
        assert_eq!(pty.cols, 50);
    }

    #[test]
    fn encode_key_event_handles_control_arrows_and_utf8() {
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            vec![0x03]
        );
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
            vec![0x04]
        );
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            vec![b'\r']
        );
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)),
            b"\x1b[A".to_vec()
        );
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT)),
            b"\x1bb".to_vec()
        );
        assert_eq!(
            encode_key_event(KeyEvent::new(KeyCode::Char('é'), KeyModifiers::NONE)),
            "é".as_bytes().to_vec()
        );
    }
}
