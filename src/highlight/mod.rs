//! Per-line highlighters and the registry that picks between them.

mod apache;
mod backtrace;
mod json;
mod log;
mod logfmt;
pub mod script;
mod strings;
mod syslog;

use crate::style::Style;
use crate::text::{Sanitized, Span};
use regex::{Captures, Regex};

pub use apache::Apache;
pub use backtrace::Backtrace;
pub use json::Json;
pub use log::Log;
pub use logfmt::Logfmt;
pub use strings::Strings;
pub use syslog::Syslog;

/// Something that can color a piece of text.
pub trait Highlighter {
    /// Short unique name, used on the command line and in the picker.
    fn name(&self) -> &str;
    /// One-line human readable description.
    fn description(&self) -> &str;
    /// Whether `auto` should choose this highlighter for `text`.
    fn detect(&self, _text: &str) -> bool {
        false
    }
    /// Whether this is a user supplied highlighter; those get to `detect`
    /// before the built-in ones.
    fn is_user(&self) -> bool {
        false
    }
    /// Produces styled byte ranges for `text`.
    fn highlight(&self, text: &str) -> Result<Vec<Span>, String>;
}

/// A builder for non-overlapping spans: the first span to claim a byte
/// range wins and later overlapping spans are dropped.
#[derive(Debug, Default)]
pub struct Spans {
    spans: Vec<Span>,
}

impl Spans {
    pub fn new() -> Spans {
        Spans::default()
    }

    /// Adds a span unless it is empty or overlaps an existing one.
    pub fn add(&mut self, start: usize, end: usize, style: Style) -> bool {
        if start >= end || self.spans.iter().any(|s| s.start < end && start < s.end) {
            return false;
        }
        self.spans.push(Span::new(start, end, style));
        true
    }

    /// Adds a span for every match of `re` in `text` (offset by `base`).
    pub fn add_matches(&mut self, re: &Regex, text: &str, base: usize, style: Style) {
        for m in re.find_iter(text) {
            self.add(base + m.start(), base + m.end(), style);
        }
    }

    /// Adds spans for capture groups: `styles[i]` styles group `i + 1`.
    pub fn add_groups(&mut self, caps: &Captures, base: usize, styles: &[Option<Style>]) {
        for (i, style) in styles.iter().enumerate() {
            if let (Some(style), Some(m)) = (style, caps.get(i + 1)) {
                self.add(base + m.start(), base + m.end(), *style);
            }
        }
    }

    /// Whether any span covers byte `pos`.
    pub fn covers(&self, pos: usize) -> bool {
        self.spans.iter().any(|s| s.start <= pos && pos < s.end)
    }

    /// The spans, sorted by position.
    pub fn into_vec(mut self) -> Vec<Span> {
        self.spans.sort_by_key(|s| s.start);
        self.spans
    }
}

/// Iterates the lines of `text` together with their byte offsets.
pub(crate) fn lines_with_offsets(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split('\n').scan(0, |pos, line| {
        let start = *pos;
        *pos += line.len() + 1;
        Some((start, line))
    })
}

/// An entry in the registry.
enum Entry {
    Auto,
    Plain,
    Ansi,
    Custom(Box<dyn Highlighter>),
}

/// The outcome of highlighting a piece of text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Highlighted {
    pub spans: Vec<Span>,
    /// The highlighter that actually did the work (useful with `auto`).
    pub used: String,
    pub error: Option<String>,
}

/// The available highlighters, in picker order.
pub struct Registry {
    entries: Vec<Entry>,
}

pub const AUTO: &str = "auto";
pub const PLAIN: &str = "none";
pub const ANSI: &str = "ansi";

impl Default for Registry {
    fn default() -> Self {
        Registry::builtin()
    }
}

impl Registry {
    /// A registry with all built-in highlighters.
    pub fn builtin() -> Registry {
        let mut registry = Registry {
            entries: vec![Entry::Auto, Entry::Plain, Entry::Ansi],
        };
        registry.add(Box::new(Log));
        registry.add(Box::new(Json));
        registry.add(Box::new(Logfmt));
        registry.add(Box::new(Apache));
        registry.add(Box::new(Syslog));
        registry.add(Box::new(Backtrace));
        registry.add(Box::new(Strings));
        registry
    }

