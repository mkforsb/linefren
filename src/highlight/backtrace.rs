//! Backtraces and stack traces from Rust, Python, Java/JVM, JavaScript and
//! Go.

use super::log::highlight_log;
use super::{Highlighter, Spans, lines_with_offsets};
use crate::style::{Style, theme};
use crate::text::Span;
use regex::Regex;
use std::sync::LazyLock;

pub struct Backtrace;

struct Rule {
    re: Regex,
    styles: Vec<Option<Style>>,
}

fn rule(re: &str, styles: &[Option<Style>]) -> Rule {
    Rule {
        re: Regex::new(re).expect("valid regex"),
        styles: styles.to_vec(),
    }
}

const E: Option<Style> = Some(theme::ERROR);
const K: Option<Style> = Some(theme::KEYWORD);
const F: Option<Style> = Some(theme::FUNCTION);
const P: Option<Style> = Some(theme::PATH);
const N: Option<Style> = Some(theme::NUMBER);
const S: Option<Style> = Some(theme::STRING);
const D: Option<Style> = Some(theme::DIM);
const L: Option<Style> = Some(theme::LABEL);

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        // Rust
        rule(
            r"^(thread) ('[^']*') (panicked) at ([^:\s]+):(\d+):(\d+):?(.*)$",
            &[K, S, E, P, N, N, None],
        ),
        rule(r"^(stack backtrace:|note: .*)$", &[D]),
        rule(r"^\s*(\d+): +(.+?)(::h[0-9a-f]{16})?$", &[N, F, D]),
        // Python
        rule(r"^(Traceback \(most recent call last\):)$", &[E]),
        rule(
            r#"^\s*(File) ("[^"]+"), (line) (\d+)(?:, (in) (.+))?$"#,
            &[L, P, L, N, L, F],
        ),
        // Java / JVM and JavaScript frames
        rule(
            r"^\s+(at) ([\w.$<>/]+)\(([^:)]+)(?::(\d+))?\)$",
            &[L, F, P, N],
        ),
        rule(
            r"^\s+(at) (?:(.+?) \()?([^\s()]+?):(\d+):(\d+)\)?$",
            &[L, F, P, N, N],
        ),
        rule(r"^\s+(at) ([^\s(]+.*)$", &[L, F]),
        rule(
            r"^\s*(\.\.\. \d+ more|\.\.\. \d+ common frames omitted)$",
            &[D],
        ),
        rule(
            r#"^(Exception in thread) ("[^"]*") ([\w.$]+)(?::\s?(.*))?$"#,
            &[K, S, E, None],
        ),
        rule(
            r"^(Caused by|Suppressed): ([\w.$]+)(?::\s?(.*))?$",
            &[K, E, None],
        ),
        // Go
        rule(r"^(panic|fatal error): (.*)$", &[E, None]),
        rule(r"^(goroutine) (\d+) \[(.+)\]:$", &[K, N, L]),
        rule(r"^\s+([^\s:]+\.go):(\d+)(?: (\+0x[0-9a-f]+))?$", &[P, N, D]),
        // Rust "at file:line:col" frame locations
        rule(r"^\s+(at) (.+?):(\d+)(?::(\d+))?$", &[L, P, N, N]),
        // Exception headlines from any language
        rule(
            r"^((?:[\w$]+\.)*[A-Z]\w*(?:Error|Exception|Exit|Interrupt|Warning|Panic|Failure))(?::\s?(.*))?$",
            &[E, None],
        ),
        rule(r"^([\w.*/()-]+)\((.*)\)$", &[F, D]),
    ]
});

static DETECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?m)Traceback \(most recent call last\)|panicked at|^stack backtrace:|^\s+at [\w.$<>/]+\(.*\)$|^\s*File ".*", line \d+|^goroutine \d+ \[|^Exception in thread|^Caused by: |^\s*\d+: +\w+::|^(?:[\w$]+\.)*[A-Z]\w*(?:Error|Exception)(?::|$)"#,
    )
    .expect("valid regex")
});

impl Highlighter for Backtrace {
    fn name(&self) -> &str {
        "backtrace"
    }

    fn description(&self) -> &str {
        "Stack traces from Rust, Python, Java, JavaScript and Go"
    }

    fn detect(&self, text: &str) -> bool {
        DETECT.is_match(text)
    }

