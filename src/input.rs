//! Bounded streaming terminal input decoder.
//!
//! Replaces crossterm's background event reader thread with a bounded, single-threaded
//! ingress parser on Linux using `rustix::event::poll` and bounded reads (<= 4096 bytes).
//!
//! # Supported Protocols
//! - Standard ASCII and C0 control characters (`Ctrl+A`..`Ctrl+Z`, Backspace, Tab, Enter, Esc).
//! - Multi-byte UTF-8 grapheme/code point input.
//! - Standard ANSI / xterm CSI escape sequences (arrows, Home/End/PgUp/PgDn/Ins/Del, BackTab,
//!   F1..F12, and `modifyOtherKeys` `CSI 27 ; mod ; cp ~`).
//! - SGR 1006 mouse protocol (Down, Up, Drag, Moved, 4-direction scroll wheel, modifiers).
//! - Bracketed paste mode (`\x1b[200~` .. `\x1b[201~`) bounded at 1 MiB valid UTF-8.
//! - Control-string idle warning (`PendingEscape` / `ResumedEscape`) for `Ctrl+G` recovery.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use rustix::event::{PollFd, PollFlags, Timespec, poll as rustix_poll};
use rustix::io::{Errno, read as rustix_read};
use rustix::stdio::stdin;

/// Maximum payload size for bracketed paste (1 MiB).
pub const MAX_PASTE_BYTES: usize = 1024 * 1024;

/// Maximum length of a CSI sequence before treating it as overlong and discarding.
const MAX_CSI_BYTES: usize = 64;

/// Maximum bytes read from stdin in a single non-blocking ingress call.
const MAX_READ_BYTES: usize = 4096;

/// Bracketed paste terminator: `\x1b[201~` (6 bytes).
const PASTE_END_DELIMITER: &[u8; 6] = b"\x1b[201~";

/// High-level event produced by bounded terminal input decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    /// Decoded keyboard event.
    Key(KeyEvent),
    /// Decoded SGR 1006 mouse event.
    Mouse(MouseEvent),
    /// Validated UTF-8 bracketed paste payload (<= 1 MiB).
    Paste(String),
    /// Bracketed paste exceeded 1 MiB or contained invalid UTF-8.
    PasteRejected,
    /// An unfinished control string (OSC/DCS/PM/APC/SOS) or bare SS3 prefix is holding
    /// input past the idle threshold; emitted once per trapped episode.
    PendingEscape,
    /// The decoder finished draining the stalled control string or SS3 prefix.
    /// Emitted only when `PendingEscape` was announced first.
    ResumedEscape,
}

/// Polls `stdin` for readable data, hangup, or error within `timeout_ms` milliseconds.
///
/// Negative values wait without timeout; `EINTR` returns `Ok(false)`.
pub fn poll_stdin(timeout_ms: i32) -> io::Result<bool> {
    let stdin_fd = stdin();
    let mut poll_fds = [PollFd::new(
        &stdin_fd,
        PollFlags::IN | PollFlags::HUP | PollFlags::ERR,
    )];

    let timespec = if timeout_ms < 0 {
        None
    } else {
        let ms = timeout_ms as u64;
        Some(Timespec {
            tv_sec: (ms / 1000) as i64,
            tv_nsec: ((ms % 1000) * 1_000_000) as i64,
        })
    };

    match rustix_poll(&mut poll_fds, timespec.as_ref()) {
        Err(Errno::INTR) => Ok(false),
        Err(err) => Err(io::Error::from(err)),
        Ok(0) => Ok(false),
        Ok(_) => Ok(true),
    }
}

/// Single-threaded bounded streaming terminal input decoder.
#[derive(Debug)]
pub struct InputDecoder {
    buffer: Vec<u8>,
    cursor: usize,
    in_paste: bool,
    paste_payload: Vec<u8>,
    paste_delim_matched: usize,
    paste_rejected: bool,
    discarding_overlong_csi: bool,
    discarding_string: bool,
    string_escape: bool,
    pending_announced: bool,
    read_buf: [u8; MAX_READ_BYTES],
    last_read: Instant,
}

