//! Sanitizes untrusted text before it is written to a terminal surface, stderr,
//! or JSON stdout.
//!
//! [`sanitize_terminal_text`] strips ANSI/VT escape sequences (7-bit and 8-bit
//! CSI, OSC, DCS/SOS/PM/APC, and 2-byte/nF `ESC` sequences) and replaces
//! remaining C0, DEL, and C1 control characters with spaces so malformed config
//! values, error strings, or device responses cannot inject terminal control
//! codes such as OSC 52 clipboard writes or cursor/title manipulation.
//!
//! [`escape_json_control_chars`] rewrites raw DEL (`U+007F`) and 8-bit C1
//! control characters (`U+0080..=U+009F`) in already-serialized JSON into
//! lossless `\u00xx` JSON escapes so terminal-safe stdout stays byte-for-byte
//! round-trippable for JSON parsers.
//!
//! [`format_error_chain`] joins an error with its `source()` chain for surfaces
//! without a CLI `-v` flag (TUI panels and Waybar tooltips) and sanitizes every
//! link at the boundary so callers cannot forget.
//!
//! This module does *not* own JSON serialization or intentional ANSI styling
//! produced by [`crate::output::text`].

use std::{borrow::Cow, fmt::Write as _, iter::Peekable, str::Chars};

/// Strips terminal escape sequences and replaces remaining control characters
/// with ASCII spaces so `input` is safe to render on a single terminal line.
///
/// Strings with no control characters are returned borrowed without allocation.
pub fn sanitize_terminal_text(input: &str) -> Cow<'_, str> {
    if !input.chars().any(char::is_control) {
        return Cow::Borrowed(input);
    }

    let mut sanitized = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => skip_esc_sequence(&mut chars),
            '\u{009b}' => skip_csi(&mut chars),
            '\u{009d}' => skip_osc(&mut chars),
            '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => skip_string_sequence(&mut chars),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                sanitized.push(' ');
            }
            c if c.is_control() => sanitized.push(' '),
            c => sanitized.push(c),
        }
    }

    Cow::Owned(sanitized)
}

fn skip_esc_sequence(chars: &mut Peekable<Chars<'_>>) {
    match chars.peek().copied() {
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        Some(']') => {
            chars.next();
            skip_osc(chars);
        }
        Some('P' | 'X' | '^' | '_') => {
            chars.next();
            skip_string_sequence(chars);
        }
        Some('\x20'..='\x2f') => skip_nf_sequence(chars),
        Some('\x30'..='\x7e') => {
            chars.next();
        }
        _ => {}
    }
}

/// Skips ECMA-48 CSI parameter bytes (`0x30..=0x3F`), intermediate bytes
/// (`0x20..=0x2F`), and the terminating final byte (`0x40..=0x7E`).
fn skip_csi(chars: &mut Peekable<Chars<'_>>) {
    skip_while(chars, |ch| matches!(ch, '\x30'..='\x3f'));
    skip_while(chars, |ch| matches!(ch, '\x20'..='\x2f'));
    if chars.peek().is_some_and(|ch| matches!(ch, '\x40'..='\x7e')) {
        chars.next();
    }
}

/// Skips an OSC payload terminated by BEL (`\x07`), 7-bit ST (`ESC \`), or
/// 8-bit ST (`\u{009c}`). Unterminated payloads consume through end of input.
fn skip_osc(chars: &mut Peekable<Chars<'_>>) {
    while let Some(ch) = chars.next() {
        match ch {
            '\x07' | '\u{009c}' => break,
            '\x1b' if chars.peek() == Some(&'\\') => {
                chars.next();
                break;
            }
            _ => {}
        }
    }
}

/// Skips DCS/SOS/PM/APC string sequences terminated by 7-bit or 8-bit ST.
fn skip_string_sequence(chars: &mut Peekable<Chars<'_>>) {
    while let Some(ch) = chars.next() {
        match ch {
            '\u{009c}' => break,
            '\x1b' if chars.peek() == Some(&'\\') => {
                chars.next();
                break;
            }
            _ => {}
        }
    }
}

fn skip_nf_sequence(chars: &mut Peekable<Chars<'_>>) {
    skip_while(chars, |ch| matches!(ch, '\x20'..='\x2f'));
    if chars.peek().is_some_and(|ch| matches!(ch, '\x30'..='\x7e')) {
        chars.next();
    }
}

fn skip_while(chars: &mut Peekable<Chars<'_>>, predicate: impl Fn(char) -> bool) {
    while chars.peek().copied().is_some_and(&predicate) {
        chars.next();
    }
}

