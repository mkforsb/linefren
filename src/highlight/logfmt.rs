//! logfmt: `time=2024-01-01T00:00:00Z level=info msg="hello world" n=3`.

use super::{Highlighter, Spans};
use crate::style::theme;
use crate::text::Span;
use regex::Regex;
use std::sync::LazyLock;

pub struct Logfmt;

static PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|\s)([A-Za-z_][\w.\-/]*)(=)("(?:[^"\\]|\\.)*"?|\S*)"#).expect("valid regex")
});
static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^-?\d+(?:\.\d+)?(?:[a-zA-Zµ%]{1,3})?$").expect("valid regex"));

impl Highlighter for Logfmt {
    fn name(&self) -> &str {
        "logfmt"
    }

    fn description(&self) -> &str {
        "key=value pairs (logfmt, as used by Go, Heroku, Grafana Loki...)"
    }

    fn detect(&self, text: &str) -> bool {
        let first = text.trim_start();
        let pairs = PAIR.find_iter(text).count();
        pairs >= 2 && PAIR.find(first).is_some_and(|m| m.start() == 0)
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        for caps in PAIR.captures_iter(text) {
            let key = caps[1].to_ascii_lowercase();
            let value = &caps[3];
            let value_style = if matches!(key.as_str(), "level" | "lvl" | "severity" | "loglevel") {
                theme::level(value.trim_matches('"')).unwrap_or(theme::VALUE)
            } else if matches!(key.as_str(), "time" | "ts" | "timestamp" | "t" | "at") {
                theme::TIMESTAMP
            } else if key.contains("err") {
                theme::ERROR
            } else if value.starts_with('"') {
                theme::STRING
            } else if NUMBER.is_match(value) {
                theme::NUMBER
            } else if matches!(value, "true" | "false" | "null" | "nil") {
                theme::LITERAL
            } else {
                theme::VALUE
            };
            spans.add_groups(
                &caps,
                0,
                &[Some(theme::KEY), Some(theme::PUNCT), Some(value_style)],
            );
        }
        Ok(spans.into_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn detects_logfmt() {
        assert!(Logfmt.detect("level=info msg=hi"));
        assert!(Logfmt.detect("  a=1 b=2"));
        assert!(!Logfmt.detect("a=1"));
        assert!(!Logfmt.detect("hello a=1 b=2"));
    }

    #[test]
    fn highlights_pairs() {
        assert_eq!(
            hl(
                &Logfmt,
                r#"ts=2024-01-01 level=warn msg="disk \"full\"" n=3ms ok=true err=boom who=me"#
            ),
            r#"[ts|key][=|punct][2024-01-01|timestamp] [level|key][=|punct][warn|warn] [msg|key][=|punct]["disk \"full\""|string] [n|key][=|punct][3ms|number] [ok|key][=|punct][true|literal] [err|key][=|punct][boom|error] [who|key][=|punct][me|value]"#
        );
        assert_eq!(
            hl(&Logfmt, "level=bogus"),
            "[level|key][=|punct][bogus|value]"
        );
        assert_eq!(hl(&Logfmt, "empty= x"), "[empty|key][=|punct] x");
    }
}
