//! End-to-end tests that run linefren in a pseudo terminal and look at the
//! screen through a terminal emulator, like a user would.

#![cfg(unix)]

use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
const ROWS: u16 = 24;
const COLS: u16 = 100;

struct Pty {
    parser: vt100::Parser,
    output: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
}

impl Pty {
    /// Runs `sh -c script` in a fresh pseudo terminal, with `$LF` pointing
    /// at the linefren binary.
    fn spawn(script: &str, dir: &Path) -> Pty {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: ROWS,
                cols: COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new("sh");
        cmd.args(["-c", script]);
        cmd.cwd(dir);
        cmd.env("LF", env!("CARGO_BIN_EXE_linefren"));
        cmd.env("TERM", "xterm-256color");
        cmd.env("LINEFREN_CONFIG_DIR", dir.join("config"));
        cmd.env_remove("NO_COLOR");
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        Pty {
            parser: vt100::Parser::new(size(ROWS), size(COLS), 0),
            output: rx,
            writer: pair.master.take_writer().unwrap(),
            child,
            master: pair.master,
        }
    }

    fn screen(&self) -> String {
        self.parser.screen().contents()
    }

    /// Processes output until `predicate` holds for the screen contents.
    fn wait_for(&mut self, what: &str, predicate: impl Fn(&str) -> bool) {
        let start = Instant::now();
        while !predicate(&self.screen()) {
            if start.elapsed() > TIMEOUT {
                panic!("timed out waiting for {what}; screen:\n{}", self.screen());
            }
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(50)) {
                self.parser.process(&bytes);
            }
        }
    }

    fn wait_text(&mut self, text: &str) {
        self.wait_for(&format!("{text:?}"), |s| s.contains(text));
    }

    fn send(&mut self, keys: &str) {
        self.writer.write_all(keys.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    /// Lets output settle for a moment, so that the screen reflects the
    /// keys sent so far.
    fn settle(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(50)) {
                self.parser.process(&bytes);
            }
        }
    }

    /// Waits for the process to exit and returns its exit code.
    fn wait_exit(&mut self) -> u32 {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // Drain the remaining output.
                while let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(200)) {
                    self.parser.process(&bytes);
                }
                return status.exit_code();
            }
            if start.elapsed() > TIMEOUT {
                panic!("process did not exit; screen:\n{}", self.screen());
            }
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(50)) {
                self.parser.process(&bytes);
            }
        }
    }

    fn quit(&mut self) -> u32 {
        self.send("q");
        self.wait_exit()
    }
}

fn workdir(lines: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(dir.path().join("app.log"), text).unwrap();
    dir
}

const LOG: &[&str] = &[
    r#"{"level":"info","msg":"starting up","port":8080}"#,
    "2024-05-01 12:00:01 WARN disk usage at 91%",
    "",
    r#"{"level":"error","msg":"connection refused","host":"db"}"#,
    "plain old line",
];

#[test]
fn shows_one_line_at_a_time_and_leaves_last_frame() {
    let dir = workdir(LOG);
    let mut pty = Pty::spawn("echo before; $LF app.log; echo after", dir.path());
    pty.wait_text("starting up");
    let screen = pty.screen();
    assert!(screen.contains("linefren  app.log  line 1/5"), "{screen}");
    assert!(screen.contains("◆ auto:json"));
    assert!(!screen.contains("disk usage"));
    assert!(screen.contains("j/k line"));

    pty.send("j");
    pty.wait_text("disk usage");
    assert!(!pty.screen().contains("starting up"));
    assert!(pty.screen().contains("◆ auto:log"));

    // Arrow keys work too.
    pty.send("\x1b[B\x1b[B");
    pty.wait_text("connection refused");
    pty.send("\x1b[A");
    pty.wait_for("the empty line 3", |s| s.contains("line 3/5"));

    assert_eq!(pty.quit(), 0);
    let screen = pty.screen();
    // The frame stays where it was drawn, without the key hints, and the
    // shell continues below it.
    let lines: Vec<&str> = screen.lines().collect();
    assert_eq!(lines[0], "before");
    assert!(lines[1].contains("line 3/5"), "{screen}");
    assert_eq!(lines[3], "after", "{screen}");
    assert!(!screen.contains("j/k line"));
}

#[test]
fn shows_several_lines_from_stdin() {
    let dir = workdir(LOG);
    let mut pty = Pty::spawn("cat app.log | $LF -n 3", dir.path());
    pty.wait_text("disk usage");
    let screen = pty.screen();
    assert!(screen.contains("lines 1–3/5"), "{screen}");
    assert!(screen.contains("linefren  stdin"));
    pty.send(" ");
    pty.wait_text("plain old line");
    assert!(pty.screen().contains("lines 3–5/5"));
    pty.send("g");
    pty.wait_text("starting up");
    pty.send("+");
    pty.wait_text("4 lines per page");
    assert_eq!(pty.quit(), 0);
}