/// Escapes raw DEL (`U+007F`) and 8-bit C1 control characters (`U+0080..=U+009F`)
/// inside serialized JSON text as lossless `\u00xx` JSON escapes.
///
/// `serde_json` already escapes C0 controls (`U+0000..=U+001F`), but emits DEL
/// and 8-bit C1 sequences (such as CSI `U+009B` and OSC `U+009D`) as raw UTF-8
/// bytes. Escaping them preserves exact string decoding in JSON parsers while
/// keeping raw terminal control bytes off stdout.
pub fn escape_json_control_chars(json: &str) -> Cow<'_, str> {
    if !json.chars().any(is_json_terminal_control) {
        return Cow::Borrowed(json);
    }

    let mut escaped = String::with_capacity(json.len());
    for ch in json.chars() {
        if is_json_terminal_control(ch) {
            let _ = write!(escaped, "\\u{:04x}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }

    Cow::Owned(escaped)
}

fn is_json_terminal_control(ch: char) -> bool {
    matches!(ch, '\u{007f}'..='\u{009f}')
}

/// Formats an error together with its full `source()` chain for surfaces (TUI
/// panels and Waybar tooltips) that do not have a CLI `-v` flag to reveal
/// underlying causes.
///
/// Each link in the chain is passed through [`sanitize_terminal_text`] before
/// joining so untrusted text in an outer error (including an unterminated
/// escape sequence) cannot inject terminal controls or swallow downstream
/// source causes.
pub(crate) fn format_error_chain(error: &dyn std::error::Error) -> String {
    let mut message = sanitize_terminal_text(&error.to_string()).into_owned();
    let mut current = error.source();
    while let Some(source) = current {
        let _ = write!(message, ": {}", sanitize_terminal_text(&source.to_string()));
        current = source.source();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_is_borrowed_without_allocation() {
        let result = sanitize_terminal_text("http://192.168.1.201 — AQI 42 µg/m³");
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(result, "http://192.168.1.201 — AQI 42 µg/m³");
    }

    #[test]
    fn strips_seven_bit_and_eight_bit_csi_sequences() {
        let input = "\x1b[31merror\x1b[0m \x1b[?25l\x1b[2 q\u{009b}1;32mok\u{009b}0m";
        assert_eq!(sanitize_terminal_text(input), "error ok");
    }

    #[test]
    fn strips_osc_52_and_osc_8_with_bel_and_st_terminators() {
        let osc52_bel = "prefix \x1b]52;c;SGVsbG8=\x07suffix";
        let osc52_st = "prefix \x1b]52;c;SGVsbG8=\x1b\\suffix";
        let osc8 = "\x1b]8;;https://evil.example\x1b\\click\x1b]8;;\x1b\\";
        let osc_c1 = "before \u{009d}0;spoofed title\u{009c}after";

        assert_eq!(sanitize_terminal_text(osc52_bel), "prefix suffix");
        assert_eq!(sanitize_terminal_text(osc52_st), "prefix suffix");
        assert_eq!(sanitize_terminal_text(osc8), "click");
        assert_eq!(sanitize_terminal_text(osc_c1), "before after");
    }

    #[test]
    fn strips_dcs_apc_and_two_byte_escape_sequences() {
        let input = "\x1bc\x1b(Bhello \x1bP+q544e\x1b\\\u{009f}app-cmd\u{009c}world\x1b";
        assert_eq!(sanitize_terminal_text(input), "hello world");
    }

    #[test]
    fn strips_unterminated_csi_and_osc_sequences() {
        assert_eq!(sanitize_terminal_text("ok\x1b[31;1"), "ok");
        assert_eq!(sanitize_terminal_text("ok\x1b]52;c;unterminated"), "ok");
    }

    #[test]
    fn replaces_remaining_c0_del_and_c1_control_characters_with_spaces() {
        let input = "a\r\nb\nc\rd\te\x07f\x08g\x00h\x7fi\u{0085}j";
        let sanitized = sanitize_terminal_text(input);
        assert_eq!(sanitized, "a b c d e f g h i j");
        assert!(!sanitized.chars().any(char::is_control));
    }

    #[test]
    fn escape_json_control_chars_borrows_clean_json_and_losslessly_escapes_del_and_c1() {
        let clean = r#"{"server_url":"http://192.168.1.201/","note":"µg/m³"}"#;
        let borrowed = escape_json_control_chars(clean);
        assert!(matches!(borrowed, Cow::Borrowed(_)));
        assert_eq!(borrowed, clean);

        let payload = "ftp://\u{009d}52;c;SGVsbG8=\u{009c}\u{009b}31m\u{007f}\u{0080}bad";
        let raw_json = serde_json::json!({ "server_url": payload }).to_string();
        let escaped = escape_json_control_chars(&raw_json);

        assert!(
            !escaped
                .chars()
                .any(|ch| matches!(ch, '\u{007f}'..='\u{009f}'))
        );
        assert!(escaped.contains("\\u009d"));
        assert!(escaped.contains("\\u009c"));
        assert!(escaped.contains("\\u009b"));
        assert!(escaped.contains("\\u007f"));
        assert!(escaped.contains("\\u0080"));

        let decoded: serde_json::Value =
            serde_json::from_str(&escaped).expect("escaped JSON must remain valid");
        assert_eq!(decoded["server_url"], payload);
    }

    #[test]
    fn format_error_chain_joins_and_sanitizes_each_link() {
        #[derive(Debug)]
        struct Leaf(&'static str);
        impl std::fmt::Display for Leaf {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Leaf {}

        #[derive(Debug)]
        struct Outer(&'static str, Leaf);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.1)
            }
        }

        // An unterminated OSC in the outer error must not eat the inner cause,
        // and control sequences in either link must be stripped.
        let chained = Outer(
            "outer \x1b]52;c;unterminated",
            Leaf("cause \x1b[31mbad\r\n\u{009b}1mport\u{007f}"),
        );
        let formatted = format_error_chain(&chained);
        assert_eq!(formatted, "outer : cause bad port ");
        assert!(!formatted.chars().any(char::is_control));
    }
}
