//! A forgiving JSON tokenizer: it colors whatever looks like JSON, even
//! when it is truncated, pretty-printed or not quite valid.

use super::{Highlighter, Spans};
use crate::style::theme;
use crate::text::Span;

pub struct Json;

impl Highlighter for Json {
    fn name(&self) -> &str {
        "json"
    }

    fn description(&self) -> &str {
        "JSON documents (also pretty-printed and partial ones)"
    }

    fn detect(&self, text: &str) -> bool {
        let t = text.trim();
        (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']'))
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        tokenize(text, 0, &mut spans);
        Ok(spans.into_vec())
    }
}

/// Adds JSON token spans for `text`, offset by `base`.
pub fn tokenize(text: &str, base: usize, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                let rest = text[i..].trim_start();
                let style = if rest.starts_with(':') {
                    theme::KEY
                } else {
                    theme::STRING
                };
                spans.add(base + start, base + i, style);
            }
            b'-' | b'0'..=b'9' => {
                while i < bytes.len()
                    && matches!(bytes[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    i += 1;
                }
                spans.add(base + start, base + i, theme::NUMBER);
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                i += 1;
                spans.add(base + start, base + i, theme::PUNCT);
            }
            b if b.is_ascii_alphabetic() => {
                while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                if matches!(&text[start..i], "true" | "false" | "null") {
                    spans.add(base + start, base + i, theme::LITERAL);
                }
            }
            _ => {
                // Skip a whole (possibly multi-byte) character.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn detects_json() {
        assert!(Json.detect(r#"  {"a": 1} "#));
        assert!(Json.detect("[1, 2]"));
        assert!(!Json.detect("{ nope"));
        assert!(!Json.detect("plain"));
    }

    #[test]
    fn highlights_tokens() {
        assert_eq!(
            hl(
                &Json,
                r#"{"a": "b", "n": -1.5e3, "t": true, "z": null, "l": [false]}"#
            ),
            "[{|punct][\"a\"|key][:|punct] [\"b\"|string][,|punct] [\"n\"|key][:|punct] \
             [-1.5e3|number][,|punct] [\"t\"|key][:|punct] [true|literal][,|punct] \
             [\"z\"|key][:|punct] [null|literal][,|punct] [\"l\"|key][:|punct] \
             [[|punct][false|literal][]|punct][}|punct]"
        );
    }

    #[test]
    fn handles_escapes_unicode_and_garbage() {
        assert_eq!(hl(&Json, r#""a\"b""#), r#"["a\"b"|string]"#);
        assert_eq!(hl(&Json, r#""unterminated"#), r#"["unterminated|string]"#);
        assert_eq!(hl(&Json, r#""ends in \"#), r#"["ends in \|string]"#);
        assert_eq!(hl(&Json, "é nope ü"), "é nope ü");
        assert_eq!(
            hl(&Json, "{\n  \"k\" : 1\n}"),
            "[{|punct]\n  [\"k\"|key] [:|punct] [1|number]\n[}|punct]"
        );
    }
}
