//! Allocation-free lexical highlighting for untrusted log text.
//!
//! Log lines arriving from containers are already sanitized before they reach
//! this module, so the tokenizer only classifies printable text: strings,
//! numbers, keys, log levels, HTTP verbs, URLs, paths, and punctuation. It never
//! parses JSON and never allocates; the renderer writes each span directly into
//! the Ratatui buffer.

use std::ops::Range;

/// Semantic class of a log-text span used to pick a theme color.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum LogToken {
    /// Unclassified text; rendered with the row's base color.
    Plain,
    /// Object key (`key=` or `"key":`).
    Key,
    /// Quoted string literal.
    String,
    /// Numeric literal, including units such as `12ms` or `1.5GiB`.
    Number,
    /// Log level or literal keyword (`ERROR`, `true`, `GET`).
    Keyword,
    /// Structural punctuation (`{}[],:=`).
    Punct,
    /// Filesystem path or URL.
    Path,
    /// Leading ISO-8601 timestamp.
    Time,
}

const LEVELS: [&str; 9] = [
    "ERROR", "FATAL", "PANIC", "CRITICAL", "CRIT", "WARN", "WARNING", "INFO", "DEBUG",
];
const TRACE_LEVEL: &str = "TRACE";
const METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

/// Returns the next token in `text` starting at `cursor`, advancing the cursor.
///
/// The cursor always advances by at least one character while text remains, so
/// callers can drive this in a `while let` loop without extra bookkeeping.
pub fn next_token(text: &str, cursor: &mut usize) -> Option<(Range<usize>, LogToken)> {
    let mut i = *cursor;
    if i >= text.len() {
        return None;
    }
    let prev = text[..i].chars().next_back();
    let ch = text[i..].chars().next()?;

    if ch.is_whitespace() {
        let start = i;
        while i < text.len() {
            let c = text[i..].chars().next()?;
            if !c.is_whitespace() {
                break;
            }
            i += c.len_utf8();
        }
        *cursor = i;
        return Some((start..i, LogToken::Plain));
    }

    if matches!(ch, '"' | '\'') {
        let start = i;
        i += ch.len_utf8();
        let quote = ch;
        while i < text.len() {
            let c = text[i..].chars().next()?;
            i += c.len_utf8();
            if c == '\\' && quote == '"' {
                if let Some(next) = text[i..].chars().next() {
                    i += next.len_utf8();
                }
                continue;
            }
            if c == quote {
                break;
            }
        }
        let mut lookahead = i;
        while lookahead < text.len() && text[lookahead..].starts_with(' ') {
            lookahead += 1;
        }
        let kind = if text[lookahead..].starts_with(':') {
            LogToken::Key
        } else {
            LogToken::String
        };
        *cursor = i;
        return Some((start..i, kind));
    }

    if i == 0 && looks_like_timestamp(text) {
        let start = i;
        while i < text.len() {
            let c = text[i..].chars().next()?;
            if c.is_whitespace() {
                break;
            }
            i += c.len_utf8();
        }
        *cursor = i;
        return Some((start..i, LogToken::Time));
    }

    let at_number_boundary = !prev.is_some_and(|p| p.is_alphanumeric() || p == '_');
    if ch.is_ascii_digit() && at_number_boundary {
        let start = i;
        i = scan_number(text, i);
        *cursor = i;
        return Some((start..i, LogToken::Number));
    }

    if is_word_start(ch) {
        let start = i;
        if text[i..].starts_with("http://") || text[i..].starts_with("https://") {
            while i < text.len() {
                let c = text[i..].chars().next()?;
                if c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | ',') {
                    break;
                }
                i += c.len_utf8();
            }
            *cursor = i;
            return Some((start..i, LogToken::Path));
        }
        while i < text.len() {
            let c = text[i..].chars().next()?;
            if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '~' | '@' | '%') {
                i += c.len_utf8();
            } else {
                break;
            }
        }
        let word = &text[start..i];
        *cursor = i;
        return Some((start..i, classify_word(word, text, i)));
    }

    let start = i;
    i += ch.len_utf8();
    *cursor = i;
    let kind = if matches!(
        ch,
        '{' | '}' | '[' | ']' | '(' | ')' | ',' | ':' | '=' | ';'
    ) {
        LogToken::Punct
    } else {
        LogToken::Plain
    };
    Some((start..i, kind))
}

