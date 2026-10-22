//! The main loops: interactive viewing and plain printing.

use crate::app::{App, View};
use crate::highlight::Registry;
use crate::pipeline::Pipeline;
use crate::render::{Status, highlight_to_string, render};
use crate::source::Source;
use crate::term::Terminal;
use crossterm::event::{Event, KeyEventKind};
use std::io::{self, Write};
use std::time::{Duration, Instant};

/// How often the interactive loop checks for new input while idle.
const TICK: Duration = Duration::from_millis(50);

/// The entries of a pipeline over the lines of a source.
pub struct DataView<'a> {
    lines: &'a [String],
    pipeline: &'a Pipeline,
    complete: bool,
}

impl<'a> DataView<'a> {
    pub fn new(source: &'a Source, pipeline: &'a Pipeline) -> DataView<'a> {
        DataView {
            lines: source.lines(),
            pipeline,
            complete: source.is_done() && pipeline.is_caught_up(source.lines().len()),
        }
    }
}

impl View for DataView<'_> {
    fn len(&self) -> usize {
        self.pipeline.visible().len()
    }

    fn is_complete(&self) -> bool {
        self.complete
    }

    fn line_number(&self, i: usize) -> usize {
        self.pipeline.visible()[i] + 1
    }

    fn text(&self, i: usize, original: bool) -> (&str, bool) {
        let index = self.pipeline.visible()[i];
        if original {
            (&self.lines[index], false)
        } else {
            self.pipeline.output(self.lines, index)
        }
    }
}

/// Everything the viewer shows.
pub struct Session<'a> {
    pub source: Source,
    pub pipeline: Pipeline,
    pub registry: &'a Registry,
    pub title: String,
    pub pipe: Option<String>,
    pub color: bool,
}

/// Runs the interactive viewer until the user quits.
pub fn interactive(
    term: &mut dyn Terminal,
    session: &mut Session,
    app: &mut App,
) -> io::Result<()> {
    let start = Instant::now();
    let names: Vec<&str> = session.registry.list().iter().map(|(n, _)| *n).collect();
    let mut last_frame = Vec::new();
    loop {
        session.source.poll();
        session.pipeline.update(session.source.lines(), app.want());
        let view = DataView::new(&session.source, &session.pipeline);
        app.tick(&view);

        let (width, height) = term.size();
        let status = Status {
            title: &session.title,
            pipe: session.pipe.as_deref(),
            total_lines: session.source.lines().len(),
            streaming: !session.source.is_done(),
            busy: session.pipeline.busy(),
            tick: (start.elapsed().as_millis() / 100) as usize,
            errors: session.source.errors(),
        };
        let frame = render(
            app,
            &view,
            session.registry,
            &status,
            width,
            height,
            session.color,
            app.quit,
        );
        if app.quit {
            return term.finish(&frame);
        }
        if frame != last_frame {
            term.draw(&frame)?;
            last_frame = frame;
        }

        match term.next_event(TICK)? {
            Some(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                app.handle_key(key, &view, &names);
            }
            Some(Event::Resize(..)) => last_frame.clear(),
            _ => {}
        }
    }
}

