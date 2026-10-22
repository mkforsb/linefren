//! Tests of the command line interface in non-interactive (print) mode.

use assert_cmd::Command;
use predicates::prelude::*;
use std::path::Path;

const LOG: &str = r#"{"level":"info","msg":"hello"}

2024-05-01 12:00:00 ERROR something broke
{"level":"error","msg":"oops"}
"#;

fn linefren(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("linefren").unwrap();
    cmd.current_dir(dir)
        .env("LINEFREN_CONFIG_DIR", dir.join("config"))
        .env_remove("NO_COLOR")
        .env_remove("LINEFREN_HIGHLIGHTER");
    cmd
}

fn setup() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.log"), LOG).unwrap();
    dir
}

#[test]
fn prints_file_like_cat_when_not_a_terminal() {
    let dir = setup();
    linefren(dir.path())
        .arg("app.log")
        .assert()
        .success()
        .stdout(LOG);
}

#[test]
fn reads_stdin() {
    let dir = setup();
    linefren(dir.path())
        .write_stdin("a\nb\n")
        .assert()
        .success()
        .stdout("a\nb\n");
    linefren(dir.path())
        .args(["-", "app.log"])
        .write_stdin("first\n")
        .assert()
        .success()
        .stdout(format!("first\n{LOG}"));
}

#[test]
fn concatenates_files() {
    let dir = setup();
    linefren(dir.path())
        .args(["app.log", "app.log"])
        .assert()
        .success()
        .stdout(format!("{LOG}{LOG}"));
}

#[test]
fn skips_empty_lines() {
    let dir = setup();
    linefren(dir.path())
        .args(["--skip-empty", "app.log"])
        .assert()
        .success()
        .stdout(LOG.replace("\n\n", "\n"));
}

#[test]
fn pipes_lines_through_a_command() {
    let dir = setup();
    linefren(dir.path())
        .args(["--pipe", "grep -o 'msg.:.[a-z]*'", "-s", "app.log"])
        .assert()
        .success()
        .stdout("msg\":\"hello\nmsg\":\"oops\n");
    linefren(dir.path())
        .args([
            "-p",
            "echo \"$LINEFREN_LINE: $(cat)\"",
            "-j",
            "1",
            "app.log",
        ])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("1: {\"level\""))
        .stdout(predicate::str::contains("\n2: \n3: 2024"));
}

#[test]
fn shows_command_errors_unless_skipping() {
    let dir = setup();
    linefren(dir.path())
        .args(["-p", "echo nope >&2"])
        .write_stdin("x\n")
        .assert()
        .success()
        .stdout("nope\n");
    linefren(dir.path())
        .args(["-p", "echo nope >&2", "-s"])
        .write_stdin("x\n")
        .assert()
        .success()
        .stdout("");
}

