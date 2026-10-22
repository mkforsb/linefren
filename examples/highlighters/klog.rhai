//! Kubernetes klog lines: I0501 12:00:00.000000  1 file.go:42] message

fn pattern() {
    "^([IWEF])(\\d{4} \\d{2}:\\d{2}:\\d{2}\\.\\d+) +(\\d+) ([^:\\]]+):(\\d+)\\] ?"
}

// Take part in `auto` detection.
fn detect(text) {
    regex_match(text, pattern())
}

fn highlight(text) {
    let level = switch text[0] {
        'I' => "info",
        'W' => "warn",
        'E' | 'F' => "error",
        _ => "",
    };
    let spans = regex_captures(text, pattern(), [level, "timestamp", "number", "path", "number"]);

    // Let the built-in generic log highlighter take care of the message.
    let start = text.index_of("] ") + 2;
    if start > 1 {
        for s in builtin("log", text.sub_string(start)) {
            spans.push(span(s.start + start, s.end + start, s.style));
        }
    }
    spans
}