/// Prints every entry to `out` as it becomes available, highlighted with
/// `highlighter` if given.
pub fn print(
    out: &mut dyn Write,
    session: &mut Session,
    highlighter: Option<usize>,
) -> io::Result<()> {
    let mut printed = 0;
    loop {
        session.source.poll();
        let lines = session.source.lines();
        session.pipeline.update(lines, usize::MAX);
        let visible = session.pipeline.visible();
        for &index in &visible[printed..] {
            let (text, failed) = session.pipeline.output(lines, index);
            match highlighter {
                Some(h) => writeln!(
                    out,
                    "{}",
                    highlight_to_string(session.registry, h, text, failed, true)
                )?,
                None => writeln!(out, "{text}")?,
            }
        }
        if visible.len() > printed {
            printed = visible.len();
            out.flush()?;
        }
        if session.source.is_done() && session.pipeline.is_caught_up(lines.len()) {
            return Ok(());
        }
        if !session.pipeline.wait(TICK) {
            session.source.wait(TICK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Settings;
    use crate::source::Input;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::collections::VecDeque;
    use std::io::Cursor;

    /// A scripted terminal: hands out queued events (`None` = nothing
    /// happened this tick) and records the frames drawn.
    struct FakeTerminal {
        events: VecDeque<Option<Event>>,
        frames: Vec<Vec<String>>,
        finished: Option<Vec<String>>,
        size: (usize, usize),
    }

    impl FakeTerminal {
        fn new(keys: &str) -> FakeTerminal {
            FakeTerminal {
                events: keys.chars().map(|c| Some(Event::Key(press(c)))).collect(),
                frames: Vec::new(),
                finished: None,
                size: (60, 20),
            }
        }

        fn last(&self) -> &[String] {
            self.frames.last().unwrap()
        }
    }

    fn press(c: char) -> KeyEvent {
        let code = match c {
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    impl Terminal for FakeTerminal {
        fn size(&self) -> (usize, usize) {
            self.size
        }
        fn draw(&mut self, frame: &[String]) -> io::Result<()> {
            self.frames.push(frame.to_vec());
            Ok(())
        }
        fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
            match self.events.pop_front() {
                Some(event) => {
                    if event.is_none() {
                        std::thread::sleep(timeout);
                    }
                    Ok(event)
                }
                None => Ok(Some(Event::Key(press('q')))),
            }
        }
        fn finish(&mut self, frame: &[String]) -> io::Result<()> {
            self.finished = Some(frame.to_vec());
            Ok(())
        }
    }

    fn session<'a>(
        registry: &'a Registry,
        text: &str,
        pipe: Option<&str>,
        skip_empty: bool,
    ) -> Session<'a> {
        Session {
            source: Source::spawn(vec![Input::new("test", Cursor::new(text.to_string()))]),
            pipeline: match pipe {
                Some(cmd) => Pipeline::command(cmd, skip_empty, 2),
                None => Pipeline::plain(skip_empty),
            },
            registry,
            title: "test".into(),
            pipe: pipe.map(String::from),
            color: false,
        }
    }

    fn app(registry: &Registry, per_page: usize, has_pipe: bool) -> App {
        App::new(Settings {
            per_page,
            highlighter: 0,
            highlighters: registry.len(),
            wrap: true,
            numbers: true,
            follow: false,
            has_pipe,
        })
    }

    /// Ticks until `done` holds for the session (input fully processed).
    fn settle(session: &mut Session) {
        let start = Instant::now();
        while !(session.source.is_done()
            && session.pipeline.is_caught_up(session.source.lines().len()))
        {
            session.source.wait(Duration::from_millis(10));
            session.pipeline.update(session.source.lines(), usize::MAX);
            session.pipeline.wait(Duration::from_millis(10));
            assert!(start.elapsed() < Duration::from_secs(20));
        }
    }

    #[test]
    fn navigates_and_quits() {
        let registry = Registry::default();
        let mut s = session(&registry, "one\ntwo\nthree\n", None, false);
        settle(&mut s);
        let mut a = app(&registry, 1, false);
        let mut term = FakeTerminal::new("jj");
        interactive(&mut term, &mut s, &mut a).unwrap();
        assert_eq!(term.frames[0][1], "  1 │ one");
        assert_eq!(term.last()[1], "  3 │ three");
        let finished = term.finished.unwrap();
        assert_eq!(finished.len(), 2, "no footer once finished");
        assert_eq!(finished[1], "  3 │ three");
    }

    #[test]
    fn skips_unchanged_frames_and_redraws_on_resize() {
        let registry = Registry::default();
        let mut s = session(&registry, "one\n", None, false);
        settle(&mut s);
        let mut a = app(&registry, 1, false);
        let mut term = FakeTerminal::new("");
        term.events = VecDeque::from([None, None, Some(Event::Resize(60, 20)), None]);
        interactive(&mut term, &mut s, &mut a).unwrap();
        assert_eq!(term.frames.len(), 2);
    }

    #[test]
    fn ignores_key_releases_and_other_events() {
        let registry = Registry::default();
        let mut s = session(&registry, "one\ntwo\n", None, false);
        settle(&mut s);
        let mut a = app(&registry, 1, false);
        let mut term = FakeTerminal::new("");
        let mut release = press('j');
        release.kind = KeyEventKind::Release;
        term.events = VecDeque::from([Some(Event::Key(release)), Some(Event::FocusGained)]);
        interactive(&mut term, &mut s, &mut a).unwrap();
        assert_eq!(a.cursor, 0);
    }

    #[test]
    fn pipes_and_skips_interactively() {
        let registry = Registry::default();
        let mut s = session(
            &registry,
            "{\"a\":1}\nnot json\n{\"a\":2}\n",
            Some("grep a"),
            true,
        );
        let mut a = app(&registry, 2, true);
        let mut term = FakeTerminal::new("");
        // Give the workers time to finish before quitting.
        term.events = (0..40).map(|_| None).collect();
        term.size = (100, 20);
        interactive(&mut term, &mut s, &mut a).unwrap();
        let last = term.last();
        assert_eq!(&last[1..3], ["  1 │ {\"a\":1}", "  3 │ {\"a\":2}"]);
        assert!(last[0].contains("⇢ grep a"));
    }

    #[test]
    fn prints_plain_and_highlighted() {
        let registry = Registry::default();
        let mut s = session(&registry, "a\n\nb\n", None, true);
        let mut out = Vec::new();
        print(&mut out, &mut s, None).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "a\nb\n");

        let mut s = session(&registry, "{\"k\":1}\n", None, false);
        let mut out = Vec::new();
        print(&mut out, &mut s, registry.index_of("json")).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("\x1b["), "{out:?}");
        assert_eq!(crate::text::strip_ansi(&out), "{\"k\":1}\n");
    }

    #[test]
    fn prints_piped_output() {
        let registry = Registry::default();
        let input: String = (1..=50).map(|i| format!("{i}\n")).collect();
        let mut s = session(&registry, &input, Some("grep 5"), true);
        let mut out = Vec::new();
        print(&mut out, &mut s, None).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "5\n15\n25\n35\n45\n50\n");
    }

    #[test]
    fn data_view_maps_entries() {
        let registry = Registry::default();
        let mut s = session(&registry, "x\n\ny\n", Some("tr a-z A-Z"), true);
        settle(&mut s);
        s.pipeline.update(s.source.lines(), usize::MAX);
        let view = DataView::new(&s.source, &s.pipeline);
        assert_eq!(view.len(), 2);
        assert!(view.is_complete());
        assert_eq!(view.line_number(1), 3);
        assert_eq!(view.text(1, false), ("Y", false));
        assert_eq!(view.text(1, true), ("y", false));
    }
}
