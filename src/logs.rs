use std::borrow::Cow;
use std::collections::VecDeque;

/// Maximum number of sanitized log lines kept per active container buffer.
pub const MAX_LOG_LINES: usize = 10_000;

/// Maximum total byte payload kept in a single container log ring buffer (8 MiB).
pub const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;

/// Maximum byte length of a single sanitized log line before truncation (16 KiB).
pub const MAX_SINGLE_LINE_BYTES: usize = 16 * 1024;

pub(crate) const TRUNCATED_SUFFIX: &str = " [… truncated]";

/// Classified log severity used for semantic highlighting in the Live Logs pane.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LogSeverity {
    Info,
    Warn,
    Error,
    Debug,
    Plain,
}

/// A single sanitized log line stored inside [`LogBufferModel`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SanitizedLogLine {
    pub seq: u64,
    pub timestamp: Option<String>,
    pub severity: LogSeverity,
    pub raw_sanitized: String,
    pub json_pretty: Option<String>,
    pub is_stderr: bool,
}

impl SanitizedLogLine {
    fn approx_bytes(&self) -> usize {
        self.raw_sanitized.len()
            + self.timestamp.as_ref().map_or(0, String::len)
            + self.json_pretty.as_ref().map_or(0, String::len)
    }
}

#[inline]
fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
    )
}

/// Sanitizes untrusted external text (container logs, metadata, env values, compose output)
/// to prevent terminal escape injection, clipboard hijacking (OSC 52), cursor manipulation,
/// Bidi spoofing, and unbounded single-line memory bombs.
///
/// - Strips CSI (`ESC [`), OSC (`ESC ]`), DCS (`ESC P`), SOS (`ESC X`), PM (`ESC ^`),
///   APC (`ESC _`), 2-byte ESC sequences, and their 8-bit C1 equivalents.
/// - Expands `\t` into 4 spaces.
/// - Strips remaining C0 (`0x00..=0x1F`), DEL (`0x7F`), and C1 (`0x80..=0x9F`) control chars.
/// - Strips Unicode Bidi control characters (`U+202A..=U+202E`, `U+2066..=U+2069`, etc.).
/// - Truncates lines exceeding [`MAX_SINGLE_LINE_BYTES`] and appends `" [… truncated]"`.
pub fn sanitize_untrusted_text(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(
        trimmed
            .len()
            .min(MAX_SINGLE_LINE_BYTES + TRUNCATED_SUFFIX.len()),
    );
    let mut chars = trimmed.chars().peekable();
    let mut truncated = false;

    while let Some(ch) = chars.next() {
        match ch {
            // 7-bit ESC sequence introducer.
            '\x1b' => {
                skip_esc_sequence(&mut chars);
                continue;
            }
            // 8-bit C1 CSI introducer.
            '\u{009B}' => {
                skip_csi_body(&mut chars);
                continue;
            }
            // 8-bit C1 string introducers: DCS, SOS, OSC, PM, APC.
            '\u{0090}' | '\u{0098}' | '\u{009D}' | '\u{009E}' | '\u{009F}' => {
                skip_string_terminated(&mut chars);
                continue;
            }
            '\t' => {
                if out.len() + 4 > MAX_SINGLE_LINE_BYTES {
                    truncated = true;
                    break;
                }
                out.push_str("    ");
            }
            '\r' => {
                // Drop bare carriage returns so progress bars cannot overwrite prefixes/borders.
                continue;
            }
            '\n' => {
                if out.len() + 1 > MAX_SINGLE_LINE_BYTES {
                    truncated = true;
                    break;
                }
                out.push(' ');
            }
            c if c.is_control() || is_bidi_control(c) => {
                continue;
            }
            c => {
                if out.len() + c.len_utf8() > MAX_SINGLE_LINE_BYTES {
                    truncated = true;
                    break;
                }
                out.push(c);
            }
        }
    }

    if truncated {
        out.push_str(TRUNCATED_SUFFIX);
    }

    out
}

/// Same normalization as `sanitize_untrusted_text`, borrowing ordinary metadata.
pub fn sanitize_untrusted_text_cow(raw: &str) -> Cow<'_, str> {
    if raw.len() <= MAX_SINGLE_LINE_BYTES
        && !raw.chars().any(|ch| ch.is_control() || is_bidi_control(ch))
    {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(sanitize_untrusted_text(raw))
    }
}

