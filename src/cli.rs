//! CLI entry point, argument dispatch, and exit status handling.

use std::ffi::OsString;
use std::process::ExitCode;

/// Execute the `synten` CLI with the given argv iterator.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let _program = args.next();

    match args.next().and_then(|s| s.into_string().ok()).as_deref() {
        Some("--version" | "-V") => {
            println!("synten {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") | None => {
            println!("synten {}", env!("CARGO_PKG_VERSION"));
            println!("Native Rust synteny engine (JCVI MCscan parity + upstream LAST)");
            println!("Usage: synten [--help | --version]");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("synten: unknown argument or unimplemented subcommand: {other}");
            ExitCode::from(2)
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
    fn unknown_arg_exits_two() {
        let code = run([OsString::from("synten"), OsString::from("nope")]);
        assert_eq!(code, ExitCode::from(2));
    }
}