#[test]
fn pipes_through_commands_and_skips_empty_output() {
    let dir = workdir(LOG);
    let mut pty = Pty::spawn(
        "$LF -n 5 --pipe 'grep -o \"\\\"msg\\\":\\\"[a-z ]*\\\"\"' --skip-empty app.log",
        dir.path(),
    );
    pty.wait_text("connection refused");
    let screen = pty.screen();
    assert!(screen.contains(r#""msg":"starting up""#), "{screen}");
    assert!(!screen.contains("disk usage"));
    assert!(screen.contains("(2 shown)"));
    assert!(screen.contains("⇢ grep -o"));
    // Toggle to the original lines and back.
    pty.send("o");
    pty.wait_text("\"port\":8080");
    pty.send("o");
    pty.wait_for("piped output again", |s| !s.contains("8080"));
    assert_eq!(pty.quit(), 0);
}

#[test]
fn picks_highlighter_at_runtime() {
    let dir = workdir(LOG);
    let mut pty = Pty::spawn("$LF app.log", dir.path());
    pty.wait_text("◆ auto:json");
    pty.send("p");
    pty.wait_text("Pick a highlighter");
    // Move the selection to "none" and see the preview in the header.
    pty.send("j");
    pty.wait_text("◆ none");
    pty.send("\r");
    pty.wait_text("Highlighter: none");
    assert!(!pty.screen().contains("Pick a highlighter"));
    pty.send("\t");
    pty.wait_text("Highlighter: ansi");
    assert_eq!(pty.quit(), 0);
}

#[test]
fn searches_and_shows_help() {
    let dir = workdir(LOG);
    let mut pty = Pty::spawn("$LF -H log app.log", dir.path());
    pty.wait_text("starting up");
    pty.send("/refused\r");
    pty.wait_text("line 4/5");
    pty.send("/nothing-like-this\r");
    pty.wait_text("Pattern not found");
    pty.send("H");
    pty.wait_text("open the highlighter picker");
    pty.send("x");
    pty.wait_for("help to close", |s| {
        !s.contains("open the highlighter picker")
    });
    pty.send("\x03");
    assert_eq!(pty.wait_exit(), 0);
}

#[test]
fn follows_streaming_input() {
    let dir = workdir(&[]);
    let fifo = dir.path().join("stream");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let mut pty = Pty::spawn("exec $LF --follow < stream", dir.path());
    let mut writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    pty.wait_text("waiting for input");
    writeln!(writer, "first event").unwrap();
    pty.wait_text("first event");
    assert!(pty.screen().contains("following"));
    writeln!(writer, "second event").unwrap();
    pty.wait_text("second event");
    assert!(pty.screen().contains("line 2/2+"));
    // Moving up stops following; new lines don't move the view.
    pty.send("k");
    pty.wait_text("first event");
    writeln!(writer, "third event").unwrap();
    pty.wait_text("line 1/3+");
    pty.send("G");
    pty.wait_text("third event");
    drop(writer);
    pty.wait_for("the stream to end", |s| {
        s.contains("line 3/3 ") && !s.contains("following")
    });
    assert_eq!(pty.quit(), 0);
}

#[test]
fn redraws_after_resize() {
    let dir = workdir(&["a fairly long line that will need to wrap once the terminal is narrow"]);
    let mut pty = Pty::spawn("$LF app.log", dir.path());
    pty.wait_text("need to wrap");
    pty.master
        .resize(PtySize {
            rows: ROWS,
            cols: 40,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let size = |n| std::num::NonZeroU16::new(n).unwrap();
    pty.parser.screen_mut().set_size(size(ROWS), size(40));
    pty.settle();
    pty.send("w");
    pty.wait_text("Chopping long lines");
    assert!(pty.screen().contains("›"));
    assert_eq!(pty.quit(), 0);
}

#[test]
fn uses_rhai_highlighters_from_config_dir() {
    let dir = workdir(&["ALERT: reactor temperature critical"]);
    let scripts = dir.path().join("config").join("highlighters");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("reactor.rhai"),
        r#"
        fn detect(t) { t.starts_with("ALERT") }
        fn highlight(t) { regex_spans(t, "critical", "bold red") }
        "#,
    )
    .unwrap();
    let mut pty = Pty::spawn("$LF app.log", dir.path());
    pty.wait_text("◆ auto:reactor");
    // Find the highlighted word on screen and check its attributes.
    let screen = pty.parser.screen();
    let row = screen
        .contents()
        .lines()
        .position(|l| l.contains("critical"))
        .unwrap() as u16;
    let col = screen
        .contents()
        .lines()
        .nth(row as usize)
        .unwrap()
        .find("critical")
        .unwrap();
    let col = screen.contents().lines().nth(row as usize).unwrap()[..col]
        .chars()
        .count() as u16;
    let cell = screen.cell(row, col).unwrap();
    assert!(cell.bold());
    assert_eq!(cell.fgcolor(), vt100::Color::Idx(1));
    assert_eq!(pty.quit(), 0);
}

#[test]
fn refuses_to_run_without_input() {
    let dir = workdir(&[]);
    let mut pty = Pty::spawn("$LF", dir.path());
    assert_eq!(pty.wait_exit(), 2);
    assert!(pty.screen().contains("nothing to read"));
}