    /// Adds a highlighter, replacing any existing one with the same name.
    pub fn add(&mut self, highlighter: Box<dyn Highlighter>) {
        let entry = Entry::Custom(highlighter);
        match self.index_of(entry_name(&entry)) {
            Some(i) => self.entries[i] = entry,
            None => self.entries.push(entry),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `(name, description)` for every entry.
    pub fn list(&self) -> Vec<(&str, &str)> {
        self.entries
            .iter()
            .map(|e| (entry_name(e), entry_description(e)))
            .collect()
    }

    pub fn name(&self, index: usize) -> &str {
        entry_name(&self.entries[index])
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        let name = match name.to_ascii_lowercase().as_str() {
            "nginx" | "clf" | "access" => "apache".to_string(),
            "plain" | "off" => PLAIN.to_string(),
            "trace" | "stacktrace" | "traceback" => "backtrace".to_string(),
            "string" | "quotes" => "strings".to_string(),
            other => other.to_string(),
        };
        self.entries.iter().position(|e| entry_name(e) == name)
    }

    /// Highlights `text` with the highlighter at `index`.
    pub fn highlight(&self, index: usize, text: &Sanitized) -> Highlighted {
        match &self.entries[index] {
            Entry::Auto => self.auto(text),
            Entry::Plain => Highlighted {
                used: PLAIN.into(),
                ..Default::default()
            },
            Entry::Ansi => Highlighted {
                spans: text.ansi.clone(),
                used: ANSI.into(),
                error: None,
            },
            Entry::Custom(h) => match h.highlight(&text.text) {
                Ok(spans) => Highlighted {
                    spans,
                    used: h.name().into(),
                    error: None,
                },
                Err(e) => Highlighted {
                    spans: vec![],
                    used: h.name().into(),
                    error: Some(e),
                },
            },
        }
    }

    /// Picks the best highlighter for `text`.
    pub fn detect(&self, text: &Sanitized) -> usize {
        if !text.ansi.is_empty() {
            return self.index_of(ANSI).expect("built in");
        }
        let customs = || {
            self.entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| match e {
                    Entry::Custom(h) => Some((i, h)),
                    _ => None,
                })
        };
        customs()
            .filter(|(_, h)| h.is_user())
            .chain(customs().filter(|(_, h)| !h.is_user()))
            .find(|(_, h)| h.detect(&text.text))
            .map(|(i, _)| i)
            .or_else(|| self.index_of("log"))
            .unwrap_or_else(|| self.index_of(PLAIN).expect("built in"))
    }

    fn auto(&self, text: &Sanitized) -> Highlighted {
        let index = self.detect(text);
        let mut result = self.highlight(index, text);
        result.used = format!("{AUTO}:{}", result.used);
        result
    }
}

fn entry_name(entry: &Entry) -> &str {
    match entry {
        Entry::Auto => AUTO,
        Entry::Plain => PLAIN,
        Entry::Ansi => ANSI,
        Entry::Custom(h) => h.name(),
    }
}

fn entry_description(entry: &Entry) -> &str {
    match entry {
        Entry::Auto => "Guess the format of each line",
        Entry::Plain => "No highlighting",
        Entry::Ansi => "Keep the colors already present in the input",
        Entry::Custom(h) => h.description(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::style::theme;
    use crate::text::sanitize;

    /// Renders spans as `[text|style]` markers for readable assertions,
    /// naming theme styles by their class.
    pub fn show(text: &str, spans: &[Span]) -> String {
        let mut out = String::new();
        let mut pos = 0;
        let mut sorted = spans.to_vec();
        sorted.sort_by_key(|s| s.start);
        for s in sorted {
            out.push_str(&text[pos..s.start]);
            let name = theme::CLASSES
                .iter()
                .find(|(_, st)| *st == s.style)
                .map(|(n, _)| n.to_string())
                .unwrap_or_else(|| format!("{:?}", s.style));
            out.push_str(&format!("[{}|{name}]", &text[s.start..s.end]));
            pos = s.end;
        }
        out.push_str(&text[pos..]);
        out
    }

    pub fn hl(h: &dyn Highlighter, text: &str) -> String {
        show(text, &h.highlight(text).unwrap())
    }

    #[test]
    fn spans_reject_overlaps_and_empties() {
        let mut spans = Spans::new();
        assert!(spans.add(5, 10, theme::KEY));
        assert!(!spans.add(3, 6, theme::KEY));
        assert!(!spans.add(9, 12, theme::KEY));
        assert!(!spans.add(6, 6, theme::KEY));
        assert!(spans.add(0, 5, theme::KEY));
        assert!(spans.add(10, 11, theme::KEY));
        assert!(spans.covers(5) && spans.covers(0) && !spans.covers(11));
        let v = spans.into_vec();
        assert_eq!(
            v.iter().map(|s| s.start).collect::<Vec<_>>(),
            vec![0, 5, 10]
        );
    }

    #[test]
    fn spans_from_regex() {
        let re = Regex::new(r"(\d+)-(\w+)").unwrap();
        let mut spans = Spans::new();
        spans.add_matches(&Regex::new(r"x").unwrap(), "axbx", 10, theme::KEY);
        let caps = re.captures("12-ab").unwrap();
        spans.add_groups(&caps, 0, &[Some(theme::NUMBER), None, Some(theme::KEY)]);
        let v = spans.into_vec();
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].start, v[0].end), (0, 2));
        assert_eq!((v[1].start, v[2].start), (11, 13));
    }

