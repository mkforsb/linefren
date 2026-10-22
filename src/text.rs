//! Text plumbing: turning raw (possibly escape-ridden) input into clean text,
//! applying highlight spans to it and laying the result out in terminal
//! columns.

use crate::style::{Color, RESET, Style, theme};
use unicode_width::UnicodeWidthChar;

/// A styled byte range of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

impl Span {
    pub fn new(start: usize, end: usize, style: Style) -> Span {
        Span { start, end, style }
    }
}

/// Text that is safe to print, plus whatever SGR styling the original input
/// carried (e.g. from `grep --color=always`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sanitized {
    pub text: String,
    pub ansi: Vec<Span>,
}

/// Strips escape sequences from `raw` (remembering SGR colors as spans),
/// expands tabs and makes other control characters visible as `^X`.
pub fn sanitize(raw: &str) -> Sanitized {
    let mut out = String::with_capacity(raw.len());
    let mut ansi = Vec::new();
    let mut current = Style::default();
    let mut current_start = 0;
    let mut col = 0;
    let mut chars = raw.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut finisher = None;
                    for n in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&n) {
                            finisher = Some(n);
                            break;
                        }
                        params.push(n);
                    }
                    if finisher == Some('m') {
                        let next = apply_sgr(current, &params);
                        if next != current {
                            if !current.is_plain() && out.len() > current_start {
                                ansi.push(Span::new(current_start, out.len(), current));
                            }
                            current = next;
                            current_start = out.len();
                        }
                    }
                }
                Some(']') => {
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                }
                _ => {}
            },
            '\n' => {
                out.push('\n');
                col = 0;
            }
            '\t' => {
                let n = 8 - col % 8;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\r' => {}
            c if c.is_control() => {
                if (c as u32) < 0x20 {
                    out.push('^');
                    out.push((c as u8 + 0x40) as char);
                    col += 2;
                } else if c == '\x7f' {
                    out.push_str("^?");
                    col += 2;
                } else {
                    out.push('\u{fffd}');
                    col += 1;
                }
            }
            c => {
                out.push(c);
                col += c.width().unwrap_or(0);
            }
        }
    }
    if !current.is_plain() && out.len() > current_start {
        ansi.push(Span::new(current_start, out.len(), current));
    }
    Sanitized { text: out, ansi }
}

fn apply_sgr(mut style: Style, params: &str) -> Style {
    let codes: Vec<u16> = params
        .split([';', ':'])
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let mut i = 0;
    while i < codes.len() {
        match codes[i] {
            0 => style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            7 => style.reverse = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            23 => style.italic = false,
            24 => style.underline = false,
            27 => style.reverse = false,
            c @ 30..=37 => style.fg = Some(Color::Indexed((c - 30) as u8)),
            39 => style.fg = None,
            c @ 40..=47 => style.bg = Some(Color::Indexed((c - 40) as u8)),
            49 => style.bg = None,
            c @ 90..=97 => style.fg = Some(Color::Indexed((c - 90 + 8) as u8)),
            c @ 100..=107 => style.bg = Some(Color::Indexed((c - 100 + 8) as u8)),
            c @ (38 | 48) => {
                let color = match codes.get(i + 1) {
                    Some(5) => {
                        let color = codes.get(i + 2).map(|&n| Color::Indexed(n as u8));
                        i += 2;
                        color
                    }
                    Some(2) => {
                        let rgb = codes.get(i + 2..i + 5);
                        i += 4;
                        rgb.map(|v| Color::Rgb(v[0] as u8, v[1] as u8, v[2] as u8))
                    }
                    _ => None,
                };
                if c == 38 {
                    style.fg = color;
                } else {
                    style.bg = color;
                }
            }
            _ => {}
        }
        i += 1;
    }
    style
}

/// A run of identically styled text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub style: Style,
    pub text: String,
}

impl Segment {
    pub fn new(style: Style, text: impl Into<String>) -> Segment {
        Segment {
            style,
            text: text.into(),
        }
    }
}

/// One line of styled text (no newlines).
pub type StyledLine = Vec<Segment>;

/// Splits `text` into styled lines. `highlight` spans are applied
/// first-come-first-served (earlier spans win where they overlap), then the
/// `overlay` spans (e.g. search matches) are patched on top.
pub fn apply_spans(text: &str, highlight: &[Span], overlay: &[Span]) -> Vec<StyledLine> {
    let len = text.len();
    let mut styles = vec![Style::default(); len];
    let mut taken = vec![false; len];
    for span in highlight {
        for i in span.start.min(len)..span.end.min(len) {
            if !taken[i] {
                styles[i] = span.style;
                taken[i] = true;
            }
        }
    }
    for span in overlay {
        for style in &mut styles[span.start.min(len)..span.end.min(len)] {
            *style = style.patch(span.style);
        }
    }

    let mut lines = vec![StyledLine::new()];
    for (i, c) in text.char_indices() {
        if c == '\n' {
            lines.push(StyledLine::new());
            continue;
        }
        let line = lines.last_mut().expect("never empty");
        match line.last_mut() {
            Some(seg) if seg.style == styles[i] => seg.text.push(c),
            _ => line.push(Segment::new(styles[i], c)),
        }
    }
    lines
}