fn is_word_start(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch, '_' | '/' | '~')
}

fn looks_like_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() > 10
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && matches!(bytes[10], b'T' | b' ' | b':')
}

fn scan_number(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    if bytes[i..].starts_with(b"0x") || bytes[i..].starts_with(b"0X") {
        i += 2;
        while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    while i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        if j < bytes.len() && bytes[j].is_ascii_digit() {
            i = j;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    // Unit suffix (`ms`, `GiB`, `%`) keeps values visually atomic.
    while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'%') {
        i += 1;
    }
    i
}

fn classify_word(word: &str, text: &str, end: usize) -> LogToken {
    let all_caps = word.chars().all(|c| !c.is_ascii_lowercase());
    if all_caps && (LEVELS.contains(&word) || word == TRACE_LEVEL) {
        return LogToken::Keyword;
    }
    if matches!(word, "true" | "false" | "null") {
        return LogToken::Keyword;
    }
    if METHODS.contains(&word) {
        return LogToken::Keyword;
    }

    let mut lookahead = end;
    while lookahead < text.len() && text[lookahead..].starts_with(' ') {
        lookahead += 1;
    }
    let following = text[lookahead..].chars().next();
    if matches!(following, Some('=') | Some(':')) {
        return LogToken::Key;
    }

    if word.starts_with('/') || word.starts_with("~/") || word.starts_with("./") {
        return LogToken::Path;
    }
    LogToken::Plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<(&str, LogToken)> {
        let mut cursor = 0;
        let mut out = Vec::new();
        while let Some((range, kind)) = next_token(text, &mut cursor) {
            if kind != LogToken::Plain {
                out.push((&text[range], kind));
            }
        }
        out
    }

    #[test]
    fn classifies_keys_values_and_units() {
        assert_eq!(
            tokens(
                r#"user=alice "retries": 3 count=42 latency=12ms url=https://example.test/a?b=1"#
            ),
            vec![
                ("user", LogToken::Key),
                ("=", LogToken::Punct),
                ("\"retries\"", LogToken::Key),
                (":", LogToken::Punct),
                ("3", LogToken::Number),
                ("count", LogToken::Key),
                ("=", LogToken::Punct),
                ("42", LogToken::Number),
                ("latency", LogToken::Key),
                ("=", LogToken::Punct),
                ("12ms", LogToken::Number),
                ("url", LogToken::Key),
                ("=", LogToken::Punct),
                ("https://example.test/a?b=1", LogToken::Path),
            ]
        );
    }

    #[test]
    fn classifies_levels_paths_and_literals() {
        assert_eq!(
            tokens("ERROR WARN INFO DEBUG TRACE GET true null /var/lib/docker ~/x"),
            vec![
                ("ERROR", LogToken::Keyword),
                ("WARN", LogToken::Keyword),
                ("INFO", LogToken::Keyword),
                ("DEBUG", LogToken::Keyword),
                ("TRACE", LogToken::Keyword),
                ("GET", LogToken::Keyword),
                ("true", LogToken::Keyword),
                ("null", LogToken::Keyword),
                ("/var/lib/docker", LogToken::Path),
                ("~/x", LogToken::Path),
            ]
        );
    }

    #[test]
    fn keeps_quoted_escapes_and_timestamps_intact() {
        assert_eq!(
            tokens(r#"2026-12-18T10:00:00Z "a\"b" tail"#),
            vec![
                ("2026-12-18T10:00:00Z", LogToken::Time),
                ("\"a\\\"b\"", LogToken::String),
            ]
        );
    }

    #[test]
    fn plain_text_yields_no_styled_spans() {
        assert!(tokens("hello world - nothing to color here").is_empty());
    }

    #[test]
    fn cursor_advances_on_every_token() {
        let mut cursor = 0;
        let text = "a{b} = [1, \"x\"] https://e/ ~p 42ms";
        let mut last = 0;
        while let Some((range, _)) = next_token(text, &mut cursor) {
            assert!(range.start >= last);
            assert!(cursor > last);
            last = cursor;
        }
        assert_eq!(cursor, text.len());
    }
}
