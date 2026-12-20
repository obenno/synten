//! CLI entry point, argument dispatch, and exit status handling.

use std::ffi::OsString;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};

#[derive(Debug, Parser)]
#[command(
    name = "synten",
    version,
    about = "Native Rust synteny engine (JCVI MCscan parity + upstream LAST)"
)]
struct Cli {}

/// Execute the `synten` CLI with the given argv iterator.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    match Cli::try_parse_from(args) {
        Ok(_cli) => {
            let mut cmd = Cli::command();
            let _ = cmd.print_help();
            println!();
            ExitCode::SUCCESS
        }
        Err(err) => {
            let _ = err.print();
            if err.exit_code() == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_exits_zero() {
        let code = run([OsString::from("synten"), OsString::from("--version")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn help_exits_zero() {
        let code = run([OsString::from("synten"), OsString::from("--help")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn no_args_exits_zero() {
        let code = run([OsString::from("synten")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn unknown_arg_exits_two() {
        let code = run([OsString::from("synten"), OsString::from("nope")]);
        assert_eq!(code, ExitCode::from(2));
    }
}
