mod common;

use tempfile::TempDir;

#[test]
fn cli_version_runs_offline_and_exits_zero() {
    let dir = TempDir::new().expect("create tempdir");
    let out = common::synten_cmd(dir.path())
        .arg("--version")
        .output()
        .expect("spawn synten");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}",
        out.status
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        stdout.trim(),
        format!("synten {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn cli_help_and_no_args_run_offline_and_exits_zero() {
    let dir = TempDir::new().expect("create tempdir");
    for args in [&["--help"][..], &["-h"][..], &[][..]] {
        let out = common::synten_cmd(dir.path())
            .args(args)
            .output()
            .expect("spawn synten");
        assert!(
            out.status.success(),
            "expected exit 0 for args {args:?}, got {:?}",
            out.status
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("Usage:"), "missing Usage in help: {stdout}");
        assert!(
            stdout.contains("--version"),
            "missing --version flag in help: {stdout}"
        );
    }
}

#[test]
fn cli_unknown_flag_exits_two() {
    let dir = TempDir::new().expect("create tempdir");
    let out = common::synten_cmd(dir.path())
        .arg("--unknown-flag")
        .output()
        .expect("spawn synten");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        !out.stderr.is_empty(),
        "expected diagnostic on stderr for invalid flag"
    );
}

#[test]
fn cli_unknown_subcommand_exits_two() {
    let dir = TempDir::new().expect("create tempdir");
    let out = common::synten_cmd(dir.path())
        .arg("nope")
        .output()
        .expect("spawn synten");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        !out.stderr.is_empty(),
        "expected diagnostic on stderr for unknown argument"
    );
}
