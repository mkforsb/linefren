use clap::Parser;
use linefren::cli::{Cli, run};
use std::io::IsTerminal;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let prefix = if std::io::stderr().is_terminal() {
                "\x1b[1;31mlinefren:\x1b[0m"
            } else {
                "linefren:"
            };
            eprintln!("{prefix} {e:#}");
            ExitCode::from(2)
        }
    }
}
