//! Turning the viewer state into rows of terminal output.

use crate::app::{App, Mode, View};
use crate::highlight::{Highlighted, Registry};
use crate::style::{Color, RESET, Style, theme};
use crate::text::{
    Segment, Span, StyledLine, apply_spans, cut, line_width, sanitize, to_ansi, wrap,
};

/// Things outside the viewer state that the header shows.
#[derive(Clone, Debug, Default)]
pub struct Status<'a> {
    pub title: &'a str,
    pub pipe: Option<&'a str>,
    pub total_lines: usize,
    pub streaming: bool,
    pub busy: bool,
    pub tick: usize,
    pub errors: &'a [String],
}

const BAR: Style = Style::new().fg(Color::Indexed(252)).bg(Color::Indexed(236));
const BADGE: Style = Style::new().fg(Color::BLACK).bg(Color::Indexed(141)).bold();
const ACCENT: Style = Style::new().fg(Color::Indexed(141)).bold();
const HINT: Style = Style::new().fg(Color::GRAY);
const GUTTER: Style = Style::new().fg(Color::Indexed(242));
const MATCH: Style = Style::new().reverse();
const FAILED: Style = Style::new().fg(Color::RED).italic();
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub const HELP: &[(&str, &str)] = &[
    ("j ↓ Enter", "next line (prefix a count: 5j)"),
    ("k ↑", "previous line"),
    ("Space f PgDn", "next page"),
    ("b PgUp", "previous page"),
    ("d / u", "half a page down / up"),
    ("g Home", "first line (42g: go to line 42)"),
    ("G End F", "last line; keeps following streaming input"),
    ("h ← / l →", "scroll sideways (when not wrapping)"),
    ("0", "scroll back to the start of the line"),
    ("/ ?", "search forward / backward (regex, smart case)"),
    ("n / N", "next / previous match"),
    ("p", "open the highlighter picker"),
    ("Tab S-Tab", "next / previous highlighter"),
    ("+ / -", "more / fewer lines per page"),
    ("w", "toggle wrapping long lines"),
    ("#", "toggle line numbers"),
    ("o", "toggle original lines vs --pipe output"),
    ("Esc", "clear search highlighting"),
    ("q Ctrl-C", "quit"),
];

fn seg(style: Style, text: impl Into<String>) -> Segment {
    Segment::new(style, text)
}

/// Renders a full-width bar. With colors, the bar's background is extended
/// with an "erase to end of line" instead of padding spaces, so that the
/// terminal never needs to reflow the row when it gets narrower.
fn bar_row(line: StyledLine, width: usize, background: Style, color: bool) -> String {
    let line = cut(&line, 0, width);
    let mut out = to_ansi(&line, color);
    if color && line_width(&line) < width {
        out.push_str(&background.sgr());
        out.push_str("\x1b[K");
        out.push_str(RESET);
    }
    out
}

fn plain_row(line: &[Segment], width: usize, color: bool) -> String {
    to_ansi(&cut(line, 0, width), color)
}

/// Highlights one entry. Returns its styled lines and what highlighted it.
fn highlight_entry(
    registry: &Registry,
    highlighter: usize,
    text: &str,
    failed: bool,
    search: Option<&regex::Regex>,
) -> (Vec<StyledLine>, Highlighted) {
    let clean = sanitize(text);
    let result = if failed {
        Highlighted {
            spans: vec![Span::new(0, clean.text.len(), FAILED)],
            used: "error".into(),
            error: None,
        }
    } else {
        registry.highlight(highlighter, &clean)
    };
    let overlay: Vec<Span> = search
        .map(|re| {
            re.find_iter(&clean.text)
                .map(|m| Span::new(m.start(), m.end(), MATCH))
                .collect()
        })
        .unwrap_or_default();
    (apply_spans(&clean.text, &result.spans, &overlay), result)
}

/// Highlights `text` for plain (non-interactive) output.
pub fn highlight_to_string(
    registry: &Registry,
    highlighter: usize,
    text: &str,
    failed: bool,
    color: bool,
) -> String {
    let (lines, _) = highlight_entry(registry, highlighter, text, failed, None);
    lines
        .iter()
        .map(|l| to_ansi(l, color))
        .collect::<Vec<_>>()
        .join("\n")
}