fn skip_esc_sequence<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    let Some(&next) = chars.peek() else {
        return;
    };
    match next {
        // CSI: ESC [
        '[' => {
            chars.next();
            skip_csi_body(chars);
        }
        // OSC (]), DCS (P), SOS (X), PM (^), APC (_)
        ']' | 'P' | 'X' | '^' | '_' => {
            chars.next();
            skip_string_terminated(chars);
        }
        // Intermediate bytes (0x20..=0x2F) followed by a final byte (0x30..=0x7E)
        c if (' '..='/').contains(&c) => {
            while let Some(&c) = chars.peek() {
                chars.next();
                if ('0'..='~').contains(&c) {
                    break;
                }
                if !(' '..='/').contains(&c) {
                    break;
                }
            }
        }
        // Standard 2-byte ESC sequence (0x30..=0x7E)
        c if ('0'..='~').contains(&c) => {
            chars.next();
        }
        _ => {}
    }
}

fn skip_csi_body<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    // Parameter bytes: 0x30..=0x3F, Intermediate bytes: 0x20..=0x2F, Final byte: 0x40..=0x7E.
    for c in chars.by_ref() {
        if ('@'..='~').contains(&c) {
            break;
        }
        if !(' '..='?').contains(&c) {
            // Unexpected control or non-ASCII byte terminates malformed CSI.
            break;
        }
    }
}

fn skip_string_terminated<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    // Consume until BEL (\x07), 8-bit ST (\u{009C}), or 7-bit ST (ESC \).
    while let Some(c) = chars.next() {
        if c == '\x07' || c == '\u{009C}' {
            break;
        }
        if c == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

/// Detects the log severity level from sanitized log content and stream type.
pub fn detect_severity(text: &str, is_stderr: bool) -> LogSeverity {
    let upper = text.to_ascii_uppercase();

    let has_token = |needle: &str| -> bool {
        let bytes = upper.as_bytes();
        let n_bytes = needle.as_bytes();
        let mut start = 0;
        while let Some(pos) = upper[start..].find(needle) {
            let idx = start + pos;
            let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
            let after_idx = idx + n_bytes.len();
            let after_ok = after_idx >= bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return true;
            }
            start = idx + 1;
        }
        false
    };

    if has_token("ERROR")
        || has_token("ERR")
        || has_token("FATAL")
        || has_token("PANIC")
        || has_token("CRITICAL")
        || has_token("CRIT")
        || upper.contains("\"LEVEL\":\"ERROR\"")
        || upper.contains("\"LEVEL\":\"FATAL\"")
    {
        return LogSeverity::Error;
    }

    if has_token("WARN")
        || has_token("WARNING")
        || upper.contains("\"LEVEL\":\"WARN\"")
        || upper.contains("\"LEVEL\":\"WARNING\"")
    {
        return LogSeverity::Warn;
    }

    if has_token("DEBUG")
        || has_token("TRACE")
        || upper.contains("\"LEVEL\":\"DEBUG\"")
        || upper.contains("\"LEVEL\":\"TRACE\"")
    {
        return LogSeverity::Debug;
    }

    if has_token("INFO") || upper.contains("\"LEVEL\":\"INFO\"") {
        return LogSeverity::Info;
    }

    if is_stderr {
        LogSeverity::Error
    } else {
        LogSeverity::Plain
    }
}

