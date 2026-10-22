//! Reading input lines in the background.
//!
//! A reader thread pulls lines from the inputs and hands them over in
//! batches: as many lines as are already buffered (up to a limit) go out
//! together, so files load quickly, while a slow stream such as
//! `tail -f app.log` delivers each line as soon as it is complete.

use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

const MAX_BATCH: usize = 4096;
const BUFFER_SIZE: usize = 64 * 1024;

/// A named input.
pub struct Input {
    pub name: String,
    pub reader: Box<dyn Read + Send>,
}

impl Input {
    pub fn new(name: impl Into<String>, reader: impl Read + Send + 'static) -> Input {
        Input {
            name: name.into(),
            reader: Box::new(reader),
        }
    }
}

enum Message {
    Lines(Vec<String>),
    Error(String),
}

/// All lines read so far, plus whether the input has ended.
pub struct Source {
    rx: Receiver<Message>,
    lines: Vec<String>,
    done: bool,
    errors: Vec<String>,
}

impl Source {
    /// Starts reading `inputs` one after another on a background thread.
    pub fn spawn(inputs: Vec<Input>) -> Source {
        let (tx, rx) = channel();
        thread::Builder::new()
            .name("linefren-reader".into())
            .spawn(move || {
                for input in inputs {
                    if !read_lines(input, &tx) {
                        break;
                    }
                }
            })
            .expect("spawn reader thread");
        Source {
            rx,
            lines: Vec::new(),
            done: false,
            errors: Vec::new(),
        }
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Lines(lines) => self.lines.extend(lines),
            Message::Error(e) => self.errors.push(e),
        }
    }

    /// Takes in whatever the reader has produced so far without blocking.
    /// Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while !self.done {
            match self.rx.try_recv() {
                Ok(message) => {
                    self.receive(message);
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.done = true;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Like [`Source::poll`], but waits up to `timeout` for something to
    /// happen first.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        if self.done {
            return false;
        }
        match self.rx.recv_timeout(timeout) {
            Ok(message) => {
                self.receive(message);
                self.poll();
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => {
                self.done = true;
                true
            }
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Whether all input has been read.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Read errors, if any.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

/// Reads all lines of `input`, returning `false` if the receiver is gone.
fn read_lines(input: Input, tx: &Sender<Message>) -> bool {
    let mut reader = BufReader::with_capacity(BUFFER_SIZE, input.reader);
    let mut batch = Vec::new();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
                batch.push(String::from_utf8_lossy(&buf).into_owned());
                // Flush when the next line isn't fully buffered yet, as
                // reading it might have to wait for more input.
                if (batch.len() >= MAX_BATCH || !reader.buffer().contains(&b'\n'))
                    && tx.send(Message::Lines(std::mem::take(&mut batch))).is_err()
                {
                    return false;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = tx.send(Message::Error(format!("{}: {e}", input.name)));
                break;
            }
        }
    }
    batch.is_empty() || tx.send(Message::Lines(batch)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use std::time::Instant;

    fn read_all(inputs: Vec<Input>) -> Source {
        let mut source = Source::spawn(inputs);
        let start = Instant::now();
        while !source.is_done() {
            source.wait(Duration::from_millis(100));
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        source
    }

    #[test]
    fn reads_lines_from_multiple_inputs() {
        let source = read_all(vec![
            Input::new("a", Cursor::new("one\r\ntwo\n\nthree")),
            Input::new("b", Cursor::new(b"f\xffour\n".to_vec())),
        ]);
        assert_eq!(source.lines(), ["one", "two", "", "three", "f\u{fffd}our"]);
        assert!(source.errors().is_empty());
        assert!(read_all(vec![]).lines().is_empty());
    }

    #[test]
    fn batches_large_inputs() {
        let text: String = (0..10_000).map(|i| format!("line {i}\n")).collect();
        let source = read_all(vec![Input::new("big", Cursor::new(text))]);
        assert_eq!(source.lines().len(), 10_000);
        assert_eq!(source.lines()[9_999], "line 9999");
    }

    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("kaputt"))
        }
    }

    struct Interrupted(u8);
    impl Read for Interrupted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => Err(ErrorKind::Interrupted.into()),
                2 => Cursor::new("ok\n").read(buf),
                _ => Ok(0),
            }
        }
    }

    #[test]
    fn reports_errors_and_retries_interrupts() {
        let source = read_all(vec![
            Input::new("bad", Failing),
            Input::new("int", Interrupted(0)),
        ]);
        assert_eq!(source.errors(), ["bad: kaputt"]);
        assert_eq!(source.lines(), ["ok"]);
    }

    #[test]
    fn streams_lines_as_they_arrive() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let mut source = Source::spawn(vec![Input::new("pipe", reader)]);
        assert!(!source.poll());
        writer.write_all(b"first\nsecond-part").unwrap();
        writer.flush().unwrap();
        let start = Instant::now();
        while source.lines().is_empty() {
            source.wait(Duration::from_millis(50));
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        assert_eq!(source.lines(), ["first"]);
        assert!(!source.is_done());
        assert!(!source.wait(Duration::from_millis(20)));
        writer.write_all(b"!\n").unwrap();
        drop(writer);
        while !source.is_done() {
            source.wait(Duration::from_millis(50));
        }
        assert_eq!(source.lines(), ["first", "second-part!"]);
        assert!(!source.wait(Duration::from_millis(1)));
        assert!(!source.poll());
    }

    #[test]
    fn reader_stops_when_source_is_dropped() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let source = Source::spawn(vec![Input::new("pipe", reader)]);
        drop(source);
        // The reader notices the dropped receiver on its next send and
        // exits, after which writes fail with a broken pipe.
        let start = Instant::now();
        while writer.write_all(b"x\n").is_ok() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
    }
}
