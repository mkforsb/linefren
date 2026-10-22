//! Terminal styles: colors, attributes, SGR escape generation and parsing of
//! human-friendly style specs such as `"bold red on #202020"`.

use std::fmt::Write as _;

/// A terminal color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// One of the 256 indexed colors; 0-7 are the basic colors, 8-15 their
    /// bright variants.
    Indexed(u8),
    /// A 24-bit color.
    Rgb(u8, u8, u8),
}

impl Color {
    pub const BLACK: Color = Color::Indexed(0);
    pub const RED: Color = Color::Indexed(1);
    pub const GREEN: Color = Color::Indexed(2);
    pub const YELLOW: Color = Color::Indexed(3);
    pub const BLUE: Color = Color::Indexed(4);
    pub const MAGENTA: Color = Color::Indexed(5);
    pub const CYAN: Color = Color::Indexed(6);
    pub const WHITE: Color = Color::Indexed(7);
    pub const GRAY: Color = Color::Indexed(8);
    pub const BRIGHT_RED: Color = Color::Indexed(9);
    pub const BRIGHT_GREEN: Color = Color::Indexed(10);
    pub const BRIGHT_YELLOW: Color = Color::Indexed(11);
    pub const BRIGHT_BLUE: Color = Color::Indexed(12);
    pub const BRIGHT_MAGENTA: Color = Color::Indexed(13);
    pub const BRIGHT_CYAN: Color = Color::Indexed(14);
    pub const BRIGHT_WHITE: Color = Color::Indexed(15);

    /// Parses a color name (`red`, `bright_blue`, `gray`), a hex color
    /// (`#ff8800`, `#f80`) or a 256-color index (`208`).
    pub fn parse(s: &str) -> Option<Color> {
        let lower = s.to_ascii_lowercase().replace(['-', ' '], "_");
        const BASIC: [&str; 8] = [
            "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
        ];
        if let Some(i) = BASIC.iter().position(|n| *n == lower) {
            return Some(Color::Indexed(i as u8));
        }
        if let Some(rest) = lower
            .strip_prefix("bright_")
            .or_else(|| lower.strip_prefix("bright"))
            && let Some(i) = BASIC.iter().position(|n| *n == rest)
        {
            return Some(Color::Indexed(i as u8 + 8));
        }
        match lower.as_str() {
            "gray" | "grey" => return Some(Color::GRAY),
            "purple" => return Some(Color::MAGENTA),
            "orange" => return Some(Color::Indexed(208)),
            "pink" => return Some(Color::Indexed(213)),
            _ => {}
        }
        if let Some(hex) = lower.strip_prefix('#') {
            let expand = |c: u8| c * 16 + c;
            let digits: Option<Vec<u8>> = hex
                .chars()
                .map(|c| c.to_digit(16).map(|d| d as u8))
                .collect();
            return match digits?.as_slice() {
                [r, g, b] => Some(Color::Rgb(expand(*r), expand(*g), expand(*b))),
                [r1, r2, g1, g2, b1, b2] => {
                    Some(Color::Rgb(r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2))
                }
                _ => None,
            };
        }
        lower.parse::<u8>().ok().map(Color::Indexed)
    }

    fn write_sgr(self, out: &mut String, background: bool) {
        match self {
            Color::Indexed(i @ 0..=7) => {
                let _ = write!(out, "{}", if background { 40 } else { 30 } + i);
            }
            Color::Indexed(i @ 8..=15) => {
                let _ = write!(out, "{}", if background { 100 } else { 90 } + i - 8);
            }
            Color::Indexed(i) => {
                let _ = write!(out, "{};5;{i}", if background { 48 } else { 38 });
            }
            Color::Rgb(r, g, b) => {
                let _ = write!(out, "{};2;{r};{g};{b}", if background { 48 } else { 38 });
            }
        }
    }
}

/// A combination of colors and text attributes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
}

impl Style {
    pub const fn new() -> Style {
        Style {
            fg: None,
            bg: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
        }
    }

    pub const fn fg(mut self, color: Color) -> Style {
        self.fg = Some(color);
        self
    }

    pub const fn bg(mut self, color: Color) -> Style {
        self.bg = Some(color);
        self
    }

    pub const fn bold(mut self) -> Style {
        self.bold = true;
        self
    }

    pub const fn dim(mut self) -> Style {
        self.dim = true;
        self
    }

