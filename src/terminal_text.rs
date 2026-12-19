//! Sanitizes untrusted text before it is written to a terminal surface or stderr.
//!
//! Strips ANSI/VT escape sequences (7-bit and 8-bit CSI, OSC, DCS/SOS/PM/APC,
//! and 2-byte/nF `ESC` sequences) and replaces remaining C0, DEL, and C1
//! control characters with spaces. This prevents malformed config values,
//! error strings, or device responses from injecting terminal control codes
//! such as OSC 52 clipboard writes or cursor/title manipulation.
//!
//! This module does *not* own JSON serialization or intentional ANSI styling
//! produced by [`crate::output::text`].

use std::{borrow::Cow, iter::Peekable, str::Chars};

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
}