    #[test]
    fn lines_with_offsets_works() {
        let v: Vec<_> = lines_with_offsets("ab\n\ncd").collect();
        assert_eq!(v, vec![(0, "ab"), (3, ""), (4, "cd")]);
    }

    #[test]
    fn registry_lists_and_finds() {
        let r = Registry::default();
        assert!(!r.is_empty());
        let names: Vec<_> = r.list().iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(
            names,
            vec![
                "auto",
                "none",
                "ansi",
                "log",
                "json",
                "logfmt",
                "apache",
                "syslog",
                "backtrace",
                "strings"
            ]
        );
        assert_eq!(r.len(), names.len());
        for (i, n) in names.iter().enumerate() {
            assert_eq!(r.index_of(n), Some(i));
            assert_eq!(r.name(i), n);
        }
        assert_eq!(r.index_of("nginx"), r.index_of("apache"));
        assert_eq!(r.index_of("CLF"), r.index_of("apache"));
        assert_eq!(r.index_of("off"), r.index_of("none"));
        assert_eq!(r.index_of("traceback"), r.index_of("backtrace"));
        assert_eq!(r.index_of("quotes"), r.index_of("strings"));
        assert_eq!(r.index_of("nope"), None);
        assert!(r.list().iter().all(|(_, d)| !d.is_empty()));
    }

    #[test]
    fn registry_highlights_pseudo_entries() {
        let r = Registry::default();
        let text = sanitize("\x1b[31mred\x1b[0m {\"a\":1}");
        let plain = r.highlight(r.index_of("none").unwrap(), &text);
        assert!(plain.spans.is_empty());
        assert_eq!(plain.used, "none");
        let ansi = r.highlight(r.index_of("ansi").unwrap(), &text);
        assert_eq!(ansi.spans, text.ansi);
        let auto = r.highlight(0, &text);
        assert_eq!(auto.used, "auto:ansi");
    }

    #[test]
    fn registry_auto_detects_formats() {
        let r = Registry::default();
        let used = |s: &str| r.highlight(0, &sanitize(s)).used;
        assert_eq!(used(r#"{"level":"info"}"#), "auto:json");
        assert_eq!(used("level=info msg=hi"), "auto:logfmt");
        assert_eq!(
            used(r#"127.0.0.1 - - [10/Oct/2000:13:55:36 -0700] "GET / HTTP/1.0" 200 2326"#),
            "auto:apache"
        );
        assert_eq!(used("Oct 11 22:14:15 host sshd[42]: hello"), "auto:syslog");
        assert_eq!(used("Traceback (most recent call last):"), "auto:backtrace");
        assert_eq!(used("just some words"), "auto:log");
    }

    struct Failing;
    impl Highlighter for Failing {
        fn name(&self) -> &str {
            "failing"
        }
        fn description(&self) -> &str {
            "always fails"
        }
        fn detect(&self, text: &str) -> bool {
            text.contains("fail")
        }
        fn is_user(&self) -> bool {
            true
        }
        fn highlight(&self, _: &str) -> Result<Vec<Span>, String> {
            Err("boom".into())
        }
    }

    #[test]
    fn registry_custom_entries() {
        let mut r = Registry::default();
        let before = r.len();
        r.add(Box::new(Failing));
        assert_eq!(r.len(), before + 1);
        r.add(Box::new(Failing));
        assert_eq!(r.len(), before + 1);
        let i = r.index_of("failing").unwrap();
        let out = r.highlight(i, &sanitize("x"));
        assert_eq!(out.error.as_deref(), Some("boom"));
        assert_eq!(out.used, "failing");
        // User highlighters get to detect before built-in ones.
        assert_eq!(
            r.highlight(0, &sanitize(r#"{"fail":1}"#)).used,
            "auto:failing"
        );
        // Replacing a builtin keeps its position.
        struct FakeJson;
        impl Highlighter for FakeJson {
            fn name(&self) -> &str {
                "json"
            }
            fn description(&self) -> &str {
                "fake"
            }
            fn highlight(&self, _: &str) -> Result<Vec<Span>, String> {
                Ok(vec![])
            }
        }
        let json_index = r.index_of("json");
        r.add(Box::new(FakeJson));
        assert_eq!(r.index_of("json"), json_index);
        assert!(!FakeJson.detect("{}"));
        assert!(!FakeJson.is_user());
        assert_eq!(r.list()[json_index.unwrap()].1, "fake");
    }

    #[test]
    fn registry_falls_back_without_log() {
        let r = Registry {
            entries: vec![Entry::Auto, Entry::Plain, Entry::Ansi],
        };
        assert_eq!(r.highlight(0, &sanitize("x")).used, "auto:none");
    }
}
