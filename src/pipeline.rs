//! Turning source lines into displayed entries: optionally piping each line
//! through a shell command (on a pool of worker threads, only as far ahead
//! as needed) and optionally skipping entries that come out empty.

use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The result of piping one line through the command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Processed {
    pub text: String,
    /// The command printed nothing on stdout but complained on stderr;
    /// `text` holds the complaint.
    pub failed: bool,
}

/// Runs `command` through the shell with `line` on stdin.
pub fn run_command(command: &str, line: &str, line_number: usize) -> Processed {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C");
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c");
        c
    };
    let child = cmd
        .arg(command)
        .env("LINEFREN_LINE", line_number.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            return Processed {
                text: format!("failed to run command: {e}"),
                failed: true,
            };
        }
    };
    let mut stdin = child.stdin.take().expect("piped stdin");
    let input = format!("{line}\n");
    // Feed stdin from another thread so a command that doesn't read its
    // input (or produces lots of output first) can't deadlock us.
    let feeder = thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let output = child.wait_with_output();
    let _ = feeder.join();
    match output {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stdout = stdout.trim_end_matches(['\n', '\r']);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim_end_matches(['\n', '\r']);
            if stdout.is_empty() && !stderr.is_empty() {
                Processed {
                    text: stderr.to_string(),
                    failed: true,
                }
            } else {
                Processed {
                    text: stdout.to_string(),
                    failed: false,
                }
            }
        }
        Err(e) => Processed {
            text: format!("failed to run command: {e}"),
            failed: true,
        },
    }
}

type Job = (usize, String);

struct Workers {
    jobs: Sender<Job>,
    results: Receiver<(usize, Processed)>,
    count: usize,
}

impl Workers {
    fn spawn(command: String, count: usize) -> Workers {
        let (job_tx, job_rx) = channel::<Job>();
        let (result_tx, result_rx) = channel();
        let job_rx = Arc::new(Mutex::new(job_rx));
        for i in 0..count {
            let job_rx = job_rx.clone();
            let result_tx = result_tx.clone();
            let command = command.clone();
            thread::Builder::new()
                .name(format!("linefren-pipe-{i}"))
                .spawn(move || {
                    loop {
                        let job = job_rx.lock().expect("job queue lock").recv();
                        let Ok((index, line)) = job else { break };
                        let processed = run_command(&command, &line, index + 1);
                        if result_tx.send((index, processed)).is_err() {
                            break;
                        }
                    }
                })
                .expect("spawn pipe worker");
        }
        Workers {
            jobs: job_tx,
            results: result_rx,
            count,
        }
    }
}

/// Maps source lines to visible entries.
pub struct Pipeline {
    workers: Option<Workers>,
    skip_empty: bool,
    /// Finished results not yet scanned (only used with a command).
    results: HashMap<usize, Processed>,
    /// Results for visible entries, by source index.
    outputs: HashMap<usize, Processed>,
    /// Number of source lines handed to workers.
    dispatched: usize,
    /// Number of source lines whose fate (visible or skipped) is known.
    scanned: usize,
    /// Source indices of visible entries.
    visible: Vec<usize>,
}

impl Pipeline {
    /// A pipeline that shows lines as they are.
    pub fn plain(skip_empty: bool) -> Pipeline {
        Pipeline {
            workers: None,
            skip_empty,
            results: HashMap::new(),
            outputs: HashMap::new(),
            dispatched: 0,
            scanned: 0,
            visible: Vec::new(),
        }
    }

    /// A pipeline that pipes every line through `command`, using `jobs`
    /// worker threads.
    pub fn command(command: &str, skip_empty: bool, jobs: usize) -> Pipeline {
        Pipeline {
            workers: Some(Workers::spawn(command.to_string(), jobs.max(1))),
            ..Pipeline::plain(skip_empty)
        }
    }

    pub fn has_command(&self) -> bool {
        self.workers.is_some()
    }

    /// Hands out work and collects results so that (if possible) at least
    /// `want` entries become visible. Never blocks. Returns whether the
    /// set of visible entries changed.
    pub fn update(&mut self, lines: &[String], want: usize) -> bool {
        let before = self.visible.len();
        let Some(workers) = &self.workers else {
            while self.scanned < lines.len() {
                if !(self.skip_empty && lines[self.scanned].trim().is_empty()) {
                    self.visible.push(self.scanned);
                }
                self.scanned += 1;
            }
            return self.visible.len() != before;
        };
        while let Ok((index, processed)) = workers.results.try_recv() {
            self.results.insert(index, processed);
        }
        self.scan();
        let workers = self.workers.as_ref().expect("checked above");
        // Keep enough work queued to (eventually) reach `want` entries,
        // without flooding the queue.
        let missing = want.saturating_sub(self.visible.len());
        let target = self
            .scanned
            .saturating_add(missing)
            .max(self.scanned + workers.count * 2)
            .min(lines.len())
            .min(self.scanned + workers.count * 8);
        while missing > 0 && self.dispatched < target {
            // A send only fails if all workers are gone; then there is
            // nothing left to do anyway.
            let _ = workers
                .jobs
                .send((self.dispatched, lines[self.dispatched].clone()));
            self.dispatched += 1;
        }
        self.visible.len() != before
    }

