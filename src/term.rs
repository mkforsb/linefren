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

/// Repaints a frame of rows in place, rewriting only the rows that changed.
pub struct Painter<W: Write> {
    out: W,
    /// The frame on screen. The cursor is on its last row.
    last: Vec<String>,
    /// Whether the next paint must clear and redraw every row.
    full: bool,
}

impl<W: Write> Painter<W> {
    pub fn new(out: W) -> Painter<W> {
        Painter {
            out,
            last: Vec::new(),
            full: true,
        }
    }

    /// Draws `frame` over the previous one. The cursor is left on the last
    /// row so the next paint knows where it is.
    ///
    /// Rows that match the previous frame are skipped, so a spinner tick
    /// rewrites one row instead of the whole frame and nothing is ever
    /// blanked, even on terminals that ignore synchronized updates.
    pub fn paint(&mut self, frame: &[String]) -> io::Result<()> {
        let mut buf = String::from(SYNC_BEGIN);
        buf.push('\r');
        if self.last.len() > 1 {
            buf.push_str(&format!("\x1b[{}A", self.last.len() - 1));
        }
        if self.full || frame.is_empty() {
            buf.push_str("\x1b[J");
            buf.push_str(&frame.join("\r\n"));
        } else {
            for (i, row) in frame.iter().enumerate() {
                if i > 0 {
                    // Moving down within the old frame must not scroll;
                    // below it, a newline makes room when needed.
                    buf.push_str(if i < self.last.len() {
                        "\x1b[1B"
                    } else {
                        "\r\n"
                    });
                }
                if self.last.get(i) != Some(row) {
                    // Erasing the whole row rather than its tail keeps the
                    // bars' own erase-line fills and never eats the last
                    // character of a full-width row.
                    buf.push_str("\r\x1b[2K");
                    buf.push_str(row);
                }
            }
            if self.last.len() > frame.len() {
                buf.push_str("\x1b[1B\r\x1b[J\x1b[1A");
            }
        }
        buf.push_str(SYNC_END);
        self.out.write_all(buf.as_bytes())?;
        self.out.flush()?;
        self.last = frame.to_vec();
        self.full = false;
        Ok(())
    }

    /// Makes the next paint clear and redraw every row, for when the screen
    /// may no longer show the previous frame.
    pub fn invalidate(&mut self) {
        self.full = true;
    }

    /// Paints `frame` one last time and moves below it.
    pub fn finish(&mut self, frame: &[String]) -> io::Result<()> {
        self.paint(frame)?;
        self.out.write_all(b"\r\n")?;
        self.out.flush()?;
        self.last.clear();
        self.full = true;
        Ok(())
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }
}

/// The real terminal, in raw mode for as long as this value lives.
pub struct CrosstermTerminal {
    painter: Painter<io::Stdout>,
    /// The size the last frame was drawn at.
    drawn_at: Option<(usize, usize)>,
}

impl CrosstermTerminal {
    pub fn new() -> io::Result<CrosstermTerminal> {
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        stdout.write_all(HIDE_CURSOR.as_bytes())?;
        Ok(CrosstermTerminal {
            painter: Painter::new(stdout),
            drawn_at: None,
        })
    }

    /// Forces a full repaint if the terminal was resized since the last
    /// frame, because it may have rewrapped what was on screen.
    fn check_size(&mut self) {
        let size = self.size();
        if self.drawn_at.replace(size) != Some(size) {
            self.painter.invalidate();
        }
    }
}

impl Terminal for CrosstermTerminal {
    fn size(&self) -> (usize, usize) {
        terminal::size()
            .map(|(w, h)| (w as usize, h as usize))
            .unwrap_or((80, 24))
    }

