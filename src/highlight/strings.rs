//! Highlights quoted regions: "double", 'single' and `backtick` quotes.

use super::{Highlighter, Spans};
use crate::style::theme;
use crate::text::Span;

pub struct Strings;

impl Highlighter for Strings {
    fn name(&self) -> &str {
        "strings"
    }

    fn description(&self) -> &str {
        "Quoted \"strings\", 'strings' and `strings`"
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        quoted(text, 0, &mut spans);
        Ok(spans.into_vec())
    }
}

/// Adds spans for quoted regions of `text`. A quote only opens a string
/// when it doesn't directly follow a letter or digit (so "don't" is fine),
/// and an unterminated quote is not a string.
pub fn quoted(text: &str, base: usize, spans: &mut Spans) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        let after_word = i > 0 && chars[i - 1].1.is_alphanumeric();
        if matches!(c, '"' | '\'' | '`') && !after_word {
            let mut j = i + 1;
            while j < chars.len() && chars[j].1 != c && chars[j].1 != '\n' {
                j += if chars[j].1 == '\\' { 2 } else { 1 };
            }
            if j < chars.len() && chars[j].1 == c {
                let end = chars[j].0 + c.len_utf8();
                spans.add(base + start, base + end, theme::STRING);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn highlights_quotes() {
        assert_eq!(
            hl(&Strings, r#"say "hi \"there\"" and 'bye' or `run` ok"#),
            r#"say ["hi \"there\""|string] and ['bye'|string] or [`run`|string] ok"#
        );
    }

    #[test]
    fn ignores_apostrophes_and_unterminated() {
        assert_eq!(hl(&Strings, "don't 'stop"), "don't 'stop");
        assert_eq!(hl(&Strings, "\"a\nb\""), "\"a\nb\"");
        assert_eq!(hl(&Strings, "ünï \"cødé\""), "ünï [\"cødé\"|string]");
        assert_eq!(hl(&Strings, "x \"\\"), "x \"\\");
    }
}
