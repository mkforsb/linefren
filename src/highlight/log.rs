//! A generic highlighter for free-form log lines: timestamps, levels,
//! quoted strings, URLs, IPs, UUIDs, key=value pairs, numbers and embedded
//! JSON.

use super::{Highlighter, Spans, json, strings};
use crate::style::{Style, theme};
use crate::text::Span;
use regex::Regex;
use std::sync::LazyLock;

pub struct Log;

impl Highlighter for Log {
    fn name(&self) -> &str {
        "log"
    }

    fn description(&self) -> &str {
        "Generic logs: levels, timestamps, strings, numbers, IPs, URLs, embedded JSON"
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        highlight_log(text, 0, &mut spans);
        Ok(spans.into_vec())
    }
}

macro_rules! re {
    ($name:ident, $re:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($re).expect("valid regex"));
    };
}

re!(
    TIMESTAMP,
    r"\b\d{4}[-/]\d{2}[-/]\d{2}(?:[T ]\d{1,2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z|[+-]\d{2}:?\d{2}\b)?)?|\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [ \d]\d \d{2}:\d{2}:\d{2}\b|\b\d{1,2}:\d{2}:\d{2}(?:[.,]\d+)?\b"
);
re!(
    LEVEL,
    r"(?i)\b(?:fatal|crit(?:ical)?|panic|emerg|alert|error|err|severe|warn(?:ing)?|info|notice|debug|dbg|trace|verbose)\b"
);
re!(URL, r#"\b[a-zA-Z][a-zA-Z0-9+.-]*://[^\s"'<>]+"#);
re!(
    UUID,
    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"
);
re!(IPV4, r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?\b");
re!(KEY, r"\b([A-Za-z_][\w.-]*)(=)");
re!(HEX, r"\b0x[0-9a-fA-F]+\b|\b[0-9a-f]{12,}\b");
re!(PATH, r"(?:^|[\s(=\[])((?:\.{0,2}/)?(?:[\w.-]+/)+[\w.-]+)");
re!(
    NUMBER,
    r"\b\d+(?:\.\d+)?(?:(?:ns|us|µs|ms|s|m|h|d|KiB|MiB|GiB|KB|MB|GB|kB|B)\b|%|\b)"
);
re!(
    LITERAL,
    r"\b(?:true|false|null|nil|None|True|False|undefined)\b"
);
re!(BRACKETED, r"\[[^\]\s]{1,40}\]");

/// Adds generic log spans for `text`, offset by `base`.
pub fn highlight_log(text: &str, base: usize, spans: &mut Spans) {
    // Trailing JSON payloads ("... msg {"a":1}") get the JSON treatment.
    let trimmed = text.trim_end();
    let mut prefix = text;
    if (trimmed.ends_with('}') || trimmed.ends_with(']'))
        && let Some(pos) = text.find("{\"").or_else(|| text.find("[{"))
    {
        json::tokenize(&text[pos..], base + pos, spans);
        prefix = &text[..pos];
    }

    spans.add_matches(&TIMESTAMP, prefix, base, theme::TIMESTAMP);
    for m in LEVEL.find_iter(prefix) {
        let style = theme::level(m.as_str()).unwrap_or(theme::INFO);
        spans.add(base + m.start(), base + m.end(), style);
    }
    spans.add_matches(&URL, prefix, base, theme::URL);
    strings::quoted(prefix, base, spans);
    spans.add_matches(&UUID, prefix, base, theme::ID);
    spans.add_matches(&IPV4, prefix, base, theme::ADDRESS);
    for caps in KEY.captures_iter(prefix) {
        spans.add_groups(&caps, base, &[Some(theme::KEY), Some(theme::PUNCT)]);
    }
    spans.add_matches(&HEX, prefix, base, theme::ID);
    for caps in PATH.captures_iter(prefix) {
        spans.add_groups(&caps, base, &[Some(theme::PATH)]);
    }
    spans.add_matches(&LITERAL, prefix, base, theme::LITERAL);
    spans.add_matches(&NUMBER, prefix, base, theme::NUMBER);
    spans.add_matches(&BRACKETED, prefix, base, theme::LABEL);
}

/// The style for a level word, falling back to `fallback`.
pub fn level_or(word: &str, fallback: Style) -> Style {
    theme::level(word).unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn highlights_typical_line() {
        assert_eq!(
            hl(
                &Log,
                r#"2024-05-01T12:00:00.123Z ERROR [main] failed to fetch "https://x.io/a" from 10.0.0.1:443 after 250ms"#
            ),
            r#"[2024-05-01T12:00:00.123Z|timestamp] [ERROR|error] [[main]|label] failed to fetch "[https://x.io/a|url]" from [10.0.0.1:443|address] after [250ms|number]"#
        );
    }

    #[test]
    fn highlights_levels_and_times() {
        assert_eq!(
            hl(&Log, "12:01:02 warn: x; Oct  3 01:02:03 debug trace info"),
            "[12:01:02|timestamp] [warn|warn]: x; [Oct  3 01:02:03|timestamp] [debug|debug] [trace|trace] [info|info]"
        );
        assert_eq!(
            hl(&Log, "2024/01/02 03:04:05 [notice]"),
            "[2024/01/02 03:04:05|timestamp] [[notice|info]]"
        );
    }

    #[test]
    fn numbers_need_word_boundaries() {
        assert_eq!(
            hl(&Log, "pod web-5d9f took 3d and 2.5s, v2 x9"),
            "pod web-5d9f took [3d|number] and [2.5s|number], v2 x9"
        );
    }

    #[test]
    fn highlights_values() {
        assert_eq!(
            hl(
                &Log,
                "user=bob id=123e4567-e89b-12d3-a456-426614174000 ok=true ptr=0xdeadBEEF 'q' 99% /var/log/app.log"
            ),
            "[user|key][=|punct]bob [id|key][=|punct][123e4567-e89b-12d3-a456-426614174000|id] \
             [ok|key][=|punct][true|literal] [ptr|key][=|punct][0xdeadBEEF|id] ['q'|string] [99%|number] [/var/log/app.log|path]"
        );
    }

    #[test]
    fn highlights_embedded_json() {
        assert_eq!(
            hl(&Log, r#"INFO payload {"a":1}"#),
            r#"[INFO|info] payload [{|punct]["a"|key][:|punct][1|number][}|punct]"#
        );
        assert_eq!(
            hl(&Log, "list [{}]"),
            "list [[|punct][{|punct][}|punct][]|punct]"
        );
        // Something that merely ends in a bracket is not JSON.
        assert_eq!(hl(&Log, "end [x]"), "end [[x]|label]");
    }

    #[test]
    fn level_fallback() {
        assert_eq!(level_or("nope", theme::DIM), theme::DIM);
        assert_eq!(level_or("ERR", theme::DIM), theme::ERROR);
    }
}