struct Page {
    rows: Vec<StyledLine>,
    used: Option<String>,
    error: Option<String>,
}

fn page_rows(
    app: &App,
    view: &dyn View,
    registry: &Registry,
    highlighter: usize,
    width: usize,
    budget: usize,
    status: &Status,
) -> Page {
    let mut page = Page {
        rows: Vec::new(),
        used: None,
        error: None,
    };
    if budget == 0 {
        return page;
    }
    if view.is_empty() {
        let text = if !view.is_complete() {
            format!(
                "{} waiting for input...",
                SPINNER[status.tick % SPINNER.len()]
            )
        } else if status.total_lines > 0 {
            "(no lines left after --skip-empty)".to_string()
        } else {
            "(no input)".to_string()
        };
        page.rows.push(vec![seg(HINT.italic(), text)]);
        return page;
    }

    let end = (app.cursor + app.per_page).min(view.len());
    let gutter_width = if app.numbers {
        view.line_number(end - 1).to_string().len().max(3)
    } else {
        0
    };
    let text_width = width
        .saturating_sub(if app.numbers { gutter_width + 3 } else { 0 })
        .max(1);
    let search = app.search.as_ref().map(|s| &s.regex);
    let mut overflow = 0;

    for i in app.cursor..end {
        let (text, failed) = view.text(i, app.original);
        let (lines, result) = highlight_entry(registry, highlighter, text, failed, search);
        page.used.get_or_insert(result.used);
        if page.error.is_none() {
            page.error = result.error;
        }
        let mut first = true;
        for line in &lines {
            let parts = if app.wrap {
                wrap(line, text_width)
            } else {
                vec![cut(line, app.hscroll, text_width)]
            };
            for part in parts {
                if page.rows.len() >= budget {
                    overflow += 1;
                    continue;
                }
                let mut row = StyledLine::new();
                if app.numbers {
                    let number = if first {
                        format!("{:>gutter_width$}", view.line_number(i))
                    } else {
                        " ".repeat(gutter_width)
                    };
                    row.push(seg(if first { GUTTER.bold() } else { GUTTER }, number));
                    row.push(seg(GUTTER, " │ "));
                }
                row.extend(part);
                page.rows.push(row);
                first = false;
            }
        }
    }
    if overflow > 0 {
        let last = page.rows.last_mut().expect("budget > 0");
        *last = vec![seg(
            HINT.italic(),
            format!(
                "  ⋯ {} more rows (+/- change lines per page, w toggles wrapping)",
                overflow + 1
            ),
        )];
    }
    page
}

fn header(app: &App, view: &dyn View, status: &Status, used: Option<&str>) -> StyledLine {
    let mut parts: Vec<Segment> = vec![
        seg(BADGE, " linefren "),
        seg(BAR.bold(), format!(" {} ", status.title)),
    ];
    let more = if status.streaming { "+" } else { "" };
    if !view.is_empty() {
        let first = view.line_number(app.cursor);
        let last = view.line_number((app.cursor + app.per_page).min(view.len()) - 1);
        let position = if first == last {
            format!("line {first}/{}{more}", status.total_lines)
        } else {
            format!("lines {first}–{last}/{}{more}", status.total_lines)
        };
        parts.push(seg(BAR, format!(" {position} ")));
        if view.is_complete() && view.len() != status.total_lines {
            parts.push(seg(BAR.fg(Color::GRAY), format!("({} shown) ", view.len())));
        }
    }
    if let Some(name) = used {
        parts.push(seg(BAR.fg(Color::Indexed(141)), " ◆ "));
        parts.push(seg(BAR, format!("{name} ")));
    }
    if let Some(cmd) = status.pipe {
        parts.push(seg(BAR.fg(Color::Indexed(80)), " ⇢ "));
        let what = if app.original { "original lines" } else { cmd };
        parts.push(seg(BAR, format!("{what} ")));
    }
    let spinner = SPINNER[status.tick % SPINNER.len()];
    let activity = if app.is_waiting() {
        Some(format!(" {spinner} searching "))
    } else if status.busy {
        Some(format!(" {spinner} piping "))
    } else if app.follow {
        Some(format!(" {spinner} following "))
    } else if status.streaming {
        Some(format!(" {spinner} streaming "))
    } else {
        None
    };
    if let Some(activity) = activity {
        parts.push(seg(BAR.fg(Color::BRIGHT_GREEN), activity));
    }
    parts
}

