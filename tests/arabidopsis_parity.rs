//! Local-only genome-level Arabidopsis parity tests (`Athaliana167` x `Alyrata384`, ShinySyn).
//!
//! All tests in this file are `#[ignore]` so CI skips them by default.
//! Run locally with:
//!
//! ```bash
//! cargo test --test arabidopsis_parity -- --ignored --nocapture
//! ```

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{fixtures_dir, synten_cmd};
use tempfile::TempDir;

fn arabidopsis_dir() -> PathBuf {
    fixtures_dir().join("arabidopsis_shinysyn")
}

fn decode_zst_fixture(filename: &str) -> Vec<u8> {
    let path = arabidopsis_dir().join(format!("{filename}.zst"));
    let compressed =
        fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    zstd::stream::decode_all(compressed.as_slice())
        .unwrap_or_else(|e| panic!("failed to decode {}: {e}", path.display()))
}

fn stage_plain_inputs(dir: &Path, files: &[&str]) {
    for name in files {
        let bytes = decode_zst_fixture(name);
        fs::write(dir.join(name), bytes)
            .unwrap_or_else(|e| panic!("failed to stage {name} in {}: {e}", dir.display()));
    }
}

#[test]
#[ignore = "local genome-level Arabidopsis parity test (skipped in CI); run with --ignored"]
fn arabidopsis_shinysyn_screen_minspan30_simple_matches_jcvi_byte_exact() {
    let dir = TempDir::new().expect("tempdir");
    stage_plain_inputs(
        dir.path(),
        &[
            "Athaliana167.bed",
            "Alyrata384.bed",
            "Athaliana167.Alyrata384.anchors",
        ],
    );

    let out = synten_cmd(dir.path())
        .args([
            "synteny",
            "screen",
            "--minspan=30",
            "--simple",
            "Athaliana167.Alyrata384.anchors",
            "Athaliana167.Alyrata384.anchors.new",
        ])
        .output()
        .expect("run synteny screen");
    assert!(
        out.status.success(),
        "synteny screen failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let actual_new = fs::read(dir.path().join("Athaliana167.Alyrata384.anchors.new"))
        .expect("read Athaliana167.Alyrata384.anchors.new");
    let expected_new = decode_zst_fixture("Athaliana167.Alyrata384.anchors.new");
    assert_eq!(actual_new, expected_new, ".anchors.new must be byte-exact");

    let actual_simple = fs::read(dir.path().join("Athaliana167.Alyrata384.anchors.simple"))
        .expect("read Athaliana167.Alyrata384.anchors.simple");
    let expected_simple = decode_zst_fixture("Athaliana167.Alyrata384.anchors.simple");
    assert_eq!(
        actual_simple, expected_simple,
        ".anchors.simple must be byte-exact"
    );
    assert!(
        !dir.path()
            .join("Athaliana167.Alyrata384.anchors.new.simple")
            .exists(),
        "must not emit .anchors.new.simple"
    );
}

#[test]
#[ignore = "local genome-level Arabidopsis parity test (skipped in CI); run with --ignored"]
fn arabidopsis_shinysyn_simple_noheader_matches_jcvi_byte_exact() {
    let dir = TempDir::new().expect("tempdir");
    stage_plain_inputs(
        dir.path(),
        &[
            "Athaliana167.bed",
            "Alyrata384.bed",
            "Athaliana167.Alyrata384.anchors",
        ],
    );

    let out = synten_cmd(dir.path())
        .args([
            "synteny",
            "simple",
            "Athaliana167.Alyrata384.anchors",
            "--noheader",
        ])
        .output()
        .expect("run synteny simple");
    assert!(
        out.status.success(),
        "synteny simple failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let actual = fs::read(dir.path().join("Athaliana167.Alyrata384.simple"))
        .expect("read Athaliana167.Alyrata384.simple");
    let expected = decode_zst_fixture("Athaliana167.Alyrata384.simple");
    assert_eq!(actual, expected, ".simple must be byte-exact");
}

#[test]
#[ignore = "local genome-level Arabidopsis parity test (skipped in CI); run with --ignored"]
fn arabidopsis_shinysyn_depth_and_depthfile_match_jcvi_byte_exact() {
    let dir = TempDir::new().expect("tempdir");
    stage_plain_inputs(
        dir.path(),
        &[
            "Athaliana167.bed",
            "Alyrata384.bed",
            "Athaliana167.Alyrata384.anchors",
        ],
    );

    let out = synten_cmd(dir.path())
        .args([
            "synteny",
            "depth",
            "Athaliana167.Alyrata384.anchors",
            "--depthfile=Athaliana167.Alyrata384.depth",
        ])
        .output()
        .expect("run synteny depth");
    assert!(
        out.status.success(),
        "synteny depth failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Genome Athaliana167 (27416 genes):"));
    assert!(stdout.contains("Depth 0: 1.38% (377)"));
    assert!(stdout.contains("Depth 1: 91.70% (25140)"));
    assert!(stdout.contains("Depth 2: 6.83% (1872)"));
    assert!(stdout.contains("Depth 3: 0.10% (27)"));
    assert!(stdout.contains("Genome Alyrata384 (31073 genes):"));
    assert!(stdout.contains("Depth 0: 3.17% (986)"));
    assert!(stdout.contains("Depth 1: 90.87% (28235)"));
    assert!(stdout.contains("Depth 2: 5.96% (1852)"));

    let actual_depth = fs::read(dir.path().join("Athaliana167.Alyrata384.depth"))
        .expect("read Athaliana167.Alyrata384.depth");
    let expected_depth = decode_zst_fixture("Athaliana167.Alyrata384.depth");
    assert_eq!(
        actual_depth, expected_depth,
        "58,489-row --depthfile must be byte-exact vs JCVI@90e3811"
    );
}

#[test]
#[ignore = "local genome-level Arabidopsis parity test (skipped in CI); run with --ignored"]
fn arabidopsis_shinysyn_summary_matches_jcvi_exact_on_zst_input() {
    let zst_anchors = arabidopsis_dir().join("Athaliana167.Alyrata384.anchors.zst");
    let out = synten_cmd(&arabidopsis_dir())
        .args(["synteny", "summary"])
        .arg(&zst_anchors)
        .output()
        .expect("run synteny summary");
    assert!(
        out.status.success(),
        "synteny summary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("A total of 22675 anchors in 140 blocks."));
    assert!(stdout.contains(
        "Raw block sizes: Min=4 Max=2152 N=140 Mean=161.96 SD=411.54 Median=7.00 Sum=22675"
    ));
    assert!(stdout.contains(
        "NR block sizes:  Min=4 Max=2144 N=140 Mean=160.71 SD=409.28 Median=7.00 Sum=22499"
    ));
}

#[test]
#[ignore = "local genome-level Arabidopsis parity test (skipped in CI); run with --ignored"]
fn arabidopsis_shinysyn_quota_1x1_matches_jcvi_byte_exact() {
    let dir = TempDir::new().expect("tempdir");
    stage_plain_inputs(
        dir.path(),
        &[
            "Athaliana167.bed",
            "Alyrata384.bed",
            "Athaliana167.Alyrata384.lifted.anchors",
        ],
    );

    let out = synten_cmd(dir.path())
        .args([
            "quota",
            "--quota=1:1",
            "--screen",
            "Athaliana167.Alyrata384.lifted.anchors",
        ])
        .output()
        .expect("run quota 1:1");
    assert!(
        out.status.success(),
        "quota 1:1 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let actual_ids =
        fs::read(dir.path().join("Athaliana167.Alyrata384.lifted.1x1")).expect("read .lifted.1x1");
    let expected_ids = decode_zst_fixture("Athaliana167.Alyrata384.lifted.1x1");
    assert_eq!(actual_ids, expected_ids, ".lifted.1x1 must be byte-exact");

    let actual_anchors = fs::read(
        dir.path()
            .join("Athaliana167.Alyrata384.lifted.1x1.anchors"),
    )
    .expect("read .lifted.1x1.anchors");
    let expected_anchors = decode_zst_fixture("Athaliana167.Alyrata384.lifted.1x1.anchors");
    assert_eq!(
        actual_anchors, expected_anchors,
        ".lifted.1x1.anchors must be byte-exact"
    );
}