/// The display width of a styled line in terminal columns.
pub fn line_width(line: &[Segment]) -> usize {
    line.iter().map(|s| str_width(&s.text)).sum()
}

/// The display width of a string in terminal columns.
pub fn str_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

fn push_char(line: &mut StyledLine, style: Style, c: char) {
    match line.last_mut() {
        Some(seg) if seg.style == style => seg.text.push(c),
        _ => line.push(Segment::new(style, c)),
    }
}

/// Soft-wraps a styled line into rows of at most `width` columns. Always
/// returns at least one row.
pub fn wrap(line: &[Segment], width: usize) -> Vec<StyledLine> {
    let width = width.max(1);
    let mut rows = vec![StyledLine::new()];
    let mut col = 0;
    for seg in line {
        for c in seg.text.chars() {
            let w = c.width().unwrap_or(0);
            if col + w > width && col > 0 {
                rows.push(StyledLine::new());
                col = 0;
            }
            push_char(rows.last_mut().expect("never empty"), seg.style, c);
            col += w;
        }
    }
    rows
}

/// Cuts the columns `offset..offset + width` out of a styled line. If the
/// line continues past the cut, the last column becomes a `›` marker.
pub fn cut(line: &[Segment], offset: usize, width: usize) -> StyledLine {
    let overflows = line_width(line) > offset + width;
    let room = if overflows {
        width.saturating_sub(1)
    } else {
        width
    };
    let mut out = StyledLine::new();
    let mut col = 0;
    let mut used = 0;
    'outer: for seg in line {
        for c in seg.text.chars() {
            let w = c.width().unwrap_or(0);
            let start = col;
            col += w;
            if start < offset {
                continue;
            }
            if used + w > room {
                break 'outer;
            }
            push_char(&mut out, seg.style, c);
            used += w;
        }
    }
    if overflows && width > 0 {
        out.extend(std::iter::repeat_n(
            Segment::new(Style::default(), " "),
            room - used,
        ));
        out.push(Segment::new(theme::PUNCT, "›"));
    }
    out
}

/// Pads a styled line with `style`d spaces up to `width` columns.
pub fn pad(mut line: StyledLine, width: usize, style: Style) -> StyledLine {
    let w = line_width(&line);
    if w < width {
        line.push(Segment::new(style, " ".repeat(width - w)));
    }
    line
}

/// Renders a styled line as a string, with SGR escapes if `color` is set.
pub fn to_ansi(line: &[Segment], color: bool) -> String {
    let mut out = String::new();
    for seg in line {
        if color && !seg.style.is_plain() {
            out.push_str(&seg.style.sgr());
            out.push_str(&seg.text);
            out.push_str(RESET);
        } else {
            out.push_str(&seg.text);
        }
    }
    out
}