fn hints(pairs: &[(&str, &str)]) -> StyledLine {
    let mut line = vec![seg(HINT, " ")];
    for (i, (key, desc)) in pairs.iter().enumerate() {
        if i > 0 {
            line.push(seg(HINT, "  "));
        }
        line.push(seg(ACCENT, *key));
        line.push(seg(HINT, format!(" {desc}")));
    }
    line
}

fn footer(app: &App, status: &Status, error: Option<&str>) -> StyledLine {
    match &app.mode {
        Mode::Search { input, backward } => vec![
            seg(ACCENT, if *backward { "?" } else { "/" }),
            seg(Style::new(), input.clone()),
            seg(Style::new().reverse(), " "),
        ],
        Mode::Picker { .. } => hints(&[("↑↓", "choose"), ("Enter", "apply"), ("Esc", "cancel")]),
        Mode::Help { .. } => hints(&[("j/k", "scroll"), ("any other key", "close help")]),
        Mode::Normal => {
            if let Some(message) = &app.message {
                if message.error {
                    vec![seg(theme::ERROR, format!(" ✗ {}", message.text))]
                } else {
                    vec![seg(theme::INFO, format!(" • {}", message.text))]
                }
            } else if let Some(error) = error.or(status.errors.first().map(String::as_str)) {
                vec![seg(theme::WARN, format!(" ⚠ {error}"))]
            } else {
                hints(&[
                    ("j/k", "line"),
                    ("Space/b", "page"),
                    ("g/G", "top/end"),
                    ("/", "search"),
                    ("p", "highlighter"),
                    ("H", "help"),
                    ("q", "quit"),
                ])
            }
        }
    }
}

fn picker_rows(registry: &Registry, selected: usize, rows: usize) -> Vec<StyledLine> {
    let list = registry.list();
    let name_width = list
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0);
    let first = selected.saturating_sub(rows.saturating_sub(1));
    let mut out = vec![vec![
        seg(ACCENT, " ◆ Pick a highlighter"),
        seg(HINT, " (previewed above)"),
    ]];
    for (i, (name, description)) in list.iter().enumerate().skip(first).take(rows) {
        let (marker, style) = if i == selected {
            ("▸ ", ACCENT.reverse())
        } else {
            ("  ", Style::new())
        };
        out.push(vec![
            seg(ACCENT, format!("  {marker}")),
            seg(style, format!(" {name:<name_width$} ")),
            seg(HINT, format!("  {description}")),
        ]);
    }
    out
}

fn help_rows(scroll: usize, budget: usize) -> Vec<StyledLine> {
    let key_width = HELP
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    let mut rows = vec![vec![seg(ACCENT, " Keys")]];
    rows.extend(HELP.iter().map(|(keys, desc)| {
        vec![
            seg(ACCENT, format!("   {keys:<key_width$}")),
            seg(Style::new(), format!("  {desc}")),
        ]
    }));
    let scroll = scroll.min(rows.len().saturating_sub(budget));
    rows.into_iter().skip(scroll).take(budget).collect()
}

