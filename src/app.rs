//! The interactive viewer's state and how keys change it. Everything here
//! is independent of the terminal, which keeps it easy to test.

use crate::text::strip_ansi;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use regex::{Regex, RegexBuilder};

/// What the viewer is looking at: the visible entries.
pub trait View {
    /// Number of entries available so far.
    fn len(&self) -> usize;
    /// Whether no more entries will arrive.
    fn is_complete(&self) -> bool;
    /// The 1-based source line number of entry `i`.
    fn line_number(&self, i: usize) -> usize;
    /// The text of entry `i` (the original line if `original` is set,
    /// otherwise the `--pipe` output), and whether it is an error message.
    fn text(&self, i: usize, original: bool) -> (&str, bool);

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Search { input: String, backward: bool },
    Picker { selected: usize },
    Help { scroll: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

#[derive(Clone, Debug)]
pub struct Search {
    pub regex: Regex,
    pub backward: bool,
}

/// A forward search that ran out of entries before the input ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingSearch {
    next: usize,
}

/// Initial settings.
#[derive(Clone, Debug)]
pub struct Settings {
    pub per_page: usize,
    pub highlighter: usize,
    pub highlighters: usize,
    pub wrap: bool,
    pub numbers: bool,
    pub follow: bool,
    pub has_pipe: bool,
}

pub struct App {
    /// Index of the first entry on the page.
    pub cursor: usize,
    pub per_page: usize,
    pub highlighter: usize,
    highlighters: usize,
    pub mode: Mode,
    /// Stick to the end of the input as it grows.
    pub follow: bool,
    pub wrap: bool,
    pub hscroll: usize,
    pub numbers: bool,
    /// Show original lines instead of `--pipe` output.
    pub original: bool,
    has_pipe: bool,
    pub search: Option<Search>,
    pending_search: Option<PendingSearch>,
    pending_goto: Option<usize>,
    pub message: Option<Message>,
    count: Option<usize>,
    pub quit: bool,
}

const HSCROLL_STEP: usize = 8;

impl App {
    pub fn new(settings: Settings) -> App {
        App {
            cursor: 0,
            per_page: settings.per_page.max(1),
            highlighter: settings.highlighter,
            highlighters: settings.highlighters.max(1),
            mode: Mode::Normal,
            follow: settings.follow,
            wrap: settings.wrap,
            hscroll: 0,
            numbers: settings.numbers,
            original: false,
            has_pipe: settings.has_pipe,
            search: None,
            pending_search: None,
            pending_goto: None,
            message: None,
            count: None,
            quit: false,
        }
    }

    /// How many entries the viewer would like to have available.
    pub fn want(&self) -> usize {
        if self.follow || self.pending_search.is_some() || self.pending_goto.is_some() {
            usize::MAX
        } else {
            self.cursor + self.per_page * 3 + 1
        }
    }

    /// Whether the viewer is waiting for entries (following, searching...).
    pub fn is_waiting(&self) -> bool {
        self.pending_search.is_some() || self.pending_goto.is_some()
    }

    fn last_page(&self, view: &dyn View) -> usize {
        view.len().saturating_sub(self.per_page)
    }

    /// Brings the state up to date with `view` after new entries arrived.
    pub fn tick(&mut self, view: &dyn View) {
        if let Some(line) = self.pending_goto {
            self.goto_line(line, view);
        }
        if let Some(pending) = self.pending_search {
            self.run_search(pending.next, false, view);
        }
        if self.follow {
            self.cursor = self.last_page(view);
            // Once the input has ended there is nothing left to follow.
            self.follow = !view.is_complete();
        }
        self.cursor = self.cursor.min(self.last_page(view));
    }

    fn take_count(&mut self) -> Option<usize> {
        self.count.take()
    }

    fn move_by(&mut self, delta: isize, view: &dyn View) {
        self.follow = false;
        self.pending_goto = None;
        let target = self.cursor.saturating_add_signed(delta);
        self.cursor = target.min(self.last_page(view));
    }