#[test]
fn highlights_when_colors_are_forced() {
    let dir = setup();
    linefren(dir.path())
        .args(["--color", "always", "-H", "json", "app.log"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[94m\"level\"\x1b[0m"));
    // Piped output gets highlighted too.
    linefren(dir.path())
        .args([
            "--color",
            "always",
            "-p",
            "sed 's/ERROR/error/'",
            "-s",
            "app.log",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[1;91merror\x1b[0m"));
    linefren(dir.path())
        .args(["--color", "never", "app.log"])
        .assert()
        .success()
        .stdout(LOG);
}

#[test]
fn highlighter_from_environment() {
    let dir = setup();
    linefren(dir.path())
        .args(["--color", "always", "app.log"])
        .env("LINEFREN_HIGHLIGHTER", "none")
        .assert()
        .success()
        .stdout(LOG);
}

#[test]
fn lists_highlighters() {
    let dir = setup();
    linefren(dir.path())
        .arg("--list-highlighters")
        .assert()
        .success()
        .stdout(predicate::str::contains("apache"))
        .stdout(predicate::str::contains("backtrace"))
        .stdout(predicate::str::contains("\x1b[").not());
    linefren(dir.path())
        .args(["-l", "--color", "always"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b["));
}

#[test]
fn loads_rhai_highlighters() {
    let dir = setup();
    std::fs::write(
        dir.path().join("shout.rhai"),
        r#"
        //! Makes ERROR stand out
        fn highlight(t) { regex_spans(t, "ERROR", "reverse") }
        "#,
    )
    .unwrap();
    linefren(dir.path())
        .args(["--rhai", "shout.rhai", "-l"])
        .assert()
        .success()
        .stdout(predicate::str::contains("shout"))
        .stdout(predicate::str::contains("Makes ERROR stand out"));
    linefren(dir.path())
        .args([
            "--rhai",
            "shout.rhai",
            "-H",
            "shout",
            "--color",
            "always",
            "-s",
            "app.log",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("\x1b[7mERROR\x1b[0m"));
}

#[test]
fn warns_about_broken_config_scripts() {
    let dir = setup();
    let scripts = dir.path().join("config").join("highlighters");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(scripts.join("broken.rhai"), "fn highlight(t) {").unwrap();
    std::fs::write(scripts.join("fine.rhai"), "fn highlight(t) { [] }").unwrap();
    linefren(dir.path())
        .arg("-l")
        .assert()
        .success()
        .stdout(predicate::str::contains("fine"))
        .stderr(predicate::str::contains("warning").and(predicate::str::contains("broken.rhai")));
}

#[test]
fn finds_config_via_xdg_and_home() {
    let dir = setup();
    for (var, sub) in [("XDG_CONFIG_HOME", "xdg"), ("HOME", "home/.config")] {
        let scripts = dir.path().join(sub).join("linefren").join("highlighters");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join(format!("from-{var}.rhai")),
            "fn highlight(t) { [] }",
        )
        .unwrap();
        let mut cmd = linefren(dir.path());
        cmd.env_remove("LINEFREN_CONFIG_DIR")
            .env_remove("XDG_CONFIG_HOME");
        let base = dir.path().join(sub.trim_end_matches("/.config"));
        cmd.env(var, base)
            .arg("-l")
            .assert()
            .success()
            .stdout(predicate::str::contains(format!("from-{var}")));
    }
}

#[test]
fn reports_errors() {
    let dir = setup();
    linefren(dir.path())
        .arg("missing.log")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot open missing.log"));
    linefren(dir.path())
        .arg(".")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("is a directory"));
    linefren(dir.path())
        .args(["-H", "nope", "app.log"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown highlighter 'nope'"))
        .stderr(predicate::str::contains("\x1b").not());
    linefren(dir.path())
        .args(["--rhai", "nope.rhai", "app.log"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot read nope.rhai"));
    linefren(dir.path())
        .args(["-n", "0", "app.log"])
        .assert()
        .code(2);
}

#[cfg(target_os = "linux")]
#[test]
fn reports_read_errors() {
    let dir = setup();
    // Reading /proc/self/mem from offset 0 fails with an I/O error.
    linefren(dir.path())
        .args(["app.log", "/proc/self/mem"])
        .assert()
        .code(1)
        .stdout(LOG)
        .stderr(predicate::str::contains("/proc/self/mem"));
}

#[test]
fn handles_a_closed_stdout() {
    let dir = setup();
    let big: String = (0..200_000).map(|i| format!("line {i}\n")).collect();
    std::fs::write(dir.path().join("big.log"), big).unwrap();
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("linefren"))
        .arg(dir.path().join("big.log"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 6];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut first).unwrap();
    assert_eq!(&first, b"line 0");
    drop(child.stdout.take());
    assert!(child.wait().unwrap().success());
}

#[test]
fn shows_colorful_help() {
    let dir = setup();
    linefren(dir.path())
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("--pipe <CMD>"))
        .stdout(predicate::str::contains("tail -f app.log | linefren"));
    linefren(dir.path())
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("linefren "));
}