    fn scan(&mut self) {
        while let Some(processed) = self.results.remove(&self.scanned) {
            let empty = processed.text.trim().is_empty() || processed.failed;
            if !(self.skip_empty && empty) {
                self.visible.push(self.scanned);
                self.outputs.insert(self.scanned, processed);
            }
            self.scanned += 1;
        }
    }

    /// Waits up to `timeout` for a pipe result. Returns whether one arrived.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let Some(workers) = &self.workers else {
            return false;
        };
        if self.dispatched == self.scanned + self.results.len() {
            return false;
        }
        match workers.results.recv_timeout(timeout) {
            Ok((index, processed)) => {
                self.results.insert(index, processed);
                self.scan();
                true
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Source indices of the visible entries.
    pub fn visible(&self) -> &[usize] {
        &self.visible
    }

    /// The displayed text of the entry for source line `index`, and whether
    /// it is an error message.
    pub fn output<'a>(&'a self, lines: &'a [String], index: usize) -> (&'a str, bool) {
        match self.outputs.get(&index) {
            Some(p) => (&p.text, p.failed),
            None => (&lines[index], false),
        }
    }

    /// Number of source lines processed so far.
    pub fn scanned(&self) -> usize {
        self.scanned
    }

    /// Whether lines are being piped right now.
    pub fn busy(&self) -> bool {
        self.dispatched > self.scanned
    }

    /// Whether every one of the `total` lines has been processed.
    pub fn is_caught_up(&self, total: usize) -> bool {
        self.scanned >= total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn drain(p: &mut Pipeline, lines: &[String]) {
        let start = Instant::now();
        while !p.is_caught_up(lines.len()) {
            p.update(lines, usize::MAX);
            p.wait(Duration::from_millis(100));
            assert!(start.elapsed() < Duration::from_secs(20), "pipeline stuck");
        }
        p.update(lines, usize::MAX);
    }

    #[test]
    fn plain_pipeline_shows_lines() {
        let input = lines(&["a", "", "  ", "b"]);
        let mut p = Pipeline::plain(false);
        assert!(!p.has_command());
        assert!(p.update(&input, 1));
        assert_eq!(p.visible(), [0, 1, 2, 3]);
        assert_eq!(p.output(&input, 3), ("b", false));
        assert!(!p.update(&input, 1));
        assert!(!p.wait(Duration::from_millis(1)));
        assert!(!p.busy());
        assert!(p.is_caught_up(4));
        assert_eq!(p.scanned(), 4);
    }

    #[test]
    fn plain_pipeline_skips_blank_lines() {
        let input = lines(&["a", "", "  ", "b"]);
        let mut p = Pipeline::plain(true);
        p.update(&input, 1);
        assert_eq!(p.visible(), [0, 3]);
    }

    #[test]
    fn command_pipeline_transforms_lines() {
        let input = lines(&["hello", "world", "skip me", "x"]);
        let mut p = Pipeline::command("tr a-z A-Z; echo \"#$LINEFREN_LINE\"", false, 2);
        assert!(p.has_command());
        drain(&mut p, &input);
        assert_eq!(p.visible(), [0, 1, 2, 3]);
        assert_eq!(p.output(&input, 1), ("WORLD\n#2", false));
        assert!(!p.busy());
    }

    #[test]
    fn command_pipeline_skips_empty_outputs() {
        let input = lines(&["error: a", "info: b", "error: c", "debug"]);
        let mut p = Pipeline::command("grep error", true, 3);
        drain(&mut p, &input);
        assert_eq!(p.visible(), [0, 2]);
        assert_eq!(p.output(&input, 2), ("error: c", false));
    }

    #[test]
    fn command_pipeline_reports_stderr() {
        let input = lines(&["x"]);
        let mut p = Pipeline::command("echo oops >&2", false, 1);
        drain(&mut p, &input);
        assert_eq!(p.output(&input, 0), ("oops", true));
        let mut p = Pipeline::command("echo oops >&2", true, 1);
        drain(&mut p, &input);
        assert!(p.visible().is_empty());
    }

    #[test]
    fn command_pipeline_only_works_ahead_as_needed() {
        let input: Vec<String> = (0..500).map(|i| i.to_string()).collect();
        let mut p = Pipeline::command("cat", false, 2);
        let start = Instant::now();
        while p.visible().len() < 3 {
            p.update(&input, 3);
            p.wait(Duration::from_millis(50));
            assert!(start.elapsed() < Duration::from_secs(20));
        }
        // Only a bounded amount of lookahead was dispatched.
        assert!(p.dispatched <= 3 + 2 * 8, "dispatched {}", p.dispatched);
        assert!(!p.is_caught_up(input.len()));
        // Nothing is wanted: nothing more is dispatched.
        let dispatched = p.dispatched;
        p.update(&input, 0);
        assert_eq!(p.dispatched, dispatched);
    }

    #[test]
    fn command_handles_large_and_ignored_input() {
        let big = "x".repeat(1 << 20);
        assert_eq!(
            run_command("wc -c", &big, 1).text.trim(),
            ((1 << 20) + 1).to_string()
        );
        assert_eq!(run_command("echo ignored", &big, 1).text, "ignored");
        let p = run_command("exit 3", "x", 1);
        assert_eq!(
            p,
            Processed {
                text: String::new(),
                failed: false
            }
        );
    }

    #[test]
    fn wait_without_work_returns_immediately() {
        let mut p = Pipeline::command("cat", false, 1);
        assert!(!p.wait(Duration::from_secs(5)));
    }
}
