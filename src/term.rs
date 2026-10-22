//! Drawing frames in place, without taking over the screen.
//!
//! Instead of switching to the alternate screen like full-screen pagers,
//! linefren draws a small frame where the cursor is and redraws it in place
//! by moving the cursor back up to the frame's first row, the way
//! `docker build` animates its progress. Scrollback stays intact, and the
//! last frame is left behind when the viewer quits.

use crossterm::event::{self, Event};
use crossterm::terminal;
use std::io::{self, Write};
use std::time::Duration;

const SYNC_BEGIN: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";
const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";

/// The terminal as the viewer sees it.
pub trait Terminal {
    /// `(columns, rows)`.
    fn size(&self) -> (usize, usize);
    /// Replaces the previously drawn frame with `frame`.
    fn draw(&mut self, frame: &[String]) -> io::Result<()>;
    /// Waits up to `timeout` for an input event.
    fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>>;
    /// Draws the final frame and leaves it on screen.
    fn finish(&mut self, frame: &[String]) -> io::Result<()>;
}

/// Repaints a frame of rows in place.
pub struct Painter<W: Write> {
    out: W,
    rows: usize,
}

impl<W: Write> Painter<W> {
    pub fn new(out: W) -> Painter<W> {
        Painter { out, rows: 0 }
    }

    /// Draws `frame` over the previous one. The cursor is left at the end
    /// of the last row so the next paint knows where it is.
    pub fn paint(&mut self, frame: &[String]) -> io::Result<()> {
        let mut buf = String::from(SYNC_BEGIN);
        buf.push('\r');
        if self.rows > 1 {
            buf.push_str(&format!("\x1b[{}A", self.rows - 1));
        }
        buf.push_str("\x1b[J");
        buf.push_str(&frame.join("\r\n"));
        buf.push_str(SYNC_END);
        self.out.write_all(buf.as_bytes())?;
        self.out.flush()?;
        self.rows = frame.len();
        Ok(())
    }

    /// Paints `frame` one last time and moves below it.
    pub fn finish(&mut self, frame: &[String]) -> io::Result<()> {
        self.paint(frame)?;
        self.out.write_all(b"\r\n")?;
        self.out.flush()?;
        self.rows = 0;
        Ok(())
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }
}

/// The real terminal, in raw mode for as long as this value lives.
pub struct CrosstermTerminal {
    painter: Painter<io::Stdout>,
}

impl CrosstermTerminal {
    pub fn new() -> io::Result<CrosstermTerminal> {
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        stdout.write_all(HIDE_CURSOR.as_bytes())?;
        Ok(CrosstermTerminal {
            painter: Painter::new(stdout),
        })
    }
}

impl Terminal for CrosstermTerminal {
    fn size(&self) -> (usize, usize) {
        terminal::size()
            .map(|(w, h)| (w as usize, h as usize))
            .unwrap_or((80, 24))
    }

    fn draw(&mut self, frame: &[String]) -> io::Result<()> {
        self.painter.paint(frame)
    }

    fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        if event::poll(timeout)? {
            event::read().map(Some)
        } else {
            Ok(None)
        }
    }

    fn finish(&mut self, frame: &[String]) -> io::Result<()> {
        self.painter.finish(frame)
    }
}

impl Drop for CrosstermTerminal {
    fn drop(&mut self) {
        let _ = self.painter.get_mut().write_all(SHOW_CURSOR.as_bytes());
        let _ = self.painter.get_mut().flush();
        let _ = terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(frames: &[&[&str]], finish: bool) -> String {
        let mut painter = Painter::new(Vec::new());
        for frame in frames {
            let frame: Vec<String> = frame.iter().map(|s| s.to_string()).collect();
            painter.paint(&frame).unwrap();
        }
        if finish {
            painter.finish(&["done".to_string()]).unwrap();
        }
        String::from_utf8(painter.get_mut().clone()).unwrap()
    }

    #[test]
    fn first_paint_draws_in_place() {
        assert_eq!(
            painted(&[&["a", "b"]], false),
            format!("{SYNC_BEGIN}\r\x1b[Ja\r\nb{SYNC_END}")
        );
    }

    #[test]
    fn repaints_move_back_up() {
        let out = painted(&[&["a", "b", "c"], &["x"], &["y"]], false);
        let paints: Vec<&str> = out.split(SYNC_BEGIN).skip(1).collect();
        assert_eq!(paints[1], format!("\r\x1b[2A\x1b[Jx{SYNC_END}"));
        assert_eq!(paints[2], format!("\r\x1b[Jy{SYNC_END}"));
    }

    #[test]
    fn finish_moves_below_the_frame() {
        let out = painted(&[&["a", "b"]], true);
        assert!(out.ends_with(&format!("\r\x1b[1A\x1b[Jdone{SYNC_END}\r\n")));
    }

    #[test]
    fn frames_survive_a_terminal_emulator() {
        // Drive a terminal emulator to check what the user would see.
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut parser = vt100::Parser::new(size(6), size(20), 0);
        parser.process(b"$ linefren app.log\r\n");
        let mut painter = Painter::new(Vec::new());
        for frame in [
            vec!["header", "one", "footer"],
            vec!["header", "two", "2b", "footer"],
            vec!["header", "three", "footer"],
        ] {
            let frame: Vec<String> = frame.into_iter().map(String::from).collect();
            painter.paint(&frame).unwrap();
            parser.process(&std::mem::take(painter.get_mut()));
        }
        painter.finish(&["header".into(), "three".into()]).unwrap();
        parser.process(painter.get_mut());
        parser.process(b"$ ");
        assert_eq!(
            parser.screen().contents(),
            "$ linefren app.log\nheader\nthree\n$ "
        );
    }
}