/// Removes SGR (and other CSI) escape sequences from a string.
pub fn strip_ansi(s: &str) -> String {
    sanitize(s).text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[StyledLine]) -> Vec<String> {
        lines.iter().map(|l| to_ansi(l, false)).collect()
    }

    #[test]
    fn sanitize_passes_plain_text_through() {
        let s = sanitize("hello wörld");
        assert_eq!(s.text, "hello wörld");
        assert!(s.ansi.is_empty());
    }

    #[test]
    fn sanitize_extracts_sgr_spans() {
        let s = sanitize("a\x1b[1;31mbad\x1b[0m ok \x1b[32mgood\x1b[m");
        assert_eq!(s.text, "abad ok good");
        assert_eq!(
            s.ansi,
            vec![
                Span::new(1, 4, Style::new().bold().fg(Color::RED)),
                Span::new(8, 12, Style::new().fg(Color::GREEN)),
            ]
        );
    }

    #[test]
    fn sanitize_handles_unterminated_style() {
        let s = sanitize("\x1b[4mrest");
        assert_eq!(s.ansi, vec![Span::new(0, 4, Style::new().underline())]);
    }

    #[test]
    fn sanitize_handles_extended_colors_and_resets() {
        let s = sanitize(
            "\x1b[38;5;208;48;2;1;2;3mX\x1b[39;49;1mY\x1b[22;3;7;2mZ\x1b[23;24;27;4;95;105mW",
        );
        assert_eq!(s.text, "XYZW");
        assert_eq!(
            s.ansi[0].style,
            Style::new().fg(Color::Indexed(208)).bg(Color::Rgb(1, 2, 3))
        );
        assert_eq!(s.ansi[1].style, Style::new().bold());
        assert_eq!(s.ansi[2].style, Style::new().italic().reverse().dim());
        assert_eq!(
            s.ansi[3].style,
            Style::new()
                .dim()
                .underline()
                .fg(Color::BRIGHT_MAGENTA)
                .bg(Color::BRIGHT_MAGENTA)
        );
        // Background basic colors and malformed extended colors.
        let s = sanitize("\x1b[44mA\x1b[38;9mB\x1b[38;2;1mC");
        assert_eq!(s.ansi[0].style, Style::new().bg(Color::BLUE));
        assert_eq!(s.ansi.len(), 1);
    }

    #[test]
    fn sanitize_drops_other_escapes() {
        let s =
            sanitize("a\x1b[2Kb\x1b]0;title\x07c\x1b]8;;http://x\x1b\\d\x1b(Be\x1b]unterminated");
        assert_eq!(s.text, "abcde");
        assert!(s.ansi.is_empty());
        assert_eq!(sanitize("x\x1b").text, "x");
        assert_eq!(sanitize("x\x1b]a\x1bb").text, "xb");
    }

    #[test]
    fn sanitize_expands_tabs_and_shows_controls() {
        assert_eq!(sanitize("a\tb").text, "a       b");
        assert_eq!(sanitize("abcdefgh\tx").text, "abcdefgh        x");
        assert_eq!(sanitize("x\n\ty").text, "x\n        y");
        assert_eq!(sanitize("é\tx").text, "é       x");
        assert_eq!(sanitize("a\x01b\x7fc\u{85}d\re").text, "a^Ab^?c\u{fffd}de");
    }

    #[test]
    fn apply_spans_groups_and_splits_lines() {
        let red = Style::new().fg(Color::RED);
        let rev = Style::new().reverse();
        let lines = apply_spans(
            "ab\ncd",
            &[Span::new(1, 4, red), Span::new(0, 2, Style::new().bold())],
            &[Span::new(3, 5, rev), Span::new(4, 99, rev)],
        );
        assert_eq!(
            lines,
            vec![
                vec![
                    Segment::new(Style::new().bold(), "a"),
                    Segment::new(red, "b")
                ],
                vec![Segment::new(red.reverse(), "c"), Segment::new(rev, "d")],
            ]
        );
        assert_eq!(apply_spans("", &[], &[]), vec![StyledLine::new()]);
    }

    #[test]
    fn widths() {
        assert_eq!(str_width("abc"), 3);
        assert_eq!(str_width("日本"), 4);
        let line = vec![
            Segment::new(Style::new(), "ab"),
            Segment::new(Style::new(), "日"),
        ];
        assert_eq!(line_width(&line), 4);
    }

    #[test]
    fn wraps_lines() {
        let red = Style::new().fg(Color::RED);
        let line = vec![Segment::new(Style::new(), "abc"), Segment::new(red, "defg")];
        let rows = wrap(&line, 3);
        assert_eq!(plain(&rows), vec!["abc", "def", "g"]);
        assert_eq!(rows[1], vec![Segment::new(red, "def")]);
        assert_eq!(plain(&wrap(&[], 5)), vec![""]);
        assert_eq!(plain(&wrap(&line, 0)).len(), 7);
        // Wide characters never get split.
        let wide = vec![Segment::new(Style::new(), "a日本")];
        assert_eq!(plain(&wrap(&wide, 2)), vec!["a", "日", "本"]);
    }

    #[test]
    fn cuts_lines() {
        let line = vec![Segment::new(Style::new(), "abcdef")];
        assert_eq!(to_ansi(&cut(&line, 0, 10), false), "abcdef");
        assert_eq!(to_ansi(&cut(&line, 0, 6), false), "abcdef");
        assert_eq!(to_ansi(&cut(&line, 0, 4), false), "abc›");
        assert_eq!(to_ansi(&cut(&line, 2, 3), false), "cd›");
        assert_eq!(to_ansi(&cut(&line, 4, 3), false), "ef");
        assert_eq!(to_ansi(&cut(&line, 9, 3), false), "");
        assert_eq!(to_ansi(&cut(&line, 0, 0), false), "");
        let wide = vec![Segment::new(Style::new(), "日本語")];
        assert_eq!(to_ansi(&cut(&wide, 0, 4), false), "日 ›");
        assert_eq!(to_ansi(&cut(&wide, 1, 4), false), "本 ›");
    }

    #[test]
    fn pads_lines() {
        let line = vec![Segment::new(Style::new(), "ab")];
        assert_eq!(to_ansi(&pad(line.clone(), 4, Style::new()), false), "ab  ");
        assert_eq!(to_ansi(&pad(line, 1, Style::new()), false), "ab");
    }

    #[test]
    fn renders_ansi() {
        let line = vec![
            Segment::new(Style::new(), "a"),
            Segment::new(Style::new().bold(), "b"),
        ];
        assert_eq!(to_ansi(&line, true), "a\x1b[1mb\x1b[0m");
        assert_eq!(to_ansi(&line, false), "ab");
        assert_eq!(strip_ansi("a\x1b[1mb\x1b[0m"), "ab");
    }
}