    fn draw(&mut self, frame: &[String]) -> io::Result<()> {
        self.check_size();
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
        self.check_size();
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

    fn paints(frames: &[&[&str]]) -> Vec<String> {
        let out = painted(frames, false);
        out.split(SYNC_BEGIN).skip(1).map(String::from).collect()
    }

    #[test]
    fn repaints_move_back_up() {
        let paints = paints(&[&["a", "b", "c"], &["x"], &["y"]]);
        assert_eq!(
            paints[1],
            format!("\r\x1b[2A\r\x1b[2Kx\x1b[1B\r\x1b[J\x1b[1A{SYNC_END}")
        );
        assert_eq!(paints[2], format!("\r\r\x1b[2Ky{SYNC_END}"));
    }

    #[test]
    fn repaints_only_changed_rows() {
        let paints = paints(&[&["h1", "a", "f"], &["h2", "a", "f"]]);
        assert_eq!(
            paints[1],
            format!("\r\x1b[2A\r\x1b[2Kh2\x1b[1B\x1b[1B{SYNC_END}")
        );
        assert!(!paints[1].contains("\x1b[J") && !paints[1].contains('\n'));
    }

    #[test]
    fn growing_frames_add_rows_below() {
        let paints = paints(&[&["a", "b"], &["a", "b", "c", "d"]]);
        assert_eq!(
            paints[1],
            format!("\r\x1b[1A\x1b[1B\r\n\r\x1b[2Kc\r\n\r\x1b[2Kd{SYNC_END}")
        );
    }

    #[test]
    fn identical_frames_write_no_rows() {
        let paints = paints(&[&["a", "b"], &["a", "b"]]);
        assert_eq!(paints[1], format!("\r\x1b[1A\x1b[1B{SYNC_END}"));
    }

    #[test]
    fn invalidate_forces_a_full_repaint() {
        let mut painter = Painter::new(Vec::new());
        let frame = vec!["a".to_string(), "b".to_string()];
        painter.paint(&frame).unwrap();
        painter.get_mut().clear();
        painter.invalidate();
        painter.paint(&frame).unwrap();
        assert_eq!(
            String::from_utf8(painter.get_mut().clone()).unwrap(),
            format!("{SYNC_BEGIN}\r\x1b[1A\x1b[Ja\r\nb{SYNC_END}")
        );
    }

    #[test]
    fn finish_moves_below_the_frame() {
        let out = painted(&[&["a", "b"]], true);
        assert!(out.ends_with(&format!(
            "\r\x1b[1A\r\x1b[2Kdone\x1b[1B\r\x1b[J\x1b[1A{SYNC_END}\r\n"
        )));
    }

    #[test]
    fn partial_repaints_match_full_repaints() {
        // Whatever rows are skipped, the screen must end up exactly as if
        // every frame had been drawn from scratch.
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut partial = vt100::Parser::new(size(8), size(10), 0);
        let mut full = vt100::Parser::new(size(8), size(10), 0);
        for parser in [&mut partial, &mut full] {
            parser.process(b"$ prompt\r\n\r\n\r\n\r\n\r\n");
        }
        let bar = "\x1b[7m\x1b[44mbar\x1b[K\x1b[0m";
        let mut diffing = Painter::new(Vec::new());
        let mut redrawing = Painter::new(Vec::new());
        for frame in [
            vec!["head", "one", "foot"],
            vec!["head", "one", "two", "three", "foot"],
            vec!["head", "1", "two", "three", "foot"],
            vec!["head", "foot"],
            vec!["head", "0123456789", "", "foot"],
            vec!["head", "0123456789", "xy", "foot"],
            vec![bar, "", "0123456789", "foot"],
            vec![bar, "a", "", "", "", "", "foot"],
            vec!["head", "a"],
            vec!["0123456789"],
            vec!["0123456789", "b", bar],
        ] {
            let frame: Vec<String> = frame.into_iter().map(String::from).collect();
            diffing.paint(&frame).unwrap();
            partial.process(&std::mem::take(diffing.get_mut()));
            redrawing.invalidate();
            redrawing.paint(&frame).unwrap();
            full.process(&std::mem::take(redrawing.get_mut()));
            let (a, b) = (partial.screen(), full.screen());
            assert_eq!(a.contents(), b.contents(), "after {frame:?}");
            assert_eq!(a.cursor_position().0, b.cursor_position().0);
            for row in 0..8 {
                for col in 0..10 {
                    assert_eq!(a.cell(row, col), b.cell(row, col), "at {row},{col}");
                }
            }
        }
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
