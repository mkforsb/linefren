//! Keeps the files in examples/ honest.

use linefren::highlight::script::ScriptHighlighter;
use linefren::highlight::{Highlighter, Registry};
use linefren::style::theme;
use linefren::text::sanitize;
use std::path::Path;

fn examples() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .leak()
}

fn script(name: &str) -> ScriptHighlighter {
    ScriptHighlighter::load(&examples().join("highlighters").join(name)).unwrap()
}

/// The styled pieces of `text`, as `(piece, style)` pairs.
fn pieces(h: &dyn Highlighter, text: &str) -> Vec<(String, linefren::style::Style)> {
    h.highlight(text)
        .unwrap()
        .iter()
        .map(|s| (text[s.start..s.end].to_string(), s.style))
        .collect()
}

#[test]
fn klog_example() {
    let klog = script("klog.rhai");
    assert_eq!(klog.name(), "klog");
    assert!(klog.description().starts_with("Kubernetes klog lines"));
    let line = r#"E0501 12:00:10.555555       1 controller.go:201] Failed to sync "web": timeout after 30s"#;
    assert!(klog.detect(line));
    assert!(!klog.detect("plain text"));
    let got = pieces(&klog, line);
    for expected in [
        ("E", theme::ERROR),
        ("0501 12:00:10.555555", theme::TIMESTAMP),
        ("controller.go", theme::PATH),
        ("201", theme::NUMBER),
        ("\"web\"", theme::STRING),
        ("30s", theme::NUMBER),
    ] {
        assert!(
            got.contains(&(expected.0.to_string(), expected.1)),
            "{expected:?} not in {got:?}"
        );
    }
    let info = pieces(&klog, "I0501 12:00:09.000123 1 main.go:1] ok");
    assert_eq!(info[0], ("I".to_string(), theme::INFO));
}

#[test]
fn request_ids_example() {
    let ids = script("request-ids.rhai");
    let got = pieces(&ids, "req-1a2b from @alice: TODO");
    assert_eq!(
        got.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        ["req-1a2b", "@alice", "TODO"]
    );
    assert!(got[2].1.reverse);
    assert!(pieces(&ids, "nothing to see").is_empty());
}

#[test]
fn sample_log_is_auto_detected() {
    let mut registry = Registry::builtin();
    registry.add(Box::new(script("klog.rhai")));
    let sample = std::fs::read_to_string(examples().join("sample.log")).unwrap();
    let detected: Vec<String> = sample
        .lines()
        .map(|line| registry.name(registry.detect(&sanitize(line))).to_string())
        .collect();
    assert_eq!(
        detected,
        [
            "log",
            "json",
            "logfmt",
            "apache",
            "apache",
            "syslog",
            "log",
            "json",
            "log",
            "backtrace",
            "backtrace",
            "log",
            "backtrace",
            "backtrace",
            "log",
            "apache",
            "klog",
            "klog",
            "log",
        ]
    );
}
