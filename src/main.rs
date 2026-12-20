use std::process::ExitCode;

fn main() -> ExitCode {
    synten::cli::run(std::env::args_os())
}