    fn highlight(&self, text: &str) -> Result<Vec<Span>, String> {
        let mut spans = Spans::new();
        for (base, line) in lines_with_offsets(text) {
            match RULES
                .iter()
                .find_map(|r| r.re.captures(line).map(|c| (r, c)))
            {
                Some((rule, caps)) => {
                    spans.add_groups(&caps, base, &rule.styles);
                    for (i, style) in rule.styles.iter().enumerate() {
                        if let (None, Some(m)) = (style, caps.get(i + 1)) {
                            highlight_log(m.as_str(), base + m.start(), &mut spans);
                        }
                    }
                }
                None => highlight_log(line, base, &mut spans),
            }
        }
        Ok(spans.into_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::tests::hl;

    #[test]
    fn detects_backtraces() {
        for s in [
            "Traceback (most recent call last):",
            "thread 'main' panicked at src/main.rs:2:5:",
            "  File \"x.py\", line 3, in <module>",
            "\tat com.example.Foo.bar(Foo.java:10)",
            "goroutine 1 [running]:",
            "Caused by: java.io.IOException: x",
            "   3: std::rt::lang_start",
            "ValueError: invalid literal",
            "java.lang.NullPointerException",
        ] {
            assert!(Backtrace.detect(s), "{s}");
        }
        assert!(!Backtrace.detect("hello"));
        assert!(!Backtrace.detect("Error: not a class name"));
    }

    #[test]
    fn highlights_rust() {
        let trace = "thread 'main' panicked at src/main.rs:2:5:\nexplicit panic\nstack backtrace:\n   0: rust_begin_unwind::h0123456789abcdef\n             at /rustc/abc/library/std/src/panicking.rs:665:5";
        assert_eq!(
            hl(&Backtrace, trace),
            "[thread|keyword] ['main'|string] [panicked|error] at [src/main.rs|path]:[2|number]:[5|number]:\nexplicit [panic|error]\n[stack backtrace:|dim]\n   [0|number]: [rust_begin_unwind|function][::h0123456789abcdef|dim]\n             [at|label] [/rustc/abc/library/std/src/panicking.rs|path]:[665|number]:[5|number]"
        );
    }

    #[test]
    fn highlights_python() {
        let trace = "Traceback (most recent call last):\n  File \"app.py\", line 12, in main\n    run(42)\nValueError: bad value 7";
        assert_eq!(
            hl(&Backtrace, trace),
            "[Traceback (most recent call last):|error]\n  [File|label] [\"app.py\"|path], [line|label] [12|number], [in|label] [main|function]\n    run([42|number])\n[ValueError|error]: bad value [7|number]"
        );
    }

    #[test]
    fn highlights_java_and_js() {
        let trace = "Exception in thread \"main\" java.lang.IllegalStateException: boom\n\tat com.ex.Foo.bar(Foo.java:10)\n\tat com.ex.Foo.<init>(Native Method)\nCaused by: java.io.IOException\n\t... 3 more\n    at handler (/srv/app.js:4:13)\n    at /srv/x.js:1:2\n    at new Promise (<anonymous>)";
        assert_eq!(
            hl(&Backtrace, trace),
            "[Exception in thread|keyword] [\"main\"|string] [java.lang.IllegalStateException|error]: boom\n\t[at|label] [com.ex.Foo.bar|function]([Foo.java|path]:[10|number])\n\t[at|label] [com.ex.Foo.<init>|function]([Native Method|path])\n[Caused by|keyword]: [java.io.IOException|error]\n\t[... 3 more|dim]\n    [at|label] [handler|function] ([/srv/app.js|path]:[4|number]:[13|number])\n    [at|label] [/srv/x.js|path]:[1|number]:[2|number]\n    [at|label] [new Promise (<anonymous>)|function]".to_string()
        );
    }

    #[test]
    fn highlights_go() {
        let trace = "panic: runtime error: index out of range\n\ngoroutine 1 [running]:\nmain.main()\n\t/tmp/x.go:8 +0x1d\nfatal error: all goroutines are asleep";
        assert_eq!(
            hl(&Backtrace, trace),
            "[panic|error]: runtime [error|error]: index out of range\n\n[goroutine|keyword] [1|number] [[running|label]]:\n[main.main|function]()\n\t[/tmp/x.go|path]:[8|number] [+0x1d|dim]\n[fatal error|error]: all goroutines are asleep".to_string()
        );
    }
}