    pub const fn italic(mut self) -> Style {
        self.italic = true;
        self
    }

    pub const fn underline(mut self) -> Style {
        self.underline = true;
        self
    }

    pub const fn reverse(mut self) -> Style {
        self.reverse = true;
        self
    }

    pub fn is_plain(&self) -> bool {
        *self == Style::default()
    }

    /// Returns `self` with every attribute set in `other` applied on top.
    pub fn patch(mut self, other: Style) -> Style {
        self.fg = other.fg.or(self.fg);
        self.bg = other.bg.or(self.bg);
        self.bold |= other.bold;
        self.dim |= other.dim;
        self.italic |= other.italic;
        self.underline |= other.underline;
        self.reverse |= other.reverse;
        self
    }

    /// The SGR escape sequence that switches to this style from a reset
    /// state, or an empty string for the plain style.
    pub fn sgr(&self) -> String {
        if self.is_plain() {
            return String::new();
        }
        let mut codes = String::new();
        let mut push = |s: &str| {
            if !codes.is_empty() {
                codes.push(';');
            }
            codes.push_str(s);
        };
        if self.bold {
            push("1");
        }
        if self.dim {
            push("2");
        }
        if self.italic {
            push("3");
        }
        if self.underline {
            push("4");
        }
        if self.reverse {
            push("7");
        }
        for (color, background) in [(self.fg, false), (self.bg, true)] {
            if let Some(color) = color {
                let mut s = String::new();
                color.write_sgr(&mut s, background);
                push(&s);
            }
        }
        format!("\x1b[{codes}m")
    }

    /// Wraps `text` in this style's escape sequences.
    pub fn paint(&self, text: &str) -> String {
        if self.is_plain() {
            text.to_string()
        } else {
            format!("{}{text}{RESET}", self.sgr())
        }
    }

    /// Parses a style spec: whitespace/comma/`+` separated words, each being
    /// an attribute (`bold`, `dim`, `italic`, `underline`, `reverse`), a
    /// color (see [`Color::parse`]), `on` (subsequent color is background),
    /// `fg:<color>` / `bg:<color>`, or a theme class name such as `string`
    /// or `error` (see [`theme::by_name`]).
    pub fn parse(spec: &str) -> Result<Style, String> {
        let mut style = Style::default();
        let mut next_is_bg = false;
        for word in spec
            .split(|c: char| c.is_whitespace() || c == ',' || c == '+')
            .filter(|w| !w.is_empty())
        {
            let lower = word.to_ascii_lowercase();
            match lower.as_str() {
                "on" => {
                    next_is_bg = true;
                    continue;
                }
                "bold" | "b" => style.bold = true,
                "dim" | "faint" => style.dim = true,
                "italic" | "i" => style.italic = true,
                "underline" | "underlined" | "u" => style.underline = true,
                "reverse" | "inverse" => style.reverse = true,
                "plain" | "none" | "default" => {}
                _ => {
                    let (target_bg, name) = if let Some(c) = lower.strip_prefix("fg:") {
                        (false, c)
                    } else if let Some(c) = lower.strip_prefix("bg:") {
                        (true, c)
                    } else {
                        (next_is_bg, lower.as_str())
                    };
                    if let Some(color) = Color::parse(name) {
                        if target_bg {
                            style.bg = Some(color);
                        } else {
                            style.fg = Some(color);
                        }
                    } else if let Some(class) = theme::by_name(name) {
                        style = style.patch(class);
                    } else {
                        return Err(format!("unknown style word '{word}' in '{spec}'"));
                    }
                }
            }
            next_is_bg = false;
        }
        if next_is_bg {
            return Err(format!("missing background color after 'on' in '{spec}'"));
        }
        Ok(style)
    }
}

/// Resets all attributes.
pub const RESET: &str = "\x1b[0m";

/// The semantic styles used by the built-in highlighters. Rhai highlighters
/// can refer to these by name, e.g. `"key"` or `"error"`.
pub mod theme {
    use super::{Color, Style};