impl InputDecoder {
    /// Creates a new streaming input decoder.
    pub fn new() -> Self {
        Self {
            buffer: Vec::with_capacity(MAX_READ_BYTES),
            cursor: 0,
            in_paste: false,
            paste_payload: Vec::new(),
            paste_delim_matched: 0,
            paste_rejected: false,
            discarding_overlong_csi: false,
            discarding_string: false,
            string_escape: false,
            pending_announced: false,
            read_buf: [0u8; MAX_READ_BYTES],
            last_read: Instant::now(),
        }
    }

    /// Ingests raw bytes into the decoder buffer.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.cursor > 0 {
            self.buffer.drain(..self.cursor);
            self.cursor = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// Performs at most one bounded read (up to 4096 bytes) from `stdin` and feeds it
    /// into the decoder. Returns `Err(UnexpectedEof)` on EOF.
    pub fn read_stdin(&mut self) -> io::Result<usize> {
        let stdin_fd = stdin();
        match rustix_read(&stdin_fd, &mut self.read_buf) {
            Ok(0) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "stdin reached EOF",
            )),
            Ok(n) => {
                self.last_read = Instant::now();
                let chunk = self.read_buf[..n].to_vec();
                self.feed(&chunk);
                Ok(n)
            }
            Err(Errno::INTR) | Err(Errno::AGAIN) => Ok(0),
            Err(err) => Err(io::Error::from(err)),
        }
    }

    /// Polls `stdin` for up to `timeout` and returns the next decoded event, if any.
    ///
    /// Flushes a lone `ESC` or announces `InputEvent::PendingEscape` after an idle gap.
    pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<InputEvent>> {
        if let Some(event) = self.next_event() {
            return Ok(Some(event));
        }

        let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        if !poll_stdin(timeout_ms)? {
            return Ok(self.flush_idle(Duration::from_millis(30)));
        }

        let read_bytes = self.read_stdin()?;
        if read_bytes == 0 {
            return Ok(None);
        }
        Ok(self.next_event())
    }

    /// Flushes idle-held escape sequences only if `idle_after` has elapsed since the last read.
    pub fn flush_idle(&mut self, idle_after: Duration) -> Option<InputEvent> {
        if self.last_read.elapsed() >= idle_after {
            self.flush_escape()
        } else {
            None
        }
    }

    /// Flushes idle-held input: a lone `ESC`, or an announced-once `PendingEscape` for a
    /// control string / bare SS3 prefix that is still swallowing bytes.
    pub fn flush_escape(&mut self) -> Option<InputEvent> {
        if self.in_paste {
            return None;
        }
        if self.discarding_string {
            return self.announce_pending();
        }
        if self.cursor < self.buffer.len() {
            let remaining = &self.buffer[self.cursor..];
            if remaining == [0x1B] && !self.discarding_overlong_csi {
                self.buffer.clear();
                self.cursor = 0;
                return Some(InputEvent::Key(KeyEvent::new(
                    KeyCode::Esc,
                    KeyModifiers::NONE,
                )));
            }
            if remaining == b"\x1bO" {
                return self.announce_pending();
            }
        }
        None
    }

    fn announce_pending(&mut self) -> Option<InputEvent> {
        if self.pending_announced {
            return None;
        }
        self.pending_announced = true;
        Some(InputEvent::PendingEscape)
    }

    fn holds_input(&self) -> bool {
        if self.discarding_string {
            return true;
        }
        self.buffer.get(self.cursor..) == Some(&b"\x1bO"[..])
    }

    /// Parses and returns the next available event from the buffered input bytes.
    pub fn next_event(&mut self) -> Option<InputEvent> {
        loop {
            if self.pending_announced && !self.holds_input() {
                self.pending_announced = false;
                return Some(InputEvent::ResumedEscape);
            }
            if self.discarding_string {
                while self.cursor < self.buffer.len() {
                    let byte = self.buffer[self.cursor];
                    self.cursor += 1;
                    if byte == 0x07 || (self.string_escape && byte == b'\\') {
                        self.discarding_string = false;
                        self.string_escape = false;
                        break;
                    }
                    self.string_escape = byte == 0x1B;
                }
                if self.discarding_string {
                    self.buffer.clear();
                    self.cursor = 0;
                    return None;
                }
                continue;
            }
            if self.discarding_overlong_csi {
                while self.cursor < self.buffer.len() {
                    let b = self.buffer[self.cursor];
                    self.cursor += 1;
                    if b == 0x1B {
                        self.cursor -= 1;
                        self.discarding_overlong_csi = false;
                        break;
                    }
                    if (0x40..=0x7E).contains(&b) {
                        self.discarding_overlong_csi = false;
                        break;
                    }
                }
                if self.discarding_overlong_csi {
                    self.buffer.clear();
                    self.cursor = 0;
                    return None;
                }
            }

            if self.in_paste {
                if let Some(event) = self.process_paste_bytes() {
                    return Some(event);
                }
                if self.cursor >= self.buffer.len() {
                    self.buffer.clear();
                    self.cursor = 0;
                    return None;
                }
            } else {
                if self.cursor >= self.buffer.len() {
                    self.buffer.clear();
                    self.cursor = 0;
                    return None;
                }

                let b = self.buffer[self.cursor];

                // 1. Escape sequences
                if b == 0x1B {
                    match self.process_escape_sequence() {
                        EscapeParseResult::Event(event) => return Some(event),
                        EscapeParseResult::Incomplete => return None,
                        EscapeParseResult::EnterPaste => {
                            self.in_paste = true;
                            self.paste_payload.clear();
                            self.paste_delim_matched = 0;
                            self.paste_rejected = false;
                            continue;
                        }
                        EscapeParseResult::Discarded => continue,
                    }
                }

                // 2. Control characters (ASCII 0x00..=0x1F and 0x7F)
                if b == 0x7F || b == 0x08 {
                    self.cursor += 1;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Backspace,
                        KeyModifiers::NONE,
                    )));
                }

                if b == 0x09 {
                    self.cursor += 1;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Tab,
                        KeyModifiers::NONE,
                    )));
                }

                if b == 0x0A || b == 0x0D {
                    self.cursor += 1;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Enter,
                        KeyModifiers::NONE,
                    )));
                }

                if b == 0x00 {
                    self.cursor += 1;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(' '),
                        KeyModifiers::CONTROL,
                    )));
                }

                if (0x01..=0x1A).contains(&b) {
                    self.cursor += 1;
                    let ch = (b'a' + (b - 1)) as char;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(ch),
                        KeyModifiers::CONTROL,
                    )));
                }

                if (0x1C..=0x1F).contains(&b) {
                    self.cursor += 1;
                    let ch = match b {
                        0x1C => '\\',
                        0x1D => ']',
                        0x1E => '^',
                        0x1F => '_',
                        _ => unreachable!(),
                    };
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(ch),
                        KeyModifiers::CONTROL,
                    )));
                }

                // 3. Printable ASCII characters (0x20..=0x7E)
                if (0x20..=0x7E).contains(&b) {
                    self.cursor += 1;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(b as char),
                        KeyModifiers::NONE,
                    )));
                }

                // 4. Multi-byte UTF-8 sequences (0x80..=0xFF)
                let need = match b {
                    0xC2..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF4 => 4,
                    _ => {
                        self.cursor += 1;
                        continue;
                    }
                };

                let available = need.min(self.buffer.len() - self.cursor);
                if let Err(error) =
                    std::str::from_utf8(&self.buffer[self.cursor..self.cursor + available])
                    && error.error_len().is_some()
                {
                    self.cursor += 1;
                    continue;
                }
                if self.cursor + need > self.buffer.len() {
                    return None;
                }

                let slice = &self.buffer[self.cursor..self.cursor + need];
                match std::str::from_utf8(slice) {
                    Ok(s) => {
                        let ch = s.chars().next().expect("non-empty valid UTF-8");
                        self.cursor += need;
                        return Some(InputEvent::Key(KeyEvent::new(
                            KeyCode::Char(ch),
                            KeyModifiers::NONE,
                        )));
                    }
                    Err(_) => {
                        self.cursor += 1;
                        continue;
                    }
                }
            }
        }
    }

    fn process_paste_bytes(&mut self) -> Option<InputEvent> {
        while self.cursor < self.buffer.len() {
            let b = self.buffer[self.cursor];
            self.cursor += 1;

            if b == PASTE_END_DELIMITER[self.paste_delim_matched] {
                self.paste_delim_matched += 1;
                if self.paste_delim_matched == PASTE_END_DELIMITER.len() {
                    self.in_paste = false;
                    self.paste_delim_matched = 0;

                    if self.paste_rejected {
                        self.paste_payload.clear();
                        self.paste_payload.shrink_to_fit();
                        self.paste_rejected = false;
                        return Some(InputEvent::PasteRejected);
                    }

                    let payload = std::mem::take(&mut self.paste_payload);
                    self.paste_rejected = false;

                    return match String::from_utf8(payload) {
                        Ok(text) => Some(InputEvent::Paste(text)),
                        Err(_) => Some(InputEvent::PasteRejected),
                    };
                }
            } else {
                let candidate_prefix = &PASTE_END_DELIMITER[..self.paste_delim_matched];
                if !self.paste_rejected {
                    if self.paste_payload.len() + candidate_prefix.len() > MAX_PASTE_BYTES {
                        self.paste_rejected = true;
                        self.paste_payload.clear();
                        self.paste_payload.shrink_to_fit();
                    } else {
                        self.paste_payload.extend_from_slice(candidate_prefix);
                    }
                }

                if b == 0x1B {
                    self.paste_delim_matched = 1;
                } else {
                    self.paste_delim_matched = 0;
                    if !self.paste_rejected {
                        if self.paste_payload.len() + 1 > MAX_PASTE_BYTES {
                            self.paste_rejected = true;
                            self.paste_payload.clear();
                            self.paste_payload.shrink_to_fit();
                        } else {
                            self.paste_payload.push(b);
                        }
                    }
                }
            }
        }
        None
    }

    fn process_escape_sequence(&mut self) -> EscapeParseResult {
        if self.cursor + 1 >= self.buffer.len() {
            return EscapeParseResult::Incomplete;
        }

        let b2 = self.buffer[self.cursor + 1];
        if matches!(b2, b']' | b'P' | b'^' | b'_' | b'X') {
            self.cursor += 2;
            self.discarding_string = true;
            self.string_escape = false;
            return EscapeParseResult::Discarded;
        }

        if b2 == b'[' {
            let start = self.cursor;
            let mut final_idx = None;

            for i in (start + 2)..self.buffer.len() {
                let len = i - start + 1;
                if len > MAX_CSI_BYTES {
                    self.discarding_overlong_csi = true;
                    self.cursor = i;
                    return EscapeParseResult::Discarded;
                }
                let c = self.buffer[i];
                if c == 0x1B {
                    self.cursor = i;
                    return EscapeParseResult::Discarded;
                }
                if i == start + 2 && c == b'[' {
                    continue;
                }
                if (0x40..=0x7E).contains(&c) {
                    final_idx = Some(i);
                    break;
                }
            }

            let Some(end_idx) = final_idx else {
                if self.buffer.len() - start >= MAX_CSI_BYTES {
                    self.discarding_overlong_csi = true;
                    self.cursor = self.buffer.len();
                    return EscapeParseResult::Discarded;
                }
                return EscapeParseResult::Incomplete;
            };

            let csi_bytes = &self.buffer[start..=end_idx];
            self.cursor = end_idx + 1;

            if let Some(res) = parse_csi(csi_bytes) {
                res
            } else {
                EscapeParseResult::Discarded
            }
        } else if b2 == b'O' {
            if self.cursor + 2 >= self.buffer.len() {
                return EscapeParseResult::Incomplete;
            }
            let c = self.buffer[self.cursor + 2];
            if c == 0x1B {
                self.cursor += 2;
                return EscapeParseResult::Discarded;
            }
            self.cursor += 3;
            if let Some(event) = parse_ss3(c) {
                EscapeParseResult::Event(event)
            } else {
                EscapeParseResult::Discarded
            }
        } else if b2 == 0x1B {
            self.cursor += 1;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Esc,
                KeyModifiers::NONE,
            )))
        } else if (0x20..=0x7E).contains(&b2) {
            self.cursor += 2;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Char(b2 as char),
                KeyModifiers::ALT,
            )))
        } else if b2 == 0x7F || b2 == 0x08 {
            self.cursor += 2;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::ALT,
            )))
        } else if b2 == 0x0A || b2 == 0x0D {
            self.cursor += 2;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::ALT,
            )))
        } else if b2 == 0x09 {
            self.cursor += 2;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Tab,
                KeyModifiers::ALT,
            )))
        } else if (0x01..=0x1A).contains(&b2) {
            self.cursor += 2;
            let ch = (b'a' + (b2 - 1)) as char;
            EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::Char(ch),
                KeyModifiers::ALT | KeyModifiers::CONTROL,
            )))
        } else {
            self.cursor += 2;
            EscapeParseResult::Discarded
        }
    }
}