    fn goto_line(&mut self, line: usize, view: &dyn View) {
        self.follow = false;
        // Entries are ordered by line number, so binary search works.
        let (mut lo, mut hi) = (0, view.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if view.line_number(mid) < line {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo == view.len() && !view.is_complete() {
            self.pending_goto = Some(line);
            self.cursor = self.last_page(view);
        } else {
            self.pending_goto = None;
            self.cursor = lo.min(self.last_page(view));
        }
    }

    fn info(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            error: false,
        });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            error: true,
        });
    }

    pub fn handle_key(&mut self, key: KeyEvent, view: &dyn View, names: &[&str]) {
        match self.mode.clone() {
            Mode::Normal => self.normal_key(key, view, names),
            Mode::Search { input, backward } => self.search_key(key, input, backward, view),
            Mode::Picker { selected } => self.picker_key(key, selected, names),
            Mode::Help { scroll } => self.help_key(key, scroll),
        }
    }

    fn normal_key(&mut self, key: KeyEvent, view: &dyn View, names: &[&str]) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !matches!(key.code, KeyCode::Char('0'..='9')) || ctrl {
            self.message = None;
        }
        let page = self.per_page as isize;
        let half = (self.per_page / 2).max(1) as isize;
        match (key.code, ctrl) {
            (KeyCode::Char('c'), true) | (KeyCode::Char('q' | 'Q'), false) => self.quit = true,
            (KeyCode::Char(d @ '0'..='9'), false) => {
                let digit = d as usize - '0' as usize;
                match self.count {
                    None if digit == 0 => self.hscroll = 0,
                    count => {
                        self.count =
                            Some(count.unwrap_or(0).saturating_mul(10).saturating_add(digit))
                    }
                }
                return;
            }
            (KeyCode::Esc, _) => {
                self.search = None;
                self.pending_search = None;
                self.pending_goto = None;
            }
            (KeyCode::Char('j') | KeyCode::Down | KeyCode::Enter, false)
            | (KeyCode::Char('n' | 'e'), true) => {
                let n = self.take_count().unwrap_or(1) as isize;
                self.move_by(n, view);
            }
            (KeyCode::Char('k') | KeyCode::Up, false) | (KeyCode::Char('p' | 'y'), true) => {
                let n = self.take_count().unwrap_or(1) as isize;
                self.move_by(-n, view);
            }
            (KeyCode::Char(' ' | 'f') | KeyCode::PageDown, false) | (KeyCode::Char('f'), true) => {
                let n = self.take_count().unwrap_or(1) as isize;
                self.move_by(n * page, view);
            }
            (KeyCode::Char('b') | KeyCode::PageUp, false) | (KeyCode::Char('b'), true) => {
                let n = self.take_count().unwrap_or(1) as isize;
                self.move_by(-n * page, view);
            }
            (KeyCode::Char('d'), _) => self.move_by(half, view),
            (KeyCode::Char('u'), _) => self.move_by(-half, view),
            (KeyCode::Char('g' | '<') | KeyCode::Home, false) => match self.take_count() {
                Some(line) => self.goto_line(line, view),
                None => {
                    self.follow = false;
                    self.pending_goto = None;
                    self.cursor = 0;
                }
            },
            (KeyCode::Char('G' | '>' | 'F') | KeyCode::End, false) => match self.take_count() {
                Some(line) => self.goto_line(line, view),
                None => {
                    self.pending_goto = None;
                    self.cursor = self.last_page(view);
                    if !view.is_complete() {
                        self.follow = true;
                        self.info("Following input (any movement stops)");
                    }
                }
            },
            (KeyCode::Char('h') | KeyCode::Left, false) => {
                let n = self.take_count().unwrap_or(1);
                self.hscroll = self.hscroll.saturating_sub(n * HSCROLL_STEP);
            }
            (KeyCode::Char('l') | KeyCode::Right, false) => {
                if self.wrap {
                    self.info("Lines are wrapped; press w to scroll sideways instead");
                } else {
                    let n = self.take_count().unwrap_or(1);
                    self.hscroll += n * HSCROLL_STEP;
                }
            }
            (KeyCode::Char('w'), false) => {
                self.wrap = !self.wrap;
                self.hscroll = 0;
                self.info(if self.wrap {
                    "Wrapping long lines"
                } else {
                    "Chopping long lines"
                });
            }
            (KeyCode::Char('#'), false) => self.numbers = !self.numbers,
            (KeyCode::Char('o'), false) => {
                if self.has_pipe {
                    self.original = !self.original;
                    self.info(if self.original {
                        "Showing original lines"
                    } else {
                        "Showing --pipe output"
                    });
                } else {
                    self.error("Nothing to toggle: no --pipe command given");
                }
            }
            (KeyCode::Char('+' | '='), false) => {
                let n = self.take_count().unwrap_or(1);
                self.per_page = self.per_page.saturating_add(n);
                self.info(format!("{} lines per page", self.per_page));
            }
            (KeyCode::Char('-' | '_'), false) => {
                let n = self.take_count().unwrap_or(1);
                self.per_page = self.per_page.saturating_sub(n).max(1);
                self.info(format!("{} lines per page", self.per_page));
            }
            (KeyCode::Char('p'), false) => {
                self.mode = Mode::Picker {
                    selected: self.highlighter,
                }
            }
            (KeyCode::Tab, _) => {
                self.highlighter = (self.highlighter + 1) % self.highlighters;
                self.info(format!(
                    "Highlighter: {}",
                    names.get(self.highlighter).unwrap_or(&"?")
                ));
            }
            (KeyCode::BackTab, _) => {
                self.highlighter = (self.highlighter + self.highlighters - 1) % self.highlighters;
                self.info(format!(
                    "Highlighter: {}",
                    names.get(self.highlighter).unwrap_or(&"?")
                ));
            }
            (KeyCode::Char(c @ ('/' | '?')), false) => {
                self.mode = Mode::Search {
                    input: String::new(),
                    backward: c == '?',
                }
            }
            (KeyCode::Char(c @ ('n' | 'N')), false) => match &self.search {
                Some(search) => {
                    let backward = search.backward != (c == 'N');
                    let from = if backward {
                        self.cursor.checked_sub(1)
                    } else {
                        Some(self.cursor + 1)
                    };
                    match from {
                        Some(from) => self.run_search(from, backward, view),
                        None => self.not_found(),
                    }
                }
                None => self.error("No previous search"),
            },
            (KeyCode::Char('H') | KeyCode::F(1), false) => self.mode = Mode::Help { scroll: 0 },
            _ => {}
        }
        self.count = None;
    }

    fn search_key(&mut self, key: KeyEvent, mut input: String, backward: bool, view: &dyn View) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match (key.code, ctrl) {
            (KeyCode::Esc, _) | (KeyCode::Char('c'), true) => self.mode = Mode::Normal,
            (KeyCode::Backspace, _) if input.is_empty() => self.mode = Mode::Normal,
            (KeyCode::Backspace, _) => {
                input.pop();
                self.mode = Mode::Search { input, backward };
            }
            (KeyCode::Char('u'), true) => {
                self.mode = Mode::Search {
                    input: String::new(),
                    backward,
                }
            }
            (KeyCode::Enter, _) => {
                self.mode = Mode::Normal;
                if input.is_empty() {
                    match &mut self.search {
                        Some(search) => search.backward = backward,
                        None => return self.error("No previous search"),
                    }
                } else {
                    let smart_case = !input.chars().any(char::is_uppercase);
                    match RegexBuilder::new(&input)
                        .case_insensitive(smart_case)
                        .build()
                    {
                        Ok(regex) => self.search = Some(Search { regex, backward }),
                        Err(e) => {
                            let first =
                                e.to_string().lines().last().unwrap_or_default().to_string();
                            return self.error(format!("Bad pattern: {}", first.trim()));
                        }
                    }
                }
                let from = if backward {
                    self.cursor.checked_sub(1)
                } else {
                    Some(self.cursor + 1)
                };
                match from {
                    Some(from) => self.run_search(from, backward, view),
                    None => self.not_found(),
                }
            }
            (KeyCode::Char(c), false) => {
                input.push(c);
                self.mode = Mode::Search { input, backward };
            }
            _ => {}
        }
    }

    fn not_found(&mut self) {
        let pattern = self
            .search
            .as_ref()
            .map(|s| s.regex.as_str())
            .unwrap_or_default();
        self.error(format!("Pattern not found: {pattern}"));
    }

    fn run_search(&mut self, from: usize, backward: bool, view: &dyn View) {
        let Some(search) = &self.search else {
            self.pending_search = None;
            return;
        };
        let matches = |i: usize| {
            let (text, _) = view.text(i, self.original);
            if text.contains('\x1b') {
                search.regex.is_match(&strip_ansi(text))
            } else {
                search.regex.is_match(text)
            }
        };
        let found = if backward {
            (0..=from.min(view.len().saturating_sub(1)))
                .rev()
                .find(|&i| i < view.len() && matches(i))
        } else {
            (from..view.len()).find(|&i| matches(i))
        };
        self.pending_search = None;
        match found {
            Some(i) => {
                self.cursor = i.min(self.last_page(view));
                self.follow = false;
                self.message = None;
            }
            None if !backward && !view.is_complete() => {
                self.pending_search = Some(PendingSearch {
                    next: from.max(view.len()),
                });
                self.info("Searching...");
            }
            None => self.not_found(),
        }
    }

    fn picker_key(&mut self, key: KeyEvent, selected: usize, names: &[&str]) {
        let n = self.highlighters;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.mode = match (key.code, ctrl) {
            (KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab, false)
            | (KeyCode::Char('n'), true) => Mode::Picker {
                selected: (selected + 1) % n,
            },
            (KeyCode::Char('k') | KeyCode::Up | KeyCode::BackTab, false)
            | (KeyCode::Char('p'), true) => Mode::Picker {
                selected: (selected + n - 1) % n,
            },
            (KeyCode::Char('g') | KeyCode::Home, false) => Mode::Picker { selected: 0 },
            (KeyCode::Char('G') | KeyCode::End, false) => Mode::Picker { selected: n - 1 },
            (KeyCode::Enter | KeyCode::Char(' '), false) => {
                self.highlighter = selected;
                self.info(format!(
                    "Highlighter: {}",
                    names.get(selected).unwrap_or(&"?")
                ));
                Mode::Normal
            }
            (KeyCode::Esc | KeyCode::Char('q' | 'p'), false) | (KeyCode::Char('c'), true) => {
                Mode::Normal
            }
            _ => Mode::Picker { selected },
        };
    }

    fn help_key(&mut self, key: KeyEvent, scroll: usize) {
        self.mode = match key.code {
            KeyCode::Char('j') | KeyCode::Down => Mode::Help { scroll: scroll + 1 },
            KeyCode::Char('k') | KeyCode::Up => Mode::Help {
                scroll: scroll.saturating_sub(1),
            },
            _ => Mode::Normal,
        };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A simple in-memory view for tests.
    pub struct VecView {
        pub entries: Vec<(usize, String, String, bool)>,
        pub complete: bool,
    }

    impl VecView {
        pub fn new(lines: &[&str]) -> VecView {
            VecView {
                entries: lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (i + 1, l.to_string(), l.to_string(), false))
                    .collect(),
                complete: true,
            }
        }

        pub fn numbered(n: usize) -> VecView {
            let lines: Vec<String> = (1..=n).map(|i| format!("line {i}")).collect();
            VecView::new(&lines.iter().map(String::as_str).collect::<Vec<_>>())
        }
    }

    impl View for VecView {
        fn len(&self) -> usize {
            self.entries.len()
        }
        fn is_complete(&self) -> bool {
            self.complete
        }
        fn line_number(&self, i: usize) -> usize {
            self.entries[i].0
        }
        fn text(&self, i: usize, original: bool) -> (&str, bool) {
            let e = &self.entries[i];
            (if original { &e.1 } else { &e.2 }, e.3)
        }
    }

    pub fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    pub fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    const NAMES: &[&str] = &["auto", "none", "json"];

    fn app() -> App {
        App::new(Settings {
            per_page: 1,
            highlighter: 0,
            highlighters: NAMES.len(),
            wrap: true,
            numbers: true,
            follow: false,
            has_pipe: false,
        })
    }

    fn press(app: &mut App, view: &dyn View, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '\x08' => KeyCode::Backspace,
                c => KeyCode::Char(c),
            };
            app.handle_key(key(code), view, NAMES);
        }
    }

    #[test]
    fn moves_line_by_line() {
        let view = VecView::numbered(10);
        let mut a = app();
        press(&mut a, &view, "jjj");
        assert_eq!(a.cursor, 3);
        press(&mut a, &view, "k");
        assert_eq!(a.cursor, 2);
        a.handle_key(key(KeyCode::Down), &view, NAMES);
        a.handle_key(ctrl('n'), &view, NAMES);
        assert_eq!(a.cursor, 4);
        a.handle_key(key(KeyCode::Up), &view, NAMES);
        a.handle_key(ctrl('p'), &view, NAMES);
        assert_eq!(a.cursor, 2);
        press(&mut a, &view, "kkkkk");
        assert_eq!(a.cursor, 0);
        press(&mut a, &view, "99j");
        assert_eq!(a.cursor, 9);
        press(&mut a, &view, "3k");
        assert_eq!(a.cursor, 6);
    }

    #[test]
    fn pages() {
        let view = VecView::numbered(20);
        let mut a = app();
        a.per_page = 5;
        press(&mut a, &view, " ");
        assert_eq!(a.cursor, 5);
        press(&mut a, &view, "f");
        a.handle_key(key(KeyCode::PageDown), &view, NAMES);
        assert_eq!(a.cursor, 15);
        a.handle_key(ctrl('f'), &view, NAMES);
        assert_eq!(a.cursor, 15);
        press(&mut a, &view, "b");
        a.handle_key(key(KeyCode::PageUp), &view, NAMES);
        assert_eq!(a.cursor, 5);
        a.handle_key(ctrl('b'), &view, NAMES);
        assert_eq!(a.cursor, 0);
        press(&mut a, &view, "dd");
        assert_eq!(a.cursor, 4);
        a.handle_key(ctrl('u'), &view, NAMES);
        assert_eq!(a.cursor, 2);
        press(&mut a, &view, "2 ");
        assert_eq!(a.cursor, 12);
        press(&mut a, &view, "2b");
        assert_eq!(a.cursor, 2);
    }

    #[test]
    fn jumps_to_ends_and_lines() {
        let mut view = VecView::numbered(10);
        let mut a = app();
        press(&mut a, &view, "G");
        assert_eq!(a.cursor, 9);
        assert!(!a.follow);
        press(&mut a, &view, "g");
        assert_eq!(a.cursor, 0);
        a.handle_key(key(KeyCode::End), &view, NAMES);
        a.handle_key(key(KeyCode::Home), &view, NAMES);
        assert_eq!(a.cursor, 0);
        press(&mut a, &view, "7g");
        assert_eq!(a.cursor, 6);
        press(&mut a, &view, "3G");
        assert_eq!(a.cursor, 2);
        press(&mut a, &view, "99g");
        assert_eq!(a.cursor, 9);
        // With gaps (e.g. --skip-empty) the next line at or after is used.
        view.entries.retain(|e| e.0 % 2 == 0);
        press(&mut a, &view, "5g");
        assert_eq!(view.line_number(a.cursor), 6);
    }

    #[test]
    fn goto_waits_for_lines_not_loaded_yet() {
        let mut view = VecView::numbered(5);
        view.complete = false;
        let mut a = app();
        press(&mut a, &view, "8g");
        assert!(a.is_waiting());
        assert_eq!(a.want(), usize::MAX);
        assert_eq!(a.cursor, 4);
        view = VecView::numbered(9);
        view.complete = false;
        a.tick(&view);
        assert!(!a.is_waiting());
        assert_eq!(a.cursor, 7);
        // Moving cancels a pending goto.
        press(&mut a, &view, "100g");
        assert!(a.is_waiting());
        press(&mut a, &view, "k");
        assert!(!a.is_waiting());
        press(&mut a, &view, "100g");
        press(&mut a, &view, "g");
        assert!(!a.is_waiting());
        press(&mut a, &view, "100g\x1b");
        assert!(!a.is_waiting());
    }

    #[test]
    fn follows_streaming_input() {
        let mut view = VecView::numbered(5);
        view.complete = false;
        let mut a = app();
        press(&mut a, &view, "G");
        assert!(a.follow);
        assert_eq!(a.want(), usize::MAX);
        assert!(a.message.as_ref().unwrap().text.contains("Following"));
        view = VecView::numbered(8);
        view.complete = false;
        a.tick(&view);
        assert_eq!(a.cursor, 7);
        press(&mut a, &view, "k");
        assert!(!a.follow);
        press(&mut a, &view, "F");
        assert!(a.follow);
        a.handle_key(key(KeyCode::End), &view, NAMES);
        assert!(a.follow);
        view = VecView::numbered(9);
        a.tick(&view);
        assert!(!a.follow, "nothing to follow once the input has ended");
        assert_eq!(a.cursor, 8);
    }

    #[test]
    fn tick_clamps_cursor() {
        let mut a = app();
        a.cursor = 50;
        a.tick(&VecView::numbered(3));
        assert_eq!(a.cursor, 2);
        a.per_page = 5;
        a.tick(&VecView::numbered(3));
        assert_eq!(a.cursor, 0);
        assert_eq!(a.want(), 16);
    }

    #[test]
    fn scrolls_sideways_and_toggles() {
        let view = VecView::numbered(3);
        let mut a = app();
        press(&mut a, &view, "l");
        assert_eq!(a.hscroll, 0);
        assert!(a.message.as_ref().unwrap().text.contains("wrapped"));
        press(&mut a, &view, "w");
        assert!(!a.wrap);
        press(&mut a, &view, "l2l");
        a.handle_key(key(KeyCode::Right), &view, NAMES);
        assert_eq!(a.hscroll, 32);
        press(&mut a, &view, "h");
        a.handle_key(key(KeyCode::Left), &view, NAMES);
        assert_eq!(a.hscroll, 16);
        press(&mut a, &view, "0");
        assert_eq!(a.hscroll, 0);
        press(&mut a, &view, "lw");
        assert!(a.wrap);
        assert_eq!(a.hscroll, 0);
        press(&mut a, &view, "#");
        assert!(!a.numbers);
        press(&mut a, &view, "o");
        assert!(a.message.as_ref().unwrap().error);
        a.has_pipe = true;
        press(&mut a, &view, "o");
        assert!(a.original);
        press(&mut a, &view, "o");
        assert!(!a.original);
    }

    #[test]
    fn changes_lines_per_page() {
        let view = VecView::numbered(3);
        let mut a = app();
        press(&mut a, &view, "++=");
        assert_eq!(a.per_page, 4);
        press(&mut a, &view, "-");
        assert_eq!(a.per_page, 3);
        press(&mut a, &view, "9_");
        assert_eq!(a.per_page, 1);
        press(&mut a, &view, "5+");
        assert_eq!(a.per_page, 6);
        assert_eq!(a.message.as_ref().unwrap().text, "6 lines per page");
    }

    #[test]
    fn cycles_and_picks_highlighters() {
        let view = VecView::numbered(3);
        let mut a = app();
        a.handle_key(key(KeyCode::Tab), &view, NAMES);
        assert_eq!(a.highlighter, 1);
        a.handle_key(key(KeyCode::BackTab), &view, NAMES);
        a.handle_key(key(KeyCode::BackTab), &view, NAMES);
        assert_eq!(a.highlighter, 2);
        assert_eq!(a.message.as_ref().unwrap().text, "Highlighter: json");

        press(&mut a, &view, "p");
        assert_eq!(a.mode, Mode::Picker { selected: 2 });
        press(&mut a, &view, "j");
        assert_eq!(a.mode, Mode::Picker { selected: 0 });
        press(&mut a, &view, "k");
        assert_eq!(a.mode, Mode::Picker { selected: 2 });
        a.handle_key(key(KeyCode::Home), &view, NAMES);
        assert_eq!(a.mode, Mode::Picker { selected: 0 });
        press(&mut a, &view, "G");
        assert_eq!(a.mode, Mode::Picker { selected: 2 });
        a.handle_key(ctrl('p'), &view, NAMES);
        a.handle_key(key(KeyCode::Tab), &view, NAMES);
        a.handle_key(ctrl('n'), &view, NAMES);
        a.handle_key(key(KeyCode::BackTab), &view, NAMES);
        press(&mut a, &view, "xk");
        assert_eq!(a.mode, Mode::Picker { selected: 1 });
        press(&mut a, &view, "\n");
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.highlighter, 1);
        press(&mut a, &view, "pj\x1b");
        assert_eq!(a.highlighter, 1);
        press(&mut a, &view, "pjq");
        assert_eq!(a.mode, Mode::Normal);
        press(&mut a, &view, "p");
        a.handle_key(ctrl('c'), &view, NAMES);
        assert_eq!(a.mode, Mode::Normal);
        assert!(!a.quit);
    }

    #[test]
    fn searches_forward_and_backward() {
        let view = VecView::new(&[
            "alpha",
            "beta",
            "gamma",
            "Beta",
            "delta",
            "\x1b[1mbeta\x1b[0m",
        ]);
        let mut a = app();
        press(&mut a, &view, "/beta\n");
        assert_eq!(a.cursor, 1);
        press(&mut a, &view, "n");
        assert_eq!(a.cursor, 3, "smart case: lowercase matches any case");
        press(&mut a, &view, "n");
        assert_eq!(a.cursor, 5, "escape codes are ignored when searching");
        press(&mut a, &view, "n");
        assert!(a.message.as_ref().unwrap().text.contains("not found"));
        assert_eq!(a.cursor, 5);
        press(&mut a, &view, "N");
        assert_eq!(a.cursor, 3);
        press(&mut a, &view, "/Beta\n");
        assert!(
            a.message.as_ref().unwrap().error,
            "uppercase is case-sensitive"
        );
        press(&mut a, &view, "?\n");
        assert_eq!(a.cursor, 3);
        press(&mut a, &view, "n");
        assert!(a.message.as_ref().unwrap().error);
        press(&mut a, &view, "N");
        assert!(a.message.as_ref().unwrap().error);
        press(&mut a, &view, "g/a\n");
        assert_eq!(a.cursor, 1);
        press(&mut a, &view, "g?a\n");
        assert!(a.message.as_ref().unwrap().error);
        press(&mut a, &view, "gn");
        assert!(a.message.as_ref().unwrap().error);
        press(&mut a, &view, "N");
        assert_eq!(a.cursor, 1);
    }

    #[test]
    fn search_input_editing() {
        let view = VecView::new(&["one", "two", "three"]);
        let mut a = app();
        press(&mut a, &view, "/tx\x08");
        assert_eq!(
            a.mode,
            Mode::Search {
                input: "t".into(),
                backward: false
            }
        );
        a.handle_key(ctrl('u'), &view, NAMES);
        a.handle_key(key(KeyCode::Left), &view, NAMES);
        press(&mut a, &view, "hr\n");
        assert_eq!(a.cursor, 2);
        press(&mut a, &view, "/\x08");
        assert_eq!(a.mode, Mode::Normal);
        press(&mut a, &view, "/abc\x1b");
        assert_eq!(a.mode, Mode::Normal);
        press(&mut a, &view, "/x");
        a.handle_key(ctrl('c'), &view, NAMES);
        assert_eq!(a.mode, Mode::Normal);
        assert!(!a.quit);
        press(&mut a, &view, "/(\n");
        assert!(a.message.as_ref().unwrap().text.starts_with("Bad pattern"));
    }

    #[test]
    fn search_without_previous_pattern() {
        let view = VecView::numbered(3);
        let mut a = app();
        press(&mut a, &view, "n");
        assert_eq!(a.message.as_ref().unwrap().text, "No previous search");
        press(&mut a, &view, "/\n");
        assert_eq!(a.message.as_ref().unwrap().text, "No previous search");
        a.search = None;
        a.run_search(0, false, &view);
        assert!(!a.is_waiting());
    }

    #[test]
    fn search_waits_for_more_input() {
        let mut view = VecView::new(&["a", "b"]);
        view.complete = false;
        let mut a = app();
        press(&mut a, &view, "/needle\n");
        assert!(a.is_waiting());
        assert_eq!(a.message.as_ref().unwrap().text, "Searching...");
        view.entries.push((3, "c".into(), "c".into(), false));
        a.tick(&view);
        assert!(a.is_waiting());
        view.entries
            .push((4, "needle".into(), "needle".into(), false));
        a.tick(&view);
        assert!(!a.is_waiting());
        assert_eq!(a.cursor, 3);
        assert!(a.message.is_none());
        press(&mut a, &view, "/nope\n");
        assert!(a.is_waiting());
        view.complete = true;
        a.tick(&view);
        assert!(!a.is_waiting());
        assert!(a.message.as_ref().unwrap().error);
    }

    #[test]
    fn searches_original_or_piped_text() {
        let mut view = VecView::new(&["x"]);
        view.entries.push((2, "orig".into(), "piped".into(), false));
        let mut a = app();
        press(&mut a, &view, "/orig\n");
        assert!(a.message.as_ref().unwrap().error);
        a.original = true;
        press(&mut a, &view, "/orig\n");
        assert_eq!(a.cursor, 1);
    }

    #[test]
    fn help_mode() {
        let view = VecView::numbered(3);
        let mut a = app();
        press(&mut a, &view, "H");
        assert_eq!(a.mode, Mode::Help { scroll: 0 });
        press(&mut a, &view, "jjk");
        a.handle_key(key(KeyCode::Down), &view, NAMES);
        a.handle_key(key(KeyCode::Up), &view, NAMES);
        assert_eq!(a.mode, Mode::Help { scroll: 1 });
        press(&mut a, &view, "x");
        assert_eq!(a.mode, Mode::Normal);
        a.handle_key(key(KeyCode::F(1)), &view, NAMES);
        assert_eq!(a.mode, Mode::Help { scroll: 0 });
        press(&mut a, &view, "q");
        assert!(!a.quit);
    }

    #[test]
    fn quits_and_clears() {
        let view = VecView::numbered(3);
        let mut a = app();
        press(&mut a, &view, "/x\n");
        assert!(a.search.is_some());
        press(&mut a, &view, "\x1b");
        assert!(a.search.is_none() && a.message.is_none());
        press(&mut a, &view, "5");
        assert!(a.count.is_some());
        press(&mut a, &view, "#");
        assert!(a.count.is_none());
        press(&mut a, &view, "Z");
        assert!(!a.quit);
        a.handle_key(ctrl('c'), &view, NAMES);
        assert!(a.quit);
        let mut a = app();
        press(&mut a, &view, "q");
        assert!(a.quit);
    }

    #[test]
    fn empty_view_is_fine() {
        let view = VecView::new(&[]);
        assert!(view.is_empty());
        let mut a = app();
        press(&mut a, &view, "jkG g/x\nnN");
        a.tick(&view);
        assert_eq!(a.cursor, 0);
    }
}