    pub const KEY: Style = Style::new().fg(Color::BRIGHT_BLUE);
    pub const STRING: Style = Style::new().fg(Color::GREEN);
    pub const NUMBER: Style = Style::new().fg(Color::BRIGHT_MAGENTA);
    pub const LITERAL: Style = Style::new().fg(Color::YELLOW);
    pub const PUNCT: Style = Style::new().fg(Color::GRAY);
    pub const TIMESTAMP: Style = Style::new().fg(Color::CYAN);
    pub const ERROR: Style = Style::new().fg(Color::BRIGHT_RED).bold();
    pub const WARN: Style = Style::new().fg(Color::BRIGHT_YELLOW).bold();
    pub const INFO: Style = Style::new().fg(Color::BRIGHT_GREEN);
    pub const DEBUG: Style = Style::new().fg(Color::BLUE);
    pub const TRACE: Style = Style::new().fg(Color::GRAY).italic();
    pub const ADDRESS: Style = Style::new().fg(Color::BRIGHT_CYAN);
    pub const URL: Style = Style::new().fg(Color::BLUE).underline();
    pub const PATH: Style = Style::new().fg(Color::Indexed(80));
    pub const FUNCTION: Style = Style::new().fg(Color::BRIGHT_YELLOW);
    pub const KEYWORD: Style = Style::new().fg(Color::MAGENTA).bold();
    pub const LABEL: Style = Style::new().fg(Color::Indexed(109));
    pub const ID: Style = Style::new().fg(Color::Indexed(140));
    pub const VALUE: Style = Style::new().fg(Color::BRIGHT_WHITE);
    pub const DIM: Style = Style::new().dim();

    /// All named theme classes.
    pub const CLASSES: &[(&str, Style)] = &[
        ("key", KEY),
        ("string", STRING),
        ("number", NUMBER),
        ("literal", LITERAL),
        ("punct", PUNCT),
        ("timestamp", TIMESTAMP),
        ("error", ERROR),
        ("warn", WARN),
        ("info", INFO),
        ("debug", DEBUG),
        ("trace", TRACE),
        ("address", ADDRESS),
        ("url", URL),
        ("path", PATH),
        ("function", FUNCTION),
        ("keyword", KEYWORD),
        ("label", LABEL),
        ("id", ID),
        ("value", VALUE),
        ("dim", DIM),
    ];