impl Default for InputDecoder {
    fn default() -> Self {
        Self::new()
    }
}

enum EscapeParseResult {
    Event(InputEvent),
    Incomplete,
    EnterPaste,
    Discarded,
}

fn parse_csi(csi_bytes: &[u8]) -> Option<EscapeParseResult> {
    if csi_bytes.len() < 3 {
        return None;
    }

    let final_byte = csi_bytes[csi_bytes.len() - 1];
    let body = &csi_bytes[2..csi_bytes.len() - 1];

    if body.starts_with(b"<") {
        return parse_sgr_mouse(body, final_byte)
            .map(|ev| EscapeParseResult::Event(InputEvent::Mouse(ev)));
    }

    if final_byte == b'~' && body == b"200" {
        return Some(EscapeParseResult::EnterPaste);
    }
    if final_byte == b'~' && body == b"201" {
        return Some(EscapeParseResult::Discarded);
    }

    if body == b"[" {
        let key_code = match final_byte {
            b'A' => KeyCode::F(1),
            b'B' => KeyCode::F(2),
            b'C' => KeyCode::F(3),
            b'D' => KeyCode::F(4),
            b'E' => KeyCode::F(5),
            _ => return None,
        };
        return Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
            key_code,
            KeyModifiers::NONE,
        ))));
    }

    if final_byte == b'Z' && body.is_empty() {
        return Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
            KeyCode::BackTab,
            KeyModifiers::SHIFT,
        ))));
    }

    let (params, count) = parse_csi_params_stack(body)?;

    match final_byte {
        b'A' | b'B' | b'C' | b'D' | b'H' | b'F' => {
            let code = match final_byte {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                _ => unreachable!(),
            };
            let modifiers = if count >= 2 {
                modifier_from_param(params[1])
            } else if count == 1 && params[0] > 1 {
                modifier_from_param(params[0])
            } else {
                KeyModifiers::NONE
            };
            return Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                code, modifiers,
            ))));
        }
        b'P' | b'Q' | b'R' | b'S' if count >= 1 => {
            let f_num = match final_byte {
                b'P' => 1,
                b'Q' => 2,
                b'R' => 3,
                b'S' => 4,
                _ => unreachable!(),
            };
            let modifiers = if count >= 2 {
                modifier_from_param(params[1])
            } else {
                KeyModifiers::NONE
            };
            return Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                KeyCode::F(f_num),
                modifiers,
            ))));
        }
        b'~' => {
            if count == 0 {
                return None;
            }
            let code_num = params[0];
            if code_num == 27 {
                return parse_modify_other_keys(&params, count);
            }

            let modifiers = if count >= 2 {
                modifier_from_param(params[1])
            } else {
                KeyModifiers::NONE
            };
            let key_code = match code_num {
                1 => KeyCode::Home,
                2 => KeyCode::Insert,
                3 => KeyCode::Delete,
                4 => KeyCode::End,
                5 => KeyCode::PageUp,
                6 => KeyCode::PageDown,
                7 => KeyCode::Home,
                8 => KeyCode::End,
                11..=15 => KeyCode::F((code_num - 10) as u8),
                17..=21 => KeyCode::F((code_num - 11) as u8),
                23..=24 => KeyCode::F((code_num - 12) as u8),
                _ => return None,
            };
            return Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
                key_code, modifiers,
            ))));
        }
        _ => {}
    }

    None
}