/// Renders the whole frame: a header, the content and (unless `finished`)
/// a footer, never taller than `height - 1` rows nor wider than `width`.
#[allow(clippy::too_many_arguments)]
pub fn render(
    app: &App,
    view: &dyn View,
    registry: &Registry,
    status: &Status,
    width: usize,
    height: usize,
    color: bool,
    finished: bool,
) -> Vec<String> {
    let width = width.max(1);
    let max_rows = height.saturating_sub(1).max(3);
    let mut budget = max_rows - 1 - usize::from(!finished);

    let mut content: Vec<StyledLine> = Vec::new();
    let mut highlighter = app.highlighter;
    let mut tail: Vec<StyledLine> = Vec::new();
    match (&app.mode, finished) {
        (Mode::Help { scroll }, false) => content = help_rows(*scroll, budget),
        (Mode::Picker { selected }, false) => {
            let list_rows = registry
                .len()
                .min((budget / 2).max(2))
                .min(budget.saturating_sub(2));
            tail = picker_rows(registry, *selected, list_rows);
            budget -= tail.len().min(budget);
            highlighter = *selected;
        }
        _ => {}
    }
    let page = if matches!(app.mode, Mode::Help { .. }) && !finished {
        Page {
            rows: vec![],
            used: None,
            error: None,
        }
    } else {
        page_rows(app, view, registry, highlighter, width, budget, status)
    };
    content.extend(page.rows);
    content.extend(tail);

    let mut frame = vec![bar_row(
        header(app, view, status, page.used.as_deref()),
        width,
        BAR,
        color,
    )];
    frame.extend(content.iter().map(|row| plain_row(row, width, color)));
    if !finished {
        frame.push(plain_row(
            &footer(app, status, page.error.as_deref()),
            width,
            color,
        ));
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Settings;
    use crate::app::tests::{VecView, key};
    use crate::text::strip_ansi;
    use crossterm::event::KeyCode;

    fn app(per_page: usize) -> App {
        App::new(Settings {
            per_page,
            highlighter: 0,
            highlighters: Registry::default().len(),
            wrap: true,
            numbers: true,
            follow: false,
            has_pipe: false,
        })
    }

    fn status(total: usize) -> Status<'static> {
        Status {
            title: "app.log",
            total_lines: total,
            ..Default::default()
        }
    }

    fn plain(
        app: &App,
        view: &VecView,
        status: &Status,
        width: usize,
        height: usize,
    ) -> Vec<String> {
        render(
            app,
            view,
            &Registry::default(),
            status,
            width,
            height,
            false,
            false,
        )
    }

    #[test]
    fn renders_single_line() {
        let view = VecView::new(&["hello", "world"]);
        let frame = plain(&app(1), &view, &status(2), 80, 24);
        assert_eq!(frame.len(), 3);
        assert!(
            frame[0].starts_with(" linefren  app.log  line 1/2  ◆ auto:log"),
            "{}",
            frame[0]
        );
        assert_eq!(frame[1], "  1 │ hello");
        assert!(frame[2].contains("j/k line"));
    }

    #[test]
    fn renders_multiple_lines_and_wraps() {
        let view = VecView::new(&["aaaaaaaaaaaaaaaaaaaa", "b", "c"]);
        let mut a = app(2);
        let frame = plain(&a, &view, &status(3), 16, 24);
        assert_eq!(
            &frame[1..4],
            ["  1 │ aaaaaaaaaa", "    │ aaaaaaaaaa", "  2 │ b"]
        );
        assert!(frame[0].starts_with(" linefren  app."));
        assert!(frame[0].chars().count() <= 16);
        a.cursor = 1;
        let frame = plain(&a, &view, &status(3), 80, 24);
        assert!(frame[0].contains("lines 2–3/3"), "{}", frame[0]);
    }

    #[test]
    fn chops_and_scrolls_when_not_wrapping() {
        let view = VecView::new(&["0123456789abcdefghij"]);
        let mut a = app(1);
        a.wrap = false;
        a.numbers = false;
        assert_eq!(plain(&a, &view, &status(1), 10, 24)[1], "012345678›");
        a.hscroll = 8;
        assert_eq!(plain(&a, &view, &status(1), 10, 24)[1], "89abcdefg›");
        a.hscroll = 16;
        assert_eq!(plain(&a, &view, &status(1), 10, 24)[1], "ghij");
    }

    #[test]
    fn limits_height_and_marks_overflow() {
        let view = VecView::new(&["x".repeat(500).as_str()]);
        let frame = plain(&app(1), &view, &status(1), 20, 8);
        assert_eq!(frame.len(), 7);
        assert!(frame[5].contains("⋯"), "{frame:?}");
        assert!(frame[5].contains("more rows"));
        // Tiny terminals still get a minimal frame.
        assert_eq!(plain(&app(1), &view, &status(1), 20, 1).len(), 3);
    }

    #[test]
    fn renders_multi_line_entries_and_failures() {
        let mut view = VecView::new(&[]);
        view.entries
            .push((7, "x".into(), "{\n  \"a\": 1\n}".into(), false));
        view.entries.push((9, "y".into(), "boom".into(), true));
        let mut a = app(2);
        let frame = plain(&a, &view, &status(10), 80, 24);
        assert_eq!(
            &frame[1..5],
            ["  7 │ {", "    │   \"a\": 1", "    │ }", "  9 │ boom"]
        );
        assert!(frame[0].contains("◆ auto:json"));
        a.original = true;
        let frame = plain(&a, &view, &status(10), 80, 24);
        assert_eq!(frame[1], "  7 │ x");
        let colored = render(
            &a,
            &view,
            &Registry::default(),
            &status(10),
            80,
            24,
            true,
            false,
        );
        assert!(colored[2].contains(&FAILED.sgr()));
    }

    #[test]
    fn renders_empty_states() {
        let mut view = VecView::new(&[]);
        assert!(plain(&app(1), &view, &status(0), 80, 24)[1].contains("(no input)"));
        assert!(plain(&app(1), &view, &status(3), 80, 24)[1].contains("--skip-empty"));
        view.complete = false;
        let mut s = status(0);
        s.streaming = true;
        let frame = plain(&app(1), &view, &s, 80, 24);
        assert!(frame[1].contains("waiting for input"));
        assert!(frame[0].contains("streaming"));
    }

    #[test]
    fn header_shows_state() {
        let mut view = VecView::new(&["a", "b"]);
        view.entries[1].0 = 5;
        let mut a = app(1);
        let mut s = status(5);
        s.pipe = Some("jq .");
        s.busy = true;
        let frame = plain(&a, &view, &s, 120, 24);
        assert!(frame[0].contains("(2 shown)"));
        assert!(frame[0].contains("⇢ jq ."));
        assert!(frame[0].contains("piping"));
        s.busy = false;
        a.follow = true;
        assert!(plain(&a, &view, &s, 120, 24)[0].contains("following"));
        a.original = true;
        assert!(plain(&a, &view, &s, 120, 24)[0].contains("⇢ original lines"));
        a.follow = false;
        a.handle_key(key(KeyCode::Char('/')), &view, &[]);
        for c in "zzz".chars() {
            a.handle_key(key(KeyCode::Char(c)), &view, &[]);
        }
        view.complete = false;
        a.handle_key(key(KeyCode::Enter), &view, &[]);
        assert!(plain(&a, &view, &s, 120, 24)[0].contains("searching"));
    }

    #[test]
    fn footer_shows_messages_and_modes() {
        let view = VecView::new(&["a"]);
        let mut a = app(1);
        a.handle_key(key(KeyCode::Char('o')), &view, &[]);
        assert!(plain(&a, &view, &status(1), 80, 24)[2].contains("✗ Nothing to toggle"));
        a.handle_key(key(KeyCode::Char('+')), &view, &[]);
        assert!(plain(&a, &view, &status(1), 80, 24)[2].contains("• 2 lines per page"));
        a.handle_key(key(KeyCode::Char('?')), &view, &[]);
        a.handle_key(key(KeyCode::Char('x')), &view, &[]);
        assert_eq!(plain(&a, &view, &status(1), 80, 24)[2], "?x ");
        a.mode = Mode::Normal;
        a.message = None;
        let errors = vec!["app.log: kaputt".to_string()];
        let mut s = status(1);
        s.errors = &errors;
        assert!(plain(&a, &view, &s, 80, 24)[2].contains("⚠ app.log: kaputt"));
    }

    #[test]
    fn highlights_search_matches() {
        let view = VecView::new(&["find the needle here"]);
        let mut a = app(1);
        for c in "/needle".chars() {
            a.handle_key(key(KeyCode::Char(c)), &view, &[]);
        }
        a.handle_key(key(KeyCode::Enter), &view, &[]);
        let frame = render(
            &a,
            &view,
            &Registry::default(),
            &status(1),
            80,
            24,
            true,
            false,
        );
        assert!(
            frame[1].contains(&format!("{}needle", MATCH.sgr())),
            "{:?}",
            frame[1]
        );
    }

    #[test]
    fn renders_picker_with_preview() {
        let registry = Registry::default();
        let view = VecView::new(&[r#"{"a": 1}"#]);
        let mut a = app(1);
        let json = registry.index_of("json").unwrap();
        a.mode = Mode::Picker { selected: json };
        let frame = plain(&a, &view, &status(1), 80, 30);
        assert!(frame[0].contains("◆ json"));
        assert!(frame.iter().any(|r| r.contains("Pick a highlighter")));
        assert!(frame.iter().any(|r| r.contains("▸  json")), "{frame:#?}");
        assert!(frame.last().unwrap().contains("Enter apply"));
        // A short terminal scrolls the list to keep the selection visible.
        a.mode = Mode::Picker {
            selected: registry.len() - 1,
        };
        let frame = plain(&a, &view, &status(1), 80, 12);
        assert!(frame.len() <= 11);
        assert!(frame.iter().any(|r| r.contains("▸  strings")), "{frame:#?}");
    }

    #[test]
    fn renders_help() {
        let view = VecView::new(&["a"]);
        let mut a = app(1);
        a.mode = Mode::Help { scroll: 0 };
        let frame = plain(&a, &view, &status(1), 80, 40);
        assert!(frame[1].contains("Keys"));
        assert!(frame.iter().any(|r| r.contains("next line")));
        assert!(frame.last().unwrap().contains("close help"));
        a.mode = Mode::Help { scroll: 100 };
        let frame = plain(&a, &view, &status(1), 80, 8);
        assert_eq!(frame.len(), 7);
        assert!(frame[5].contains("quit"));
    }

    #[test]
    fn finished_frame_has_no_footer() {
        let view = VecView::new(&["a"]);
        let mut a = app(1);
        a.mode = Mode::Help { scroll: 0 };
        let frame = render(
            &a,
            &view,
            &Registry::default(),
            &status(1),
            80,
            24,
            false,
            true,
        );
        assert_eq!(frame.len(), 2);
        assert_eq!(frame[1], "  1 │ a");
    }

    #[test]
    fn colored_bars_extend_with_erase() {
        let view = VecView::new(&["a"]);
        let frame = render(
            &app(1),
            &view,
            &Registry::default(),
            &status(1),
            200,
            24,
            true,
            false,
        );
        assert!(frame[0].ends_with(&format!("{}\x1b[K{RESET}", BAR.sgr())));
        assert_eq!(strip_ansi(&frame[1]), "  1 │ a");
        // A bar exactly as wide as the terminal must not erase its last cell.
        let frame = render(
            &app(1),
            &view,
            &Registry::default(),
            &status(1),
            10,
            24,
            true,
            false,
        );
        assert!(!frame[0].contains("\x1b[K"));
    }

    #[test]
    fn hides_numbers() {
        let view = VecView::new(&["a"]);
        let mut a = app(1);
        a.numbers = false;
        assert_eq!(plain(&a, &view, &status(1), 80, 24)[1], "a");
    }

    #[test]
    fn highlights_for_plain_output() {
        let registry = Registry::default();
        let json = registry.index_of("json").unwrap();
        assert_eq!(
            highlight_to_string(&registry, json, "{\n}", false, false),
            "{\n}"
        );
        let colored = highlight_to_string(&registry, json, "{}", false, true);
        assert!(colored.contains(&theme::PUNCT.sgr()));
        assert!(highlight_to_string(&registry, json, "x", true, true).contains(&FAILED.sgr()));
    }
}