    /// Looks up a theme class by name.
    pub fn by_name(name: &str) -> Option<Style> {
        CLASSES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, s)| *s)
    }

    /// The style for a log level word such as `ERROR`, `warning` or `I`.
    pub fn level(word: &str) -> Option<Style> {
        match word.to_ascii_lowercase().as_str() {
            "fatal" | "crit" | "critical" | "panic" | "emerg" | "emergency" | "alert" | "error"
            | "err" | "severe" | "e" | "f" => Some(ERROR),
            "warn" | "warning" | "w" => Some(WARN),
            "info" | "information" | "notice" | "i" => Some(INFO),
            "debug" | "dbg" | "d" | "fine" => Some(DEBUG),
            "trace" | "verbose" | "t" | "v" | "finer" | "finest" => Some(TRACE),
            _ => None,
        }
    }

    /// The style for an HTTP status code.
    pub fn http_status(code: &str) -> Style {
        match code.as_bytes().first() {
            Some(b'2') => INFO,
            Some(b'3') => ADDRESS,
            Some(b'4') => WARN,
            Some(b'5') => ERROR,
            _ => NUMBER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_colors() {
        assert_eq!(Color::parse("red"), Some(Color::RED));
        assert_eq!(Color::parse("Bright_Red"), Some(Color::BRIGHT_RED));
        assert_eq!(Color::parse("bright-blue"), Some(Color::BRIGHT_BLUE));
        assert_eq!(Color::parse("brightcyan"), Some(Color::BRIGHT_CYAN));
        assert_eq!(Color::parse("grey"), Some(Color::GRAY));
        assert_eq!(Color::parse("gray"), Some(Color::GRAY));
        assert_eq!(Color::parse("purple"), Some(Color::MAGENTA));
        assert_eq!(Color::parse("orange"), Some(Color::Indexed(208)));
        assert_eq!(Color::parse("pink"), Some(Color::Indexed(213)));
        assert_eq!(Color::parse("bright_nope"), None);
        assert_eq!(Color::parse("chartreuse"), None);
    }

    #[test]
    fn parses_hex_and_indexed_colors() {
        assert_eq!(Color::parse("#ff8800"), Some(Color::Rgb(255, 136, 0)));
        assert_eq!(Color::parse("#F80"), Some(Color::Rgb(255, 136, 0)));
        assert_eq!(Color::parse("#12345"), None);
        assert_eq!(Color::parse("#gg0000"), None);
        assert_eq!(Color::parse("208"), Some(Color::Indexed(208)));
        assert_eq!(Color::parse("256"), None);
    }

    #[test]
    fn generates_sgr_sequences() {
        assert_eq!(Style::new().sgr(), "");
        assert_eq!(Style::new().fg(Color::RED).sgr(), "\x1b[31m");
        assert_eq!(Style::new().bg(Color::RED).sgr(), "\x1b[41m");
        assert_eq!(Style::new().fg(Color::BRIGHT_RED).sgr(), "\x1b[91m");
        assert_eq!(Style::new().bg(Color::BRIGHT_RED).sgr(), "\x1b[101m");
        assert_eq!(Style::new().fg(Color::Indexed(208)).sgr(), "\x1b[38;5;208m");
        assert_eq!(Style::new().bg(Color::Indexed(208)).sgr(), "\x1b[48;5;208m");
        assert_eq!(
            Style::new().fg(Color::Rgb(1, 2, 3)).sgr(),
            "\x1b[38;2;1;2;3m"
        );
        assert_eq!(
            Style::new().bg(Color::Rgb(1, 2, 3)).sgr(),
            "\x1b[48;2;1;2;3m"
        );
        let all = Style::new().bold().dim().italic().underline().reverse();
        assert_eq!(all.sgr(), "\x1b[1;2;3;4;7m");
    }

    #[test]
    fn paints_text() {
        assert_eq!(Style::new().paint("x"), "x");
        assert_eq!(Style::new().bold().paint("x"), "\x1b[1mx\x1b[0m");
    }

    #[test]
    fn patches_styles() {
        let base = Style::new().fg(Color::RED).bold();
        let over = Style::new().bg(Color::BLUE).reverse();
        let patched = base.patch(over);
        assert_eq!(patched.fg, Some(Color::RED));
        assert_eq!(patched.bg, Some(Color::BLUE));
        assert!(patched.bold && patched.reverse && !patched.dim);
        assert_eq!(
            base.patch(Style::new().fg(Color::GREEN)).fg,
            Some(Color::GREEN)
        );
    }

    #[test]
    fn parses_style_specs() {
        assert_eq!(Style::parse("").unwrap(), Style::new());
        assert_eq!(Style::parse("plain").unwrap(), Style::new());
        assert_eq!(
            Style::parse("bold red on blue").unwrap(),
            Style::new().bold().fg(Color::RED).bg(Color::BLUE)
        );
        assert_eq!(
            Style::parse("fg:#000,bg:white+italic").unwrap(),
            Style::new()
                .fg(Color::Rgb(0, 0, 0))
                .bg(Color::WHITE)
                .italic()
        );
        assert_eq!(
            Style::parse("b i u dim reverse").unwrap(),
            Style::new().bold().italic().underline().dim().reverse()
        );
        assert_eq!(
            Style::parse("faint inverse underlined").unwrap(),
            Style::new().dim().reverse().underline()
        );
        assert_eq!(Style::parse("error").unwrap(), theme::ERROR);
        assert_eq!(
            Style::parse("string underline").unwrap(),
            theme::STRING.underline()
        );
        assert!(Style::parse("blurple").unwrap_err().contains("blurple"));
        assert!(
            Style::parse("red on")
                .unwrap_err()
                .contains("missing background")
        );
    }

    #[test]
    fn theme_lookups() {
        assert_eq!(theme::by_name("KEY"), Some(theme::KEY));
        assert_eq!(theme::by_name("nope"), None);
        for (name, style) in theme::CLASSES {
            assert_eq!(theme::by_name(name), Some(*style));
        }
        assert_eq!(theme::level("ERROR"), Some(theme::ERROR));
        assert_eq!(theme::level("Warning"), Some(theme::WARN));
        assert_eq!(theme::level("notice"), Some(theme::INFO));
        assert_eq!(theme::level("DEBUG"), Some(theme::DEBUG));
        assert_eq!(theme::level("trace"), Some(theme::TRACE));
        assert_eq!(theme::level("banana"), None);
        assert_eq!(theme::http_status("200"), theme::INFO);
        assert_eq!(theme::http_status("301"), theme::ADDRESS);
        assert_eq!(theme::http_status("404"), theme::WARN);
        assert_eq!(theme::http_status("503"), theme::ERROR);
        assert_eq!(theme::http_status("-"), theme::NUMBER);
    }
}