/// Attempts to parse a sanitized log line as a JSON object or array and pretty-print it.
pub fn try_pretty_json(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let is_structured = (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    if !is_structured {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    if matches!(
        value,
        serde_json::Value::Object(_) | serde_json::Value::Array(_)
    ) {
        serde_json::to_string_pretty(&value).ok()
    } else {
        None
    }
}

/// Bounded ring buffer and view state for the active container's Live Logs viewer.
#[derive(Clone, Debug)]
pub struct LogBufferModel {
    pub lines: VecDeque<SanitizedLogLine>,
    pub total_bytes: usize,
    pub next_seq: u64,
    pub follow_tail: bool,
    pub json_pretty: bool,
    pub show_timestamps: bool,
    pub word_wrap: bool,
    pub scroll_top: usize,
    pub horizontal_scroll: usize,
    pub filter_query: String,
    pub filtered_indices: Vec<usize>,
}

impl Default for LogBufferModel {
    fn default() -> Self {
        Self::new()
    }
}

impl LogBufferModel {
    pub fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            total_bytes: 0,
            next_seq: 1,
            follow_tail: true,
            json_pretty: false,
            show_timestamps: true,
            word_wrap: false,
            scroll_top: 0,
            horizontal_scroll: 0,
            filter_query: String::new(),
            filtered_indices: Vec::new(),
        }
    }

    /// Sanitizes and pushes a raw incoming log line into the bounded ring buffer,
    /// evicting oldest lines when [`MAX_LOG_LINES`] or [`MAX_LOG_BYTES`] is exceeded.
    pub fn push_raw_line(&mut self, ts: Option<String>, content: &str, is_stderr: bool) {
        let timestamp = ts.map(|t| sanitize_untrusted_text(&t));
        let raw_sanitized = sanitize_untrusted_text(content);
        let severity = detect_severity(&raw_sanitized, is_stderr);
        let json_pretty = try_pretty_json(&raw_sanitized);

        let entry = SanitizedLogLine {
            seq: self.next_seq,
            timestamp,
            severity,
            raw_sanitized,
            json_pretty,
            is_stderr,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        self.push_sanitized_entry(entry);
    }

    fn push_sanitized_entry(&mut self, entry: SanitizedLogLine) {
        let entry_bytes = entry.approx_bytes();
        let mut evicted: usize = 0;

        while !self.lines.is_empty()
            && (self.lines.len() >= MAX_LOG_LINES
                || self.total_bytes.saturating_add(entry_bytes) > MAX_LOG_BYTES)
        {
            if let Some(old) = self.lines.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.approx_bytes());
                evicted += 1;
            }
        }

        if evicted > 0 {
            if !self.filter_query.is_empty() {
                let mut shifted = Vec::with_capacity(self.filtered_indices.len());
                for &idx in &self.filtered_indices {
                    if idx >= evicted {
                        shifted.push(idx - evicted);
                    }
                }
                self.filtered_indices = shifted;
            }
            if !self.follow_tail {
                self.scroll_top = self.scroll_top.saturating_sub(evicted);
            }
        }

        let new_index = self.lines.len();
        let matches_filter =
            !self.filter_query.is_empty() && line_matches_query(&entry, &self.filter_query);

        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        self.lines.push_back(entry);

        if matches_filter {
            self.filtered_indices.push(new_index);
        }
    }

    /// Sets the literal case-insensitive substring filter query and rebuilds match indices.
    pub fn set_filter(&mut self, query: &str) {
        self.filter_query = query.to_string();
        self.filtered_indices.clear();
        self.scroll_top = 0;

        if self.filter_query.is_empty() {
            return;
        }

        let query_lower = self.filter_query.to_ascii_lowercase();
        for (idx, line) in self.lines.iter().enumerate() {
            if line_matches_lower(line, &query_lower) {
                self.filtered_indices.push(idx);
            }
        }
    }

    pub fn toggle_json(&mut self) {
        self.json_pretty = !self.json_pretty;
    }

    pub fn toggle_follow(&mut self) {
        self.follow_tail = !self.follow_tail;
    }

    pub fn toggle_timestamps(&mut self) {
        self.show_timestamps = !self.show_timestamps;
    }

    pub fn toggle_wrap(&mut self) {
        self.word_wrap = !self.word_wrap;
        if self.word_wrap {
            self.horizontal_scroll = 0;
        }
    }

    /// Inserts a non-destructive visual marker into the log stream.
    pub fn push_clear_marker(&mut self, time_label: &str) {
        let safe_label = sanitize_untrusted_text(time_label);
        let marker = format!("────────── Cleared at {safe_label} ──────────");
        let entry = SanitizedLogLine {
            seq: self.next_seq,
            timestamp: None,
            severity: LogSeverity::Plain,
            raw_sanitized: marker,
            json_pretty: None,
            is_stderr: false,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        self.push_sanitized_entry(entry);
    }

    /// Returns references to all currently visible log lines (all lines or filtered matches).
    pub fn visible_lines(&self) -> Vec<&SanitizedLogLine> {
        if self.filter_query.is_empty() {
            self.lines.iter().collect()
        } else {
            self.filtered_indices
                .iter()
                .filter_map(|&idx| self.lines.get(idx))
                .collect()
        }
    }

    /// Clears all buffered lines and resets byte accounting and scroll positions.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.filtered_indices.clear();
        self.total_bytes = 0;
        self.scroll_top = 0;
        self.horizontal_scroll = 0;
    }

    /// Returns a stored line by its stable sequence number, regardless of filters.
    pub fn line_by_seq(&self, seq: u64) -> Option<&SanitizedLogLine> {
        self.lines.iter().find(|line| line.seq == seq)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

fn line_matches_query(line: &SanitizedLogLine, query: &str) -> bool {
    let query_lower = query.to_ascii_lowercase();
    line_matches_lower(line, &query_lower)
}

fn line_matches_lower(line: &SanitizedLogLine, query_lower: &str) -> bool {
    if line
        .raw_sanitized
        .to_ascii_lowercase()
        .contains(query_lower)
    {
        return true;
    }
    if let Some(ts) = &line.timestamp
        && ts.to_ascii_lowercase().contains(query_lower)
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_osc_52_csi_cursor_dcs_apc_and_controls() {
        let malicious = concat!(
            "hello ",
            "\x1b]52;c;SGVsbG8=\x07", // OSC 52 clipboard hijack (BEL)
            "\x1b]0;Fake Window Title\x1b\\", // OSC 0 title spoof (ST)
            "\x1b[2J\x1b[1;1H",       // CSI clear screen + cursor home
            "\x1bP1$r\x1b\\",         // DCS sequence
            "\x1b_APC payload\x1b\\", // APC sequence
            "\u{009B}31m",            // 8-bit CSI
            "\x00\x07\x08\x7f",       // C0 & DEL controls
            "world\t!"
        );
        let sanitized = sanitize_untrusted_text(malicious);
        assert_eq!(sanitized, "hello world    !");
        assert!(!sanitized.contains('\x1b'));
        assert!(!sanitized.contains('\x00'));
        assert!(!sanitized.contains("SGVsbG8"));
        assert!(!sanitized.contains("Fake Window Title"));
    }

    #[test]
    fn sanitize_strips_unicode_bidi_overrides() {
        let spoofed = "allow\u{202E}txt.exe\u{202C}\u{2066}hidden\u{2069}";
        let sanitized = sanitize_untrusted_text(spoofed);
        assert_eq!(sanitized, "allowtxt.exehidden");
        for ch in sanitized.chars() {
            assert!(!is_bidi_control(ch));
        }
    }

    #[test]
    fn sanitize_truncates_single_line_over_16_kib() {
        let huge = "A".repeat(MAX_SINGLE_LINE_BYTES + 1024);
        let sanitized = sanitize_untrusted_text(&huge);
        assert!(sanitized.ends_with(" [… truncated]"));
        assert_eq!(
            sanitized.len(),
            MAX_SINGLE_LINE_BYTES + TRUNCATED_SUFFIX.len()
        );
    }

    #[test]
    fn try_pretty_json_formats_objects_and_ignores_plain_text() {
        let compact = r#"{"level":"info","msg":"ready","port":8080}"#;
        let pretty = try_pretty_json(compact).expect("valid json object should pretty print");
        assert!(pretty.contains('\n'));
        assert!(pretty.contains("\"port\": 8080"));

        assert!(try_pretty_json("plain log message").is_none());
        assert!(try_pretty_json("12345").is_none());
    }

    #[test]
    fn ring_buffer_evicts_oldest_lines_at_line_limit() {
        let mut buf = LogBufferModel::new();
        buf.set_filter("line");
        for i in 0..(MAX_LOG_LINES + 25) {
            buf.push_raw_line(None, &format!("INFO line #{i}"), false);
        }
        assert_eq!(buf.lines.len(), MAX_LOG_LINES);
        assert_eq!(buf.lines.front().unwrap().seq, 26);
        assert_eq!(buf.lines.back().unwrap().seq, (MAX_LOG_LINES + 25) as u64);
        assert_eq!(buf.visible_lines().len(), MAX_LOG_LINES);
    }

    #[test]
    fn ring_buffer_evicts_by_byte_budget() {
        let mut buf = LogBufferModel::new();
        let big_line = "X".repeat(12 * 1024);
        for _ in 0..800 {
            buf.push_raw_line(None, &big_line, false);
        }
        assert!(buf.total_bytes <= MAX_LOG_BYTES);
        assert!(!buf.lines.is_empty());
        assert!(buf.lines.len() < 800);
    }

    #[test]
    fn severity_detection_and_clear_marker() {
        assert_eq!(
            detect_severity("2026 INFO listening", false),
            LogSeverity::Info
        );
        assert_eq!(detect_severity("WARN slow query", false), LogSeverity::Warn);
        assert_eq!(
            detect_severity("ERROR connection refused", false),
            LogSeverity::Error
        );
        assert_eq!(
            detect_severity("DEBUG cache miss", false),
            LogSeverity::Debug
        );
        assert_eq!(
            detect_severity("untagged stderr line", true),
            LogSeverity::Error
        );
        assert_eq!(
            detect_severity("untagged stdout line", false),
            LogSeverity::Plain
        );

        let mut buf = LogBufferModel::new();
        buf.push_clear_marker("12:34:56");
        assert_eq!(buf.lines.len(), 1);
        assert!(buf.lines[0].raw_sanitized.contains("Cleared at 12:34:56"));
    }
}
