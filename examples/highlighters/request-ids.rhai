//! Makes request ids (req-1a2b3c) and user mentions (@alice) stand out

fn highlight(text) {
    let spans = [];
    spans += regex_spans(text, "\\breq-[0-9a-f]+\\b", "bold black on yellow");
    spans += regex_spans(text, "@\\w+", "bold magenta");
    // Spans can also be written by hand, as maps or [start, end, style]
    // arrays. Offsets count characters, the end is exclusive.
    let todo = text.index_of("TODO");
    if todo >= 0 {
        spans.push(#{ start: todo, end: todo + 4, style: "reverse" });
    }
    spans
}
