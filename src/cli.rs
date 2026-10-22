//! Command line parsing and wiring everything together.

use crate::app::{App, Settings};
use crate::highlight::Registry;
use crate::highlight::script::{ScriptHighlighter, load_dir};
use crate::pipeline::Pipeline;
use crate::render::highlight_to_string;
use crate::run::{Session, interactive, print};
use crate::source::{Input, Source};
use crate::style::{Color, Style};
use crate::term::CrosstermTerminal;
use anyhow::{Context, bail};
use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::{Parser, ValueEnum};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Magenta.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::Magenta.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .placeholder(AnsiColor::Green.on_default())
    .valid(AnsiColor::Cyan.on_default())
    .invalid(AnsiColor::Yellow.on_default())
    .error(AnsiColor::Red.on_default().effects(Effects::BOLD));

const EXAMPLES: &str = "\x1b[1;35mExamples:\x1b[0m
  \x1b[1;36mlinefren app.log\x1b[0m                               one line at a time
  \x1b[1;36mlinefren -n 5 app.log\x1b[0m                          five lines at a time
  \x1b[1;36mtail -f app.log | linefren\x1b[0m                     follow a growing log
  \x1b[1;36mlinefren --pipe 'jq .' app.log\x1b[0m                 pretty-print each JSON line
  \x1b[1;36mlinefren -p 'grep -i error' --skip-empty app.log\x1b[0m   only lines with errors
  \x1b[1;36mlinefren -H apache access.log\x1b[0m                  pick a highlighter
  \x1b[1;36mlinefren --rhai my.rhai app.log\x1b[0m                bring your own highlighter

Press \x1b[1mH\x1b[0m in the viewer for all keys. Rhai highlighters are also loaded from
$XDG_CONFIG_HOME/linefren/highlighters/*.rhai (~/.config/linefren/highlighters).";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ColorWhen {
    Auto,
    Always,
    Never,
}

/// A friendly tool for reading unfriendly logs line-by-line.
#[derive(Debug, Parser)]
#[command(name = "linefren", version, styles = STYLES, after_help = EXAMPLES)]
pub struct Cli {
    /// Files to read; standard input if none (or "-")
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,

    /// Number of lines to show at a time
    #[arg(short = 'n', long = "lines", value_name = "N", default_value_t = 1,
          value_parser = clap::value_parser!(u32).range(1..))]
    pub lines: u32,

    /// Pipe each line through a shell command and show its output
    #[arg(short = 'p', long, value_name = "CMD")]
    pub pipe: Option<String>,

    /// Skip lines that are empty, or whose --pipe output is empty
    #[arg(short = 's', long)]
    pub skip_empty: bool,

    /// Highlighter to use (see --list-highlighters)
    #[arg(
        short = 'H',
        long = "highlighter",
        value_name = "NAME",
        default_value = "auto",
        env = "LINEFREN_HIGHLIGHTER"
    )]
    pub highlighter: String,

    /// Load a highlighter from a Rhai script (repeatable)
    #[arg(short = 'r', long = "rhai", value_name = "FILE")]
    pub rhai: Vec<PathBuf>,

    /// List the available highlighters and exit
    #[arg(short = 'l', long)]
    pub list_highlighters: bool,

    /// When to use colors
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ColorWhen::Auto)]
    pub color: ColorWhen,

    /// Chop long lines instead of wrapping them (scroll with h/l)
    #[arg(short = 'S', long)]
    pub chop: bool,

    /// Hide line numbers
    #[arg(short = 'N', long)]
    pub no_numbers: bool,

    /// Start at the end and keep following new input
    #[arg(short = 'f', long)]
    pub follow: bool,

    /// Print to stdout instead of viewing interactively (the default when
    /// stdout is not a terminal)
    #[arg(long)]
    pub print: bool,

    /// How many --pipe commands to run in parallel
    #[arg(short = 'j', long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub jobs: Option<u32>,
}

/// Where user highlighters live.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LINEFREN_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("linefren"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config").join("linefren"))
}

/// Builds the registry: built-ins, then the config directory's scripts,
/// then scripts given on the command line. Problems with config directory
/// scripts are reported as warnings; problems with explicit ones are fatal.
pub fn build_registry(rhai: &[PathBuf], warn: &mut dyn Write) -> anyhow::Result<Registry> {
    let mut registry = Registry::builtin();
    if let Some(dir) = config_dir() {
        for result in load_dir(&dir.join("highlighters")) {
            match result {
                Ok(h) => registry.add(Box::new(h)),
                Err(e) => writeln!(warn, "linefren: warning: {e}")?,
            }
        }
    }
    for path in rhai {
        let h = ScriptHighlighter::load(path).map_err(anyhow::Error::msg)?;
        registry.add(Box::new(h));
    }
    Ok(registry)
}

const SAMPLES: &[(&str, &str)] = &[
    (
        "log",
        "2024-05-01 12:00:00 ERROR [db] query took 1532ms user=\"bob\"",
    ),
    (
        "json",
        r#"{"level":"info","msg":"ready","port":8080,"tls":true}"#,
    ),
    (
        "logfmt",
        r#"ts=2024-05-01T12:00:00Z level=warn msg="disk almost full" free=3%"#,
    ),
    (
        "apache",
        r#"10.0.0.7 - - [01/May/2024:12:00:00 +0000] "GET /index.html HTTP/1.1" 200 512"#,
    ),
    (
        "syslog",
        "May  1 12:00:00 web01 sshd[4242]: Accepted publickey for alice",
    ),
    ("backtrace", "  File \"app.py\", line 42, in handler"),
    ("strings", r#"said "hello" and 'goodbye'"#),
];

/// Writes the list of highlighters, with samples when colors are on.
pub fn list_highlighters(registry: &Registry, out: &mut dyn Write, color: bool) -> io::Result<()> {
    let list = registry.list();
    let width = list.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    let name_style = Style::new().fg(Color::Indexed(141)).bold();
    for (i, (name, description)) in list.iter().enumerate() {
        let padded = format!("{name:<width$}");
        let name = if color {
            name_style.paint(&padded)
        } else {
            padded
        };
        writeln!(out, "  {name}  {description}")?;
        if let (true, Some((_, sample))) = (color, SAMPLES.iter().find(|(n, _)| *n == list[i].0)) {
            let shown = highlight_to_string(registry, i, sample, false, true);
            writeln!(out, "  {:width$}    {shown}", "")?;
        }
    }
    Ok(())
}

fn use_color(when: ColorWhen, is_terminal: bool) -> bool {
    match when {
        ColorWhen::Always => true,
        ColorWhen::Never => false,
        ColorWhen::Auto => is_terminal && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
    }
}

/// Whether there is a terminal to read keys from.
fn has_tty() -> bool {
    io::stdin().is_terminal() || std::fs::File::open("/dev/tty").is_ok()
}

fn open_inputs(files: &[PathBuf]) -> anyhow::Result<(Vec<Input>, String)> {
    let stdin_only = files.is_empty() || files.iter().all(|f| f == Path::new("-"));
    if stdin_only && io::stdin().is_terminal() {
        bail!("nothing to read: give me a file or pipe something in (see --help)");
    }
    if files.is_empty() {
        return Ok((vec![Input::new("stdin", io::stdin())], "stdin".into()));
    }
    let mut inputs = Vec::new();
    for path in files {
        if path == Path::new("-") {
            inputs.push(Input::new("stdin", io::stdin()));
        } else {
            let file = std::fs::File::open(path)
                .with_context(|| format!("cannot open {}", path.display()))?;
            if file.metadata().is_ok_and(|m| m.is_dir()) {
                bail!("{} is a directory", path.display());
            }
            inputs.push(Input::new(path.display().to_string(), file));
        }
    }
    let first = files[0].file_name().map_or_else(
        || files[0].display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let title = match files.len() {
        1 => first,
        n => format!("{first} +{}", n - 1),
    };
    Ok((inputs, title))
}

/// Runs linefren with parsed arguments. Returns whether all input was read
/// without errors.
pub fn run(cli: Cli) -> anyhow::Result<bool> {
    let stdout = io::stdout();
    let stdout_tty = stdout.is_terminal();
    let registry = build_registry(&cli.rhai, &mut io::stderr())?;

    if cli.list_highlighters {
        list_highlighters(
            &registry,
            &mut stdout.lock(),
            use_color(cli.color, stdout_tty),
        )?;
        return Ok(true);
    }

    let Some(highlighter) = registry.index_of(&cli.highlighter) else {
        let names: Vec<&str> = registry.list().iter().map(|(n, _)| *n).collect();
        bail!(
            "unknown highlighter '{}' (available: {})",
            cli.highlighter,
            names.join(", ")
        );
    };

    let (inputs, title) = open_inputs(&cli.files)?;
    let jobs = cli.jobs.map(|j| j as usize).unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(2, 8)
    });
    let mut session = Session {
        source: Source::spawn(inputs),
        pipeline: match &cli.pipe {
            Some(cmd) => Pipeline::command(cmd, cli.skip_empty, jobs),
            None => Pipeline::plain(cli.skip_empty),
        },
        registry: &registry,
        title,
        pipe: cli.pipe.clone(),
        color: use_color(cli.color, true),
    };

    if !cli.print && stdout_tty && has_tty() {
        let mut app = App::new(Settings {
            per_page: cli.lines as usize,
            highlighter,
            highlighters: registry.len(),
            wrap: !cli.chop,
            numbers: !cli.no_numbers,
            follow: cli.follow,
            has_pipe: cli.pipe.is_some(),
        });
        let mut term = CrosstermTerminal::new().context("cannot set up the terminal")?;
        interactive(&mut term, &mut session, &mut app)?;
    } else {
        let color = use_color(cli.color, stdout_tty);
        let mut out = io::BufWriter::new(stdout.lock());
        match print(&mut out, &mut session, color.then_some(highlighter)) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(true),
            other => other?,
        }
    }

    for error in session.source.errors() {
        eprintln!("linefren: {error}");
    }
    Ok(session.source.errors().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_arguments() {
        let cli = Cli::try_parse_from([
            "linefren", "-n", "3", "-p", "jq .", "-s", "-H", "json", "-S", "-N", "-f", "a.log",
        ])
        .unwrap();
        assert_eq!(cli.lines, 3);
        assert_eq!(cli.pipe.as_deref(), Some("jq ."));
        assert!(cli.skip_empty && cli.chop && cli.no_numbers && cli.follow);
        assert_eq!(cli.highlighter, "json");
        assert_eq!(cli.files, [PathBuf::from("a.log")]);
        assert!(Cli::try_parse_from(["linefren", "-n", "0"]).is_err());
        assert!(Cli::try_parse_from(["linefren", "-j", "0"]).is_err());
    }

    #[test]
    fn color_choice() {
        assert!(use_color(ColorWhen::Always, false));
        assert!(!use_color(ColorWhen::Never, true));
        assert!(!use_color(ColorWhen::Auto, false));
    }

    #[test]
    fn lists_highlighters() {
        let registry = Registry::default();
        let mut out = Vec::new();
        list_highlighters(&registry, &mut out, false).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("  json       JSON documents"));
        assert_eq!(out.lines().count(), registry.len());
        let mut out = Vec::new();
        list_highlighters(&registry, &mut out, true).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.lines().count() > registry.len());
        assert!(out.contains("\x1b["));
    }

    #[test]
    fn opens_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.log");
        std::fs::write(&a, "x\n").unwrap();
        let (inputs, title) = open_inputs(std::slice::from_ref(&a)).unwrap();
        assert_eq!((inputs.len(), title.as_str()), (1, "a.log"));
        let (inputs, title) = open_inputs(&[a.clone(), a.clone()]).unwrap();
        assert_eq!((inputs.len(), title.as_str()), (2, "a.log +1"));
        let err = open_inputs(&[dir.path().join("missing")]).err().unwrap();
        assert!(err.to_string().contains("cannot open"));
        let err = open_inputs(&[dir.path().to_path_buf()]).err().unwrap();
        assert!(err.to_string().contains("is a directory"));
    }
}
