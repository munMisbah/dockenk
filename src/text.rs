use std::{borrow::Cow, fmt::Write as _};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn is_bidi_or_invisible_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

fn escaped_width(ch: char) -> Option<usize> {
    match ch {
        '\t' | '\0' | '\r' | '\n' => Some(2),
        c if c.is_ascii_control() => Some(4),
        c if is_bidi_or_invisible_format(c) || c.is_control() => Some(8),
        _ => None,
    }
}

pub(crate) fn sanitize_ui_cow(input: &str) -> Cow<'_, str> {
    if !input.chars().any(|ch| escaped_width(ch).is_some()) {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\t' => out.push_str("  "),
            '\0' => out.push_str("\\0"),
            '\x1b' => out.push_str("\\x1b"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c if is_bidi_or_invisible_format(c) || c.is_control() => {
                let _ = write!(out, "\\u{{{:04x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Width of a source grapheme after the exact escaping used by the renderer.
/// Control graphemes (including CRLF) use ASCII escapes; ordinary graphemes
/// retain Unicode's cluster width, including combining marks and ZWJ emoji.
pub(crate) fn display_width(grapheme: &str) -> usize {
    if grapheme.chars().any(|ch| escaped_width(ch).is_some()) {
        grapheme
            .chars()
            .map(|ch| escaped_width(ch).unwrap_or_else(|| ch.width().unwrap_or(0)))
            .sum()
    } else {
        UnicodeWidthStr::width(grapheme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_controls_and_bidi_are_visible_literals_not_commands() {
        assert_eq!(
            sanitize_ui_cow("a\x1b]52;c;data\x07\t\0\r\n\u{202e}"),
            "a\\x1b]52;c;data\\x07  \\0\\r\\n\\u{202e}"
        );
    }

    #[test]
    fn display_columns_include_escapes_and_preserve_unicode_clusters() {
        for (text, expected) in [
            ("\x1b", 4),
            ("\r\n", 4),
            ("\t", 2),
            ("\0", 2),
            ("\u{0085}", 8),
            ("\u{202e}", 8),
            ("e\u{301}", 1),
            ("界", 2),
            ("👩‍💻", 2),
        ] {
            assert_eq!(display_width(text), expected, "{text:?}");
        }
    }
}