fn parse_ss3(c: u8) -> Option<InputEvent> {
    let code = match c {
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'M' => KeyCode::Enter,
        _ => return None,
    };
    Some(InputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn parse_sgr_mouse(body: &[u8], final_byte: u8) -> Option<MouseEvent> {
    if !body.starts_with(b"<") || (final_byte != b'M' && final_byte != b'm') {
        return None;
    }
    let inner = &body[1..];
    let (params, count) = parse_csi_params_stack(inner)?;
    if count != 3 {
        return None;
    }

    let cb = params[0];
    let cx = params[1];
    let cy = params[2];

    if cx == 0 || cy == 0 || cx > u16::MAX as u32 || cy > u16::MAX as u32 {
        return None;
    }
    let column = (cx - 1) as u16;
    let row = (cy - 1) as u16;

    let mut modifiers = KeyModifiers::empty();
    if cb & 4 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if cb & 8 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if cb & 16 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }

    let kind = if cb & 64 != 0 {
        match cb & 3 {
            0 => MouseEventKind::ScrollUp,
            1 => MouseEventKind::ScrollDown,
            2 => MouseEventKind::ScrollLeft,
            3 => MouseEventKind::ScrollRight,
            _ => return None,
        }
    } else if cb & 32 != 0 {
        match cb & 3 {
            0 => MouseEventKind::Drag(MouseButton::Left),
            1 => MouseEventKind::Drag(MouseButton::Middle),
            2 => MouseEventKind::Drag(MouseButton::Right),
            3 => MouseEventKind::Moved,
            _ => return None,
        }
    } else if final_byte == b'm' {
        match cb & 3 {
            0 => MouseEventKind::Up(MouseButton::Left),
            1 => MouseEventKind::Up(MouseButton::Middle),
            2 => MouseEventKind::Up(MouseButton::Right),
            _ => return None,
        }
    } else if final_byte == b'M' {
        match cb & 3 {
            0 => MouseEventKind::Down(MouseButton::Left),
            1 => MouseEventKind::Down(MouseButton::Middle),
            2 => MouseEventKind::Down(MouseButton::Right),
            _ => return None,
        }
    } else {
        return None;
    };

    Some(MouseEvent {
        kind,
        column,
        row,
        modifiers,
    })
}

fn parse_csi_params_stack(body: &[u8]) -> Option<([u32; 4], usize)> {
    if body.is_empty() {
        return Some(([0; 4], 0));
    }
    let mut params = [0u32; 4];
    let mut count = 0;
    let mut current: u32 = 0;
    let mut has_digit = false;

    for &b in body {
        if b.is_ascii_digit() {
            has_digit = true;
            current = current.checked_mul(10)?.checked_add((b - b'0') as u32)?;
        } else if b == b';' {
            if count >= 4 {
                return None;
            }
            params[count] = current;
            count += 1;
            current = 0;
            has_digit = false;
        } else {
            return None;
        }
    }

    if has_digit || count > 0 {
        if count >= 4 {
            return None;
        }
        params[count] = current;
        count += 1;
    }

    Some((params, count))
}

fn modifier_from_param(param: u32) -> KeyModifiers {
    let mut mods = KeyModifiers::empty();
    let val = param.saturating_sub(1);
    if val & 1 != 0 {
        mods |= KeyModifiers::SHIFT;
    }
    if val & 2 != 0 {
        mods |= KeyModifiers::ALT;
    }
    if val & 4 != 0 {
        mods |= KeyModifiers::CONTROL;
    }
    mods
}

fn parse_modify_other_keys(params: &[u32; 4], count: usize) -> Option<EscapeParseResult> {
    if count != 3 {
        return None;
    }

    let modifier = params[1];
    if !(1..=8).contains(&modifier) {
        return None;
    }

    let key_code = match params[2] {
        8 | 127 => KeyCode::Backspace,
        9 => KeyCode::Tab,
        13 => KeyCode::Enter,
        27 => KeyCode::Esc,
        codepoint => {
            let ch = char::from_u32(codepoint)?;
            if ch.is_control() {
                return None;
            }
            KeyCode::Char(ch)
        }
    };

    Some(EscapeParseResult::Event(InputEvent::Key(KeyEvent::new(
        key_code,
        modifier_from_param(modifier),
    ))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Option<InputEvent> {
        Some(InputEvent::Key(KeyEvent::new(code, modifiers)))
    }

    #[test]
    fn ascii_and_c0_keys() {
        let mut dec = InputDecoder::new();
        dec.feed(b"aZ 1\x7F\x08\t\r\n");

        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('a'), KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('Z'), KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char(' '), KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('1'), KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Backspace, KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Backspace, KeyModifiers::NONE)
        );
        assert_eq!(dec.next_event(), key(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(dec.next_event(), key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(dec.next_event(), key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(dec.next_event(), None);
    }

    #[test]
    fn ctrl_keys_and_alt_combos() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x01\x07\x11\x00\x1bp");

        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('a'), KeyModifiers::CONTROL)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('g'), KeyModifiers::CONTROL)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('q'), KeyModifiers::CONTROL)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char(' '), KeyModifiers::CONTROL)
        );
        assert_eq!(dec.next_event(), key(KeyCode::Char('p'), KeyModifiers::ALT));
        assert_eq!(dec.next_event(), None);
    }

    #[test]
    fn standard_and_modified_arrows_and_modify_other_keys() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b[A\x1b[1;2C\x1b[1;5D\x1b[Z\x1b[27;5;127~");

        assert_eq!(dec.next_event(), key(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(dec.next_event(), key(KeyCode::Right, KeyModifiers::SHIFT));
        assert_eq!(dec.next_event(), key(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(dec.next_event(), key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Backspace, KeyModifiers::CONTROL)
        );
        assert_eq!(dec.next_event(), None);
    }

    #[test]
    fn fragmented_csi_and_utf8() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b");
        assert_eq!(dec.next_event(), None);
        dec.feed(b"[1;5C\xE2\x82");
        assert_eq!(dec.next_event(), key(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(dec.next_event(), None);
        dec.feed(b"\xAC");
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('€'), KeyModifiers::NONE)
        );
    }

    #[test]
    fn overlong_csi_over_64_bytes_is_discarded() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b[");
        dec.feed(&vec![b'9'; 70]);
        dec.feed(b"~ok");
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('o'), KeyModifiers::NONE)
        );
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('k'), KeyModifiers::NONE)
        );
        assert_eq!(dec.next_event(), None);
    }

    #[test]
    fn bracketed_paste_and_1mib_overflow_protection() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b[200~hello \x11 paste\x1b[201~");
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Paste("hello \x11 paste".into()))
        );
        assert_eq!(dec.next_event(), None);

        // Over 1 MiB must be rejected atomically and drain until end delimiter.
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b[200~");
        dec.feed(&vec![b'A'; MAX_PASTE_BYTES + 128]);
        dec.feed(b"\x11\x1b[201~\x11");
        assert_eq!(dec.next_event(), Some(InputEvent::PasteRejected));
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('q'), KeyModifiers::CONTROL)
        );
        assert_eq!(dec.next_event(), None);

        // Invalid UTF-8 paste is rejected.
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b[200~bad\xFF\xFE\x1b[201~");
        assert_eq!(dec.next_event(), Some(InputEvent::PasteRejected));
    }

    #[test]
    fn sgr_mouse_all_kinds_and_bounds() {
        let mut dec = InputDecoder::new();
        dec.feed(
            b"\x1b[<0;11;21M\x1b[<0;11;21m\x1b[<36;15;25M\x1b[<35;5;5M\
              \x1b[<64;1;1M\x1b[<65;1;1M\x1b[<66;1;1M\x1b[<67;1;1M",
        );

        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 10,
                row: 20,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 10,
                row: 20,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 14,
                row: 24,
                modifiers: KeyModifiers::SHIFT,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 4,
                row: 4,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollLeft,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }))
        );
        assert_eq!(
            dec.next_event(),
            Some(InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollRight,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            }))
        );

        // Overflowing or 0 coordinates are ignored.
        dec.feed(b"\x1b[<0;70000;1M\x1b[<0;0;10M");
        assert_eq!(dec.next_event(), None);
    }

    #[test]
    fn pending_and_resumed_escape_with_ctrl_g_recovery() {
        let mut dec = InputDecoder::new();
        dec.feed(b"\x1b]0;title\x11");
        assert_eq!(dec.next_event(), None);
        assert_eq!(dec.flush_escape(), Some(InputEvent::PendingEscape));
        assert_eq!(dec.flush_escape(), None);

        // Ctrl+G (0x07 = BEL) terminates the trapped OSC string and resumes cleanly.
        dec.feed(b"\x07");
        assert_eq!(dec.next_event(), Some(InputEvent::ResumedEscape));
        assert_eq!(dec.next_event(), None);

        // Next Ctrl+G works normally.
        dec.feed(b"\x07");
        assert_eq!(
            dec.next_event(),
            key(KeyCode::Char('g'), KeyModifiers::CONTROL)
        );
    }
}
