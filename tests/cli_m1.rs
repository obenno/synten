mod common;

use std::fs;

use common::{copy_fixture_files, fixtures_dir, read_decoded, synten_cmd};
use synten::io::{CompressionCodec, detect_compression};
use tempfile::TempDir;

#[test]
fn blastfilter_cross_small_canonical_zstd_and_jcvi_compat_match_golden() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed", "A.B.last"], dir.path());

    // Canonical default: --compress auto emits zstd-compressed A.B.last.filtered.zst,
    // and BED files are inferred from A.B.last when --qbed/--sbed are omitted.
    let out = synten_cmd(dir.path())
        .args(["blastfilter", "A.B.last"])
        .output()
        .expect("run blastfilter");
    assert!(
        out.status.success(),
        "canonical blastfilter failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let zst_path = dir.path().join("A.B.last.filtered.zst");
    assert!(zst_path.is_file(), "expected canonical .filtered.zst");
    let raw_bytes = fs::read(&zst_path).expect("read .filtered.zst");
    assert_eq!(detect_compression(&raw_bytes), CompressionCodec::Zstd);

    let expected = fs::read_to_string(fixtures_dir().join("cross_small/A.B.last.filtered"))
        .expect("read golden");
    assert_eq!(read_decoded(&zst_path), expected);

    // --jcvi-compat defaults to --compress none (plain text) and writes to --out-dir.
    let compat_out = dir.path().join("compat_out");
    let out = synten_cmd(dir.path())
        .args([
            "blastfilter",
            "A.B.last",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
            "--jcvi-compat",
            "--out-dir",
        ])
        .arg(&compat_out)
        .output()
        .expect("run compat blastfilter");
    assert!(
        out.status.success(),
        "compat blastfilter failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let plain_path = compat_out.join("A.B.last.filtered");
    assert!(
        plain_path.is_file(),
        "expected plain .filtered under --jcvi-compat"
    );
    assert_eq!(
        detect_compression(&fs::read(&plain_path).expect("read plain")),
        CompressionCodec::None
    );
    assert_eq!(
        fs::read_to_string(&plain_path).expect("read text"),
        expected
    );
}

#[test]
fn blastfilter_accepts_snake_and_kebab_flags_for_exclude_and_no_strip_names() {
    // 1) --exclude with --tandem-nmax (kebab-case)
    let dir_ex = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/exclude_pairs",
        &["A.bed", "B.bed", "A.B.last", "prev.anchors"],
        dir_ex.path(),
    );
    let out = synten_cmd(dir_ex.path())
        .args([
            "blastfilter",
            "A.B.last",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
            "--tandem-nmax",
            "0",
            "--exclude",
            "prev.anchors",
            "--compress",
            "none",
        ])
        .output()
        .expect("run blastfilter --exclude");
    assert!(
        out.status.success(),
        "blastfilter --exclude failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected_ex =
        fs::read_to_string(fixtures_dir().join("edge_cases/exclude_pairs/A.B.last.filtered"))
            .expect("read golden");
    assert_eq!(
        fs::read_to_string(dir_ex.path().join("A.B.last.filtered")).expect("read filtered"),
        expected_ex
    );

    // 2) --no_strip_names (snake_case) and --no-strip-names (kebab-case) with --tandem_Nmax
    let dir_ns = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/no_strip_names",
        &["A.bed", "B.bed", "A.B.last"],
        dir_ns.path(),
    );
    let expected_ns =
        fs::read_to_string(fixtures_dir().join("edge_cases/no_strip_names/A.B.last.filtered"))
            .expect("read golden");

    for (flag, tandem_flag, out_name) in [
        ("--no_strip_names", "--tandem_Nmax", "snake.filtered"),
        ("--no-strip-names", "--tandem-nmax", "kebab.filtered"),
    ] {
        let out = synten_cmd(dir_ns.path())
            .args([
                "blastfilter",
                "A.B.last",
                "--qbed",
                "A.bed",
                "--sbed",
                "B.bed",
                tandem_flag,
                "0",
                flag,
                "--compress",
                "none",
                "-o",
                out_name,
            ])
            .output()
            .expect("run blastfilter");
        assert!(
            out.status.success(),
            "blastfilter {flag} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            fs::read_to_string(dir_ns.path().join(out_name)).expect("read out"),
            expected_ns
        );
    }
}

#[test]
fn synteny_scan_and_flat_scan_with_liftover_match_cross_small_golden() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last", "A.B.last.filtered"],
        dir.path(),
    );

    let expected_anchors =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.anchors")).expect("golden anchors");
    let expected_lifted = fs::read_to_string(fixtures_dir().join("cross_small/A.B.lifted.anchors"))
        .expect("golden lifted");

    // Nested JCVI command with snake_case flags
    let out_nested = synten_cmd(dir.path())
        .args([
            "synteny",
            "scan",
            "A.B.last.filtered",
            "A.B.anchors",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
            "--dist",
            "20",
            "--min_size",
            "4",
            "--liftover",
            "A.B.last",
            "--liftover_dist",
            "10",
        ])
        .output()
        .expect("run synteny scan");
    assert!(
        out_nested.status.success(),
        "synteny scan failed: {}",
        String::from_utf8_lossy(&out_nested.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );

    // Flat alias with kebab-case flags & BED inference from A.B.last.filtered
    let out_flat = synten_cmd(dir.path())
        .args([
            "scan",
            "A.B.last.filtered",
            "flat.anchors",
            "--dist",
            "20",
            "--min-size",
            "4",
            "--liftover",
            "A.B.last",
            "--liftover-dist",
            "10",
        ])
        .output()
        .expect("run flat scan");
    assert!(
        out_flat.status.success(),
        "flat scan failed: {}",
        String::from_utf8_lossy(&out_flat.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("flat.anchors")).expect("read flat anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("flat.lifted.anchors")).expect("read flat lifted"),
        expected_lifted
    );
}

#[test]
fn synteny_scan_self_boundaries_and_self_small_liftover_match_golden() {
    // 1) boundary_self_scan with --intrabound 300 and --intrabound 0
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/boundary_self_scan",
        &["S.bed", "S.S.last.filtered"],
        dir.path(),
    );

    let out_300 = synten_cmd(dir.path())
        .args([
            "synteny",
            "scan",
            "S.S.last.filtered",
            "S.S.anchors",
            "--qbed",
            "S.bed",
            "--sbed",
            "S.bed",
            "--dist",
            "20",
            "-n",
            "4",
            "--intrabound",
            "300",
        ])
        .output()
        .expect("run self scan 300");
    assert!(
        out_300.status.success(),
        "self scan 300 failed: {}",
        String::from_utf8_lossy(&out_300.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("S.S.anchors")).expect("read anchors"),
        fs::read_to_string(fixtures_dir().join("edge_cases/boundary_self_scan/S.S.anchors"))
            .expect("golden")
    );

    let out_0 = synten_cmd(dir.path())
        .args([
            "scan",
            "S.S.last.filtered",
            "S.S.anchors.diag40",
            "--qbed",
            "S.bed",
            "--sbed",
            "S.bed",
            "--intrabound",
            "0",
        ])
        .output()
        .expect("run self scan 0");
    assert!(
        out_0.status.success(),
        "self scan 0 failed: {}",
        String::from_utf8_lossy(&out_0.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("S.S.anchors.diag40")).expect("read diag40"),
        fs::read_to_string(fixtures_dir().join("edge_cases/boundary_self_scan/S.S.anchors.diag40"))
            .expect("golden diag40")
    );

    // 2) self_small with inline self pre-filter in scan --liftover S.S.last
    let dir_self = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "self_small",
        &["S.bed", "S.S.last", "S.S.last.P98L0.inverse.filtered"],
        dir_self.path(),
    );
    let out_self = synten_cmd(dir_self.path())
        .args([
            "synteny",
            "scan",
            "S.S.last.P98L0.inverse.filtered",
            "S.S.anchors",
            "--qbed",
            "S.bed",
            "--sbed",
            "S.bed",
            "--liftover",
            "S.S.last",
        ])
        .output()
        .expect("run self_small scan --liftover");
    assert!(
        out_self.status.success(),
        "self_small scan --liftover failed: {}",
        String::from_utf8_lossy(&out_self.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir_self.path().join("S.S.anchors")).expect("read self anchors"),
        fs::read_to_string(fixtures_dir().join("self_small/S.S.anchors")).expect("golden")
    );
    assert_eq!(
        fs::read_to_string(dir_self.path().join("S.S.lifted.anchors")).expect("read self lifted"),
        fs::read_to_string(fixtures_dir().join("self_small/S.S.lifted.anchors")).expect("golden")
    );
}

#[test]
fn synteny_scan_zero_anchors_canonical_exits_zero_vs_jcvi_compat_error() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/zero_anchors",
        &["A.bed", "B.bed", "A.B.last.filtered"],
        dir.path(),
    );

    // Canonical default: writes 0-byte file, warns on stderr, exits 0.
    let out_canon = synten_cmd(dir.path())
        .args([
            "scan",
            "A.B.last.filtered",
            "canon.anchors",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
        ])
        .output()
        .expect("run canonical zero-anchor scan");
    assert!(
        out_canon.status.success(),
        "expected exit 0 in canonical mode, got {:?}: {}",
        out_canon.status,
        String::from_utf8_lossy(&out_canon.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("canon.anchors")).expect("read canon"),
        ""
    );
    assert!(
        String::from_utf8_lossy(&out_canon.stderr).contains("warning:"),
        "expected stderr warning on 0 anchors"
    );

    // --jcvi-compat without --ignore_zero_anchor: exits non-zero (1).
    let out_compat = synten_cmd(dir.path())
        .args([
            "synteny",
            "scan",
            "A.B.last.filtered",
            "compat.anchors",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
            "--jcvi-compat",
        ])
        .output()
        .expect("run compat zero-anchor scan");
    assert_eq!(out_compat.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(dir.path().join("compat.anchors")).expect("read compat"),
        ""
    );

    // --jcvi-compat with --ignore_zero_anchor and --ignore-zero-anchor: exits 0.
    for (flag, out_name) in [
        ("--ignore_zero_anchor", "ignored_snake.anchors"),
        ("--ignore-zero-anchor", "ignored_kebab.anchors"),
    ] {
        let out_ign = synten_cmd(dir.path())
            .args([
                "scan",
                "A.B.last.filtered",
                out_name,
                "--qbed",
                "A.bed",
                "--sbed",
                "B.bed",
                "--jcvi-compat",
                flag,
            ])
            .output()
            .expect("run ignored zero-anchor scan");
        assert!(
            out_ign.status.success(),
            "expected exit 0 with {flag}, got {:?}",
            out_ign.status
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(out_name)).expect("read ignored"),
            ""
        );
    }
}

#[test]
fn synteny_liftover_and_flat_liftover_match_golden_and_support_output_flag() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &[
            "A.bed",
            "B.bed",
            "A.B.last",
            "A.B.last.zst",
            "A.B.1x1.anchors",
        ],
        dir.path(),
    );
    let expected = fs::read_to_string(fixtures_dir().join("cross_small/A.B.1x1.lifted.anchors"))
        .expect("golden 1x1 lifted");

    // Nested JCVI command with default output path (A.B.1x1.lifted.anchors) & BED inference
    let out_nested = synten_cmd(dir.path())
        .args([
            "synteny",
            "liftover",
            "A.B.last",
            "A.B.1x1.anchors",
            "--dist",
            "20",
        ])
        .output()
        .expect("run synteny liftover");
    assert!(
        out_nested.status.success(),
        "synteny liftover failed: {}",
        String::from_utf8_lossy(&out_nested.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.1x1.lifted.anchors")).expect("read lifted"),
        expected
    );

    // Flat alias reading compressed .last.zst with explicit -o and --out-dir
    let custom_dir = dir.path().join("lifted_out");
    let out_flat = synten_cmd(dir.path())
        .args([
            "liftover",
            "A.B.last.zst",
            "A.B.1x1.anchors",
            "--qbed",
            "A.bed",
            "--sbed",
            "B.bed",
            "--dist",
            "20",
            "-o",
            "custom.lifted.anchors",
            "--out-dir",
        ])
        .arg(&custom_dir)
        .output()
        .expect("run flat liftover");
    assert!(
        out_flat.status.success(),
        "flat liftover failed: {}",
        String::from_utf8_lossy(&out_flat.stderr)
    );
    assert_eq!(
        fs::read_to_string(custom_dir.join("custom.lifted.anchors")).expect("read custom lifted"),
        expected
    );
}

#[test]
fn synteny_liftover_edge_cases_and_self_small_match_golden() {
    for rel in [
        "edge_cases/boundary_liftover_dist",
        "edge_cases/equidistant_anchors",
        "edge_cases/score_sync_empty_blocks",
    ] {
        let dir = TempDir::new().expect("tempdir");
        copy_fixture_files(
            rel,
            &["A.bed", "B.bed", "A.B.last", "A.B.anchors"],
            dir.path(),
        );

        let out = synten_cmd(dir.path())
            .args([
                "synteny",
                "liftover",
                "A.B.last",
                "A.B.anchors",
                "--qbed",
                "A.bed",
                "--sbed",
                "B.bed",
                "--dist",
                "10",
            ])
            .output()
            .expect("run edge liftover");
        assert!(
            out.status.success(),
            "liftover failed for {rel}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let expected = fs::read_to_string(fixtures_dir().join(rel).join("A.B.lifted.anchors"))
            .expect("golden");
        assert_eq!(
            fs::read_to_string(dir.path().join("A.B.lifted.anchors")).expect("actual"),
            expected,
            "mismatch for {rel}"
        );
    }

    // Self-comparison liftover with compressed .last.gz
    let dir_self = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "self_small",
        &["S.bed", "S.S.last.gz", "S.S.anchors"],
        dir_self.path(),
    );
    let out_self = synten_cmd(dir_self.path())
        .args([
            "liftover",
            "S.S.last.gz",
            "S.S.anchors",
            "--qbed",
            "S.bed",
            "--sbed",
            "S.bed",
            "--self",
            "--self-remove",
            "98",
        ])
        .output()
        .expect("run self liftover");
    assert!(
        out_self.status.success(),
        "self liftover failed: {}",
        String::from_utf8_lossy(&out_self.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir_self.path().join("S.S.lifted.anchors")).expect("actual self"),
        fs::read_to_string(fixtures_dir().join("self_small/S.S.lifted.anchors")).expect("golden")
    );
}

#[test]
fn catalog_ortholog_and_flat_ortholog_cross_small_match_golden_and_no_dotplot() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed", "A.B.last"], dir.path());

    let expected_filtered =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.last.filtered")).expect("filtered");
    let expected_anchors =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.anchors")).expect("anchors");
    let expected_lifted =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.lifted.anchors")).expect("lifted");

    // 1) Nested JCVI command (canonical default: zstd for .last.filtered, plain for .anchors/.lifted.anchors)
    //    Accepts --no_dotplot silently without requiring --dbtype/--mode.
    let out_nested = synten_cmd(dir.path())
        .args(["catalog", "ortholog", "A", "B", "--no_dotplot"])
        .output()
        .expect("run catalog ortholog");
    assert!(
        out_nested.status.success(),
        "catalog ortholog failed: {}",
        String::from_utf8_lossy(&out_nested.stderr)
    );
    let filtered_zst = dir.path().join("A.B.last.filtered.zst");
    assert!(filtered_zst.is_file(), "expected A.B.last.filtered.zst");
    assert_eq!(
        detect_compression(&fs::read(&filtered_zst).expect("read zst")),
        CompressionCodec::Zstd
    );
    assert_eq!(read_decoded(&filtered_zst), expected_filtered);
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );

    // 2) Flat alias with --no-dotplot, --jcvi-compat (plain default), and --out-dir
    let compat_dir = dir.path().join("compat_out");
    let out_flat = synten_cmd(dir.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--no-dotplot",
            "--jcvi-compat",
            "--out-dir",
        ])
        .arg(&compat_dir)
        .output()
        .expect("run flat ortholog");
    assert!(
        out_flat.status.success(),
        "flat ortholog failed: {}",
        String::from_utf8_lossy(&out_flat.stderr)
    );
    let compat_filtered = compat_dir.join("A.B.last.filtered");
    assert!(
        compat_filtered.is_file(),
        "expected plain A.B.last.filtered"
    );
    assert_eq!(
        detect_compression(&fs::read(&compat_filtered).expect("read plain")),
        CompressionCodec::None
    );
    assert_eq!(
        fs::read_to_string(&compat_filtered).expect("read text"),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(compat_dir.join("A.B.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(compat_dir.join("A.B.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );

    // 3) Explicit --compress gz overrides --jcvi-compat default `none`
    let gz_dir = dir.path().join("gz_out");
    let out_gz = synten_cmd(dir.path())
        .args([
            "catalog",
            "ortholog",
            "A",
            "B",
            "--jcvi-compat",
            "--compress",
            "gz",
            "--out-dir",
        ])
        .arg(&gz_dir)
        .output()
        .expect("run gz ortholog");
    assert!(
        out_gz.status.success(),
        "gz ortholog failed: {}",
        String::from_utf8_lossy(&out_gz.stderr)
    );
    let filtered_gz = gz_dir.join("A.B.last.filtered.gz");
    assert!(filtered_gz.is_file(), "expected A.B.last.filtered.gz");
    assert_eq!(
        detect_compression(&fs::read(&filtered_gz).expect("read gz")),
        CompressionCodec::Gzip
    );
    assert_eq!(read_decoded(&filtered_gz), expected_filtered);
}

#[test]
fn ortholog_reuses_compressed_zst_and_gz_saved_last_inputs_and_prefix_paths() {
    let expected_anchors =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.anchors")).expect("anchors");
    let expected_lifted =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.lifted.anchors")).expect("lifted");

    for compressed_last in ["A.B.last.zst", "A.B.last.gz"] {
        let dir = TempDir::new().expect("tempdir");
        copy_fixture_files(
            "cross_small",
            &["A.bed", "B.bed", compressed_last],
            dir.path(),
        );
        let out = synten_cmd(dir.path())
            .args(["ortholog", "A", "B"])
            .output()
            .expect("run ortholog on compressed .last");
        assert!(
            out.status.success(),
            "ortholog failed on {compressed_last}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("A.B.anchors")).expect("read anchors"),
            expected_anchors,
            "anchors mismatch for {compressed_last}"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("A.B.lifted.anchors")).expect("read lifted"),
            expected_lifted,
            "lifted mismatch for {compressed_last}"
        );
    }

    // Species prefix paths pointing to input dir + separate --out-dir
    let run_dir = TempDir::new().expect("run tempdir");
    let out_dir = run_dir.path().join("out");
    let fx = fixtures_dir().join("cross_small");
    let out = synten_cmd(run_dir.path())
        .args(["catalog", "ortholog"])
        .arg(fx.join("A"))
        .arg(fx.join("B"))
        .args(["--out-dir"])
        .arg(&out_dir)
        .output()
        .expect("run ortholog with path prefixes");
    assert!(
        out.status.success(),
        "path-prefix ortholog failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("A.B.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("A.B.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );
}

#[test]
fn ortholog_self_small_canonical_inline_vs_jcvi_compat_inverse_match_golden() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.last.zst"], dir.path());

    let expected_inverse =
        fs::read_to_string(fixtures_dir().join("self_small/S.S.last.P98L0.inverse"))
            .expect("golden inverse");
    let expected_filtered =
        fs::read_to_string(fixtures_dir().join("self_small/S.S.last.P98L0.inverse.filtered"))
            .expect("golden filtered");
    let expected_anchors =
        fs::read_to_string(fixtures_dir().join("self_small/S.S.anchors")).expect("golden anchors");
    let expected_lifted = fs::read_to_string(fixtures_dir().join("self_small/S.S.lifted.anchors"))
        .expect("golden lifted");

    // Canonical: inline self pre-filter (NO .P98L0.inverse), zstd .filtered.zst
    let canon_out = dir.path().join("canon_out");
    let out_canon = synten_cmd(dir.path())
        .args(["catalog", "ortholog", "S", "S", "--out-dir"])
        .arg(&canon_out)
        .output()
        .expect("run self ortholog canonical");
    assert!(
        out_canon.status.success(),
        "self canonical ortholog failed: {}",
        String::from_utf8_lossy(&out_canon.stderr)
    );
    assert!(
        !canon_out.join("S.S.last.P98L0.inverse").exists(),
        "canonical mode must not emit .P98L0.inverse"
    );
    assert_eq!(
        read_decoded(&canon_out.join("S.S.last.filtered.zst")),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(canon_out.join("S.S.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(canon_out.join("S.S.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );

    // --jcvi-compat: emits plain .P98L0.inverse and plain .filtered
    let compat_out = dir.path().join("compat_out");
    let out_compat = synten_cmd(dir.path())
        .args(["ortholog", "S", "S", "--jcvi-compat", "--out-dir"])
        .arg(&compat_out)
        .output()
        .expect("run self ortholog compat");
    assert!(
        out_compat.status.success(),
        "self compat ortholog failed: {}",
        String::from_utf8_lossy(&out_compat.stderr)
    );
    assert_eq!(
        fs::read_to_string(compat_out.join("S.S.last.P98L0.inverse")).expect("read inverse"),
        expected_inverse
    );
    assert_eq!(
        fs::read_to_string(compat_out.join("S.S.last.filtered")).expect("read filtered"),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(compat_out.join("S.S.anchors")).expect("read anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(compat_out.join("S.S.lifted.anchors")).expect("read lifted"),
        expected_lifted
    );
}

#[test]
fn ortholog_recomputes_downstream_stages_when_cscore_or_dist_changes() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed", "A.B.last"], dir.path());

    let expected_filtered =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.last.filtered")).expect("filtered");
    let expected_anchors =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.anchors")).expect("anchors");
    let expected_lifted =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.lifted.anchors")).expect("lifted");

    // Run 1: default cscore=0.7, dist=20
    let run1 = synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--compress", "none"])
        .output()
        .expect("run 1");
    assert!(run1.status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.last.filtered")).unwrap(),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors")).unwrap(),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.lifted.anchors")).unwrap(),
        expected_lifted
    );

    // Run 2: strict --cscore 0.9999 reuses A.B.last and recomputes fresh outputs (fewer filtered hits)
    let run2 = synten_cmd(dir.path())
        .args([
            "catalog",
            "ortholog",
            "A",
            "B",
            "--cscore",
            "0.9999",
            "--compress",
            "none",
        ])
        .output()
        .expect("run 2");
    assert!(
        run2.status.success(),
        "run 2 failed: {}",
        String::from_utf8_lossy(&run2.stderr)
    );
    let strict_filtered = fs::read_to_string(dir.path().join("A.B.last.filtered")).unwrap();
    assert_ne!(
        strict_filtered, expected_filtered,
        "expected recomputed .filtered with stricter --cscore"
    );
    assert!(
        strict_filtered.lines().count() < expected_filtered.lines().count(),
        "stricter --cscore must drop hits rather than serving stale output"
    );

    // Run 3: back to --cscore 0.7 with tighter --dist 1 and --liftover-dist 1 recomputes fresh .anchors/.lifted.anchors
    let run3 = synten_cmd(dir.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--cscore",
            "0.7",
            "--dist",
            "1",
            "--liftover-dist",
            "1",
            "--compress",
            "none",
        ])
        .output()
        .expect("run 3");
    assert!(
        run3.status.success(),
        "run 3 failed: {}",
        String::from_utf8_lossy(&run3.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.last.filtered")).unwrap(),
        expected_filtered
    );
    let tight_anchors = fs::read_to_string(dir.path().join("A.B.anchors")).unwrap();
    assert_ne!(
        tight_anchors, expected_anchors,
        "expected recomputed .anchors with tighter --dist 1"
    );
    let tight_lifted = fs::read_to_string(dir.path().join("A.B.lifted.anchors")).unwrap();
    assert_ne!(
        tight_lifted, expected_lifted,
        "expected recomputed .lifted.anchors with tighter --dist 1"
    );

    // Run 4: restore defaults -> reproduces exact golden outputs
    let run4 = synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--compress", "none"])
        .output()
        .expect("run 4");
    assert!(run4.status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors")).unwrap(),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.lifted.anchors")).unwrap(),
        expected_lifted
    );
}

#[test]
fn ortholog_missing_saved_last_or_force_align_fails_with_actionable_error() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());

    // Missing saved A.B.last[.zst|.gz] without explicit --dbtype/--mode -> exit 2 with hint.
    let out_missing = synten_cmd(dir.path())
        .args(["catalog", "ortholog", "A", "B"])
        .output()
        .expect("run missing last");
    assert_eq!(out_missing.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out_missing.stderr);
    assert!(
        stderr.contains("A.B.last")
            && stderr.contains("--dbtype")
            && stderr.contains("--jcvi-compat"),
        "expected actionable missing .last / mode diagnostic, got: {stderr}"
    );

    // Present A.B.last with --force-align and no explicit mode -> exit 2 with hint.
    copy_fixture_files("cross_small", &["A.B.last"], dir.path());
    let out_force = synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--force-align"])
        .output()
        .expect("run force-align");
    assert_eq!(out_force.status.code(), Some(2));
    let stderr_force = String::from_utf8_lossy(&out_force.stderr);
    assert!(
        stderr_force.contains("A.B.last") && stderr_force.contains("--dbtype"),
        "expected actionable --force-align mode diagnostic, got: {stderr_force}"
    );

    // Explicit --dbtype prot with missing FASTA -> exit 1 with actionable FASTA diagnostic.
    let out_missing_fasta = synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--force-align", "--dbtype", "prot"])
        .output()
        .expect("run force-align missing fasta");
    assert_eq!(out_missing_fasta.status.code(), Some(1));
    let stderr_fasta = String::from_utf8_lossy(&out_missing_fasta.stderr);
    assert!(
        stderr_fasta.contains("A.pep"),
        "expected missing query FASTA diagnostic, got: {stderr_fasta}"
    );
}

#[test]
fn cli_enforces_exit_codes_and_duplicate_bed_policy() {
    let dir = TempDir::new().expect("tempdir");

    // Exit 2 on invalid arguments / missing required flags / out-of-range values
    let invalid_cases: &[&[&str]] = &[
        &["catalog"],
        &["synteny"],
        &["ortholog", "A"],
        &["blastfilter"],
        &["scan", "only_one"],
        &["liftover", "only_one"],
        &["ortholog", "A", "B", "--compress", "lz4"],
        &["ortholog", "A", "B", "--dbtype", "rna"],
        &["ortholog", "A", "B", "--dbtype", "prot", "--mode", "cds"],
        &["blastfilter", "A.B.last", "--cscore", "1.5"],
        &["blastfilter", "A.B.last", "--self-remove", "101"],
        &["blastfilter", "unparseable"],
    ];
    for args in invalid_cases {
        let out = synten_cmd(dir.path())
            .args(*args)
            .output()
            .expect("run invalid cli case");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {args:?}, got {:?} (stderr: {})",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Exit 0 on subcommand --help
    for args in [
        &["catalog", "--help"][..],
        &["catalog", "ortholog", "--help"][..],
        &["ortholog", "--help"][..],
        &["blastfilter", "--help"][..],
        &["synteny", "--help"][..],
        &["synteny", "scan", "--help"][..],
        &["scan", "--help"][..],
        &["synteny", "liftover", "--help"][..],
        &["liftover", "--help"][..],
    ] {
        let out = synten_cmd(dir.path())
            .args(args)
            .output()
            .expect("run help");
        assert!(
            out.status.success(),
            "expected exit 0 for {args:?}, got {:?}",
            out.status
        );
    }

    // Duplicate BED gene_id: fails fast (exit 1) by default, succeeds under --jcvi-compat
    fs::write(
        dir.path().join("D.bed"),
        "Chr1\t0\t100\tg1\nChr1\t200\t300\tg1\n",
    )
    .unwrap();
    fs::write(dir.path().join("E.bed"), "Chr1\t0\t100\th1\n").unwrap();
    fs::write(
        dir.path().join("D.E.last"),
        "g1\th1\t95.0\t100\t5\t0\t1\t100\t1\t100\t1e-50\t200\n",
    )
    .unwrap();

    let out_dup_fail = synten_cmd(dir.path())
        .args(["blastfilter", "D.E.last", "--compress", "none"])
        .output()
        .expect("run dup bed canonical");
    assert_eq!(out_dup_fail.status.code(), Some(1));

    let out_dup_ok = synten_cmd(dir.path())
        .args(["blastfilter", "D.E.last", "--jcvi-compat"])
        .output()
        .expect("run dup bed compat");
    assert!(
        out_dup_ok.status.success(),
        "expected exit 0 for duplicate BED under --jcvi-compat: {}",
        String::from_utf8_lossy(&out_dup_ok.stderr)
    );
}

#[test]
fn ortholog_handles_zero_anchors_repeated_hsps_and_snake_case_global_aliases() {
    // 1) repeated_hsps end-to-end via ortholog with --tandem_Nmax 0 and --dbtype prot --mode protein
    let dir_rep = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/repeated_hsps",
        &["A.bed", "B.bed", "A.B.last"],
        dir_rep.path(),
    );
    let out_dir = dir_rep.path().join("snake_out");
    let out_rep = synten_cmd(dir_rep.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--tandem_Nmax",
            "0",
            "--dbtype",
            "prot",
            "--mode",
            "protein",
            "--jcvi_compat",
            "--out_dir",
        ])
        .arg(&out_dir)
        .output()
        .expect("run ortholog repeated_hsps");
    assert!(
        out_rep.status.success(),
        "ortholog repeated_hsps failed: {}",
        String::from_utf8_lossy(&out_rep.stderr)
    );
    for file in ["A.B.last.filtered", "A.B.anchors", "A.B.lifted.anchors"] {
        assert_eq!(
            fs::read_to_string(out_dir.join(file)).expect("read actual"),
            fs::read_to_string(fixtures_dir().join("edge_cases/repeated_hsps").join(file))
                .expect("read golden"),
            "mismatch on {file}"
        );
    }

    // 2) zero_anchors end-to-end via ortholog: exit 0 canonical, exit 1 --jcvi-compat, exit 0 --ignore_zero_anchor
    let dir_z = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "edge_cases/zero_anchors",
        &["A.bed", "B.bed", "A.B.last"],
        dir_z.path(),
    );
    let out_canon = synten_cmd(dir_z.path())
        .args(["catalog", "ortholog", "A", "B"])
        .output()
        .expect("run ortholog zero_anchors canonical");
    assert!(out_canon.status.success());
    assert_eq!(
        fs::read_to_string(dir_z.path().join("A.B.anchors")).unwrap(),
        ""
    );
    assert_eq!(
        fs::read_to_string(dir_z.path().join("A.B.lifted.anchors")).unwrap(),
        ""
    );

    let out_compat = synten_cmd(dir_z.path())
        .args(["ortholog", "A", "B", "--jcvi-compat"])
        .output()
        .expect("run ortholog zero_anchors compat");
    assert_eq!(out_compat.status.code(), Some(1));

    let out_ign = synten_cmd(dir_z.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--jcvi-compat",
            "--ignore_zero_anchor",
        ])
        .output()
        .expect("run ortholog zero_anchors ignored");
    assert!(out_ign.status.success());
}

#[test]
fn ortholog_self_jcvi_compat_default_cwd_writes_inverse_to_cwd_not_input_subdir() {
    let dir = TempDir::new().expect("tempdir");
    let inputs_dir = dir.path().join("inputs");
    fs::create_dir(&inputs_dir).expect("create inputs subdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.last"], &inputs_dir);

    let out = synten_cmd(dir.path())
        .args(["ortholog", "inputs/S", "inputs/S", "--jcvi-compat"])
        .output()
        .expect("run ortholog self jcvi-compat with subdir inputs");
    assert!(
        out.status.success(),
        "ortholog self jcvi-compat failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let cwd_inverse = dir.path().join("S.S.last.P98L0.inverse");
    let input_inverse = inputs_dir.join("S.S.last.P98L0.inverse");
    assert!(
        cwd_inverse.is_file(),
        "expected S.S.last.P98L0.inverse in CWD alongside .filtered"
    );
    assert!(
        !input_inverse.exists(),
        "S.S.last.P98L0.inverse must not be written into input subdirectory"
    );

    let golden = fixtures_dir().join("self_small");
    assert_eq!(
        fs::read_to_string(&cwd_inverse).expect("read cwd inverse"),
        fs::read_to_string(golden.join("S.S.last.P98L0.inverse")).expect("read golden inverse")
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("S.S.last.filtered")).expect("read cwd filtered"),
        fs::read_to_string(golden.join("S.S.last.P98L0.inverse.filtered"))
            .expect("read golden filtered")
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("S.S.anchors")).expect("read cwd anchors"),
        fs::read_to_string(golden.join("S.S.anchors")).expect("read golden anchors")
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("S.S.lifted.anchors")).expect("read cwd lifted"),
        fs::read_to_string(golden.join("S.S.lifted.anchors")).expect("read golden lifted")
    );
}

#[test]
fn blastfilter_cli_self_comparison_canonical_inline_vs_jcvi_compat_match_golden() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.last"], dir.path());
    let golden = fixtures_dir().join("self_small");
    let expected_filtered =
        fs::read_to_string(golden.join("S.S.last.P98L0.inverse.filtered")).expect("filtered");
    let expected_inverse =
        fs::read_to_string(golden.join("S.S.last.P98L0.inverse")).expect("inverse");

    // Canonical inline self-comparison: no .P98L0.inverse written, emits .filtered.zst.
    let canon_dir = dir.path().join("canon_out");
    let out_canon = synten_cmd(dir.path())
        .args(["blastfilter", "S.S.last", "--out-dir"])
        .arg(&canon_dir)
        .output()
        .expect("run self blastfilter canonical");
    assert!(
        out_canon.status.success(),
        "self canonical blastfilter failed: {}",
        String::from_utf8_lossy(&out_canon.stderr)
    );
    assert!(
        !canon_dir.join("S.S.last.P98L0.inverse").exists(),
        "canonical self blastfilter must not write .P98L0.inverse"
    );
    let canon_filtered = canon_dir.join("S.S.last.filtered.zst");
    assert!(canon_filtered.is_file());
    assert_eq!(read_decoded(&canon_filtered), expected_filtered);

    // --jcvi-compat self-comparison: emits plain .P98L0.inverse and plain .filtered.
    let compat_dir = dir.path().join("compat_out");
    let out_compat = synten_cmd(dir.path())
        .args(["blastfilter", "S.S.last", "--jcvi-compat", "--out-dir"])
        .arg(&compat_dir)
        .output()
        .expect("run self blastfilter compat");
    assert!(
        out_compat.status.success(),
        "self compat blastfilter failed: {}",
        String::from_utf8_lossy(&out_compat.stderr)
    );
    assert_eq!(
        fs::read_to_string(compat_dir.join("S.S.last.P98L0.inverse")).expect("read inverse"),
        expected_inverse
    );
    assert_eq!(
        fs::read_to_string(compat_dir.join("S.S.last.filtered")).expect("read filtered"),
        expected_filtered
    );
}

#[test]
fn explicit_self_flag_with_distinct_sbed_path_uses_qbed_consistently_across_cli_stages() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.last"], dir.path());
    // Distinct --sbed path with mismatched/smaller content: under explicit --self,
    // CLI `load_beds` must reuse `qbed` and never fail/panic/corrupt gene IDs.
    fs::write(dir.path().join("other.bed"), "ChrX\t0\t100\tOther0\t0\t+\n").unwrap();

    let golden = fixtures_dir().join("self_small");
    let out_dir = dir.path().join("out");

    let out_filter = synten_cmd(dir.path())
        .args([
            "blastfilter",
            "S.S.last",
            "--qbed",
            "S.bed",
            "--sbed",
            "other.bed",
            "--self",
            "--compress",
            "none",
            "--out-dir",
        ])
        .arg(&out_dir)
        .output()
        .expect("run --self blastfilter");
    assert!(
        out_filter.status.success(),
        "--self blastfilter failed: {}",
        String::from_utf8_lossy(&out_filter.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("S.S.last.filtered")).unwrap(),
        fs::read_to_string(golden.join("S.S.last.P98L0.inverse.filtered")).unwrap()
    );

    let out_scan = synten_cmd(dir.path())
        .args([
            "scan",
            "out/S.S.last.filtered",
            "S.S.anchors",
            "--qbed",
            "S.bed",
            "--sbed",
            "other.bed",
            "--self",
            "--liftover",
            "S.S.last",
            "--out-dir",
        ])
        .arg(&out_dir)
        .output()
        .expect("run --self scan");
    assert!(
        out_scan.status.success(),
        "--self scan failed: {}",
        String::from_utf8_lossy(&out_scan.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("S.S.anchors")).unwrap(),
        fs::read_to_string(golden.join("S.S.anchors")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("S.S.lifted.anchors")).unwrap(),
        fs::read_to_string(golden.join("S.S.lifted.anchors")).unwrap()
    );
}

#[test]
fn liftover_and_scan_out_dir_rebase_default_and_explicit_outputs() {
    let dir = TempDir::new().expect("tempdir");
    let inputs = dir.path().join("inputs");
    fs::create_dir(&inputs).expect("create inputs dir");
    copy_fixture_files(
        "cross_small",
        &[
            "A.bed",
            "B.bed",
            "A.B.last",
            "A.B.last.filtered",
            "A.B.anchors",
        ],
        &inputs,
    );
    let golden = fixtures_dir().join("cross_small");
    let expected_anchors = fs::read_to_string(golden.join("A.B.anchors")).expect("anchors");
    let expected_lifted = fs::read_to_string(golden.join("A.B.lifted.anchors")).expect("lifted");

    // 1) `liftover --out-dir` without `-o` rebases `inputs/A.B.anchors` -> `<out-dir>/A.B.lifted.anchors`.
    let liftover_out = dir.path().join("liftover_out");
    let out_lo = synten_cmd(dir.path())
        .args([
            "liftover",
            "inputs/A.B.last",
            "inputs/A.B.anchors",
            "--out-dir",
        ])
        .arg(&liftover_out)
        .output()
        .expect("run liftover --out-dir without -o");
    assert!(
        out_lo.status.success(),
        "liftover --out-dir failed: {}",
        String::from_utf8_lossy(&out_lo.stderr)
    );
    assert_eq!(
        fs::read_to_string(liftover_out.join("A.B.lifted.anchors")).expect("read rebased lifted"),
        expected_lifted
    );
    assert!(
        !inputs.join("A.B.lifted.anchors").exists(),
        "liftover --out-dir must not write into input directory"
    );

    // 2) `scan --out-dir` with `--liftover` writes both `.anchors` and `.lifted.anchors` under `--out-dir`.
    let scan_out = dir.path().join("scan_out");
    let out_scan = synten_cmd(dir.path())
        .args([
            "scan",
            "inputs/A.B.last.filtered",
            "A.B.anchors",
            "--liftover",
            "inputs/A.B.last",
            "--out-dir",
        ])
        .arg(&scan_out)
        .output()
        .expect("run scan --out-dir with --liftover");
    assert!(
        out_scan.status.success(),
        "scan --out-dir failed: {}",
        String::from_utf8_lossy(&out_scan.stderr)
    );
    assert_eq!(
        fs::read_to_string(scan_out.join("A.B.anchors")).expect("read scan anchors"),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(scan_out.join("A.B.lifted.anchors")).expect("read scan lifted"),
        expected_lifted
    );
}

#[test]
fn bed_inference_finds_sibling_directory_beds_and_supports_partial_explicit_flags() {
    let dir = TempDir::new().expect("tempdir");
    let inputs = dir.path().join("inputs");
    fs::create_dir(&inputs).expect("create inputs dir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed", "A.B.last"], &inputs);

    let expected_filtered =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.last.filtered")).expect("golden");

    // 1) Sibling-directory lookup: inputs/A.B.last infers inputs/A.bed and inputs/B.bed (none in CWD).
    let out_sibling = dir.path().join("out_sibling");
    let run_sibling = synten_cmd(dir.path())
        .args([
            "blastfilter",
            "inputs/A.B.last",
            "--compress",
            "none",
            "--out-dir",
        ])
        .arg(&out_sibling)
        .output()
        .expect("run sibling bed inference");
    assert!(
        run_sibling.status.success(),
        "sibling bed inference failed: {}",
        String::from_utf8_lossy(&run_sibling.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_sibling.join("A.B.last.filtered")).unwrap(),
        expected_filtered
    );

    // 2) Partial explicit --qbed with inferred --sbed (inputs/B.bed), and explicit --sbed with inferred --qbed.
    let custom_q = dir.path().join("custom_q.bed");
    let custom_s = dir.path().join("custom_s.bed");
    fs::copy(inputs.join("A.bed"), &custom_q).expect("copy custom_q");
    fs::copy(inputs.join("B.bed"), &custom_s).expect("copy custom_s");

    let out_partial_q = dir.path().join("out_partial_q");
    let run_q = synten_cmd(dir.path())
        .args([
            "blastfilter",
            "inputs/A.B.last",
            "--qbed",
            "custom_q.bed",
            "--compress",
            "none",
            "--out-dir",
        ])
        .arg(&out_partial_q)
        .output()
        .expect("run explicit --qbed with inferred --sbed");
    assert!(
        run_q.status.success(),
        "explicit --qbed with inferred --sbed failed: {}",
        String::from_utf8_lossy(&run_q.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_partial_q.join("A.B.last.filtered")).unwrap(),
        expected_filtered
    );

    let out_partial_s = dir.path().join("out_partial_s");
    let run_s = synten_cmd(dir.path())
        .args([
            "blastfilter",
            "inputs/A.B.last",
            "--sbed",
            "custom_s.bed",
            "--compress",
            "none",
            "--out-dir",
        ])
        .arg(&out_partial_s)
        .output()
        .expect("run explicit --sbed with inferred --qbed");
    assert!(
        run_s.status.success(),
        "explicit --sbed with inferred --qbed failed: {}",
        String::from_utf8_lossy(&run_s.stderr)
    );
    assert_eq!(
        fs::read_to_string(out_partial_s.join("A.B.last.filtered")).unwrap(),
        expected_filtered
    );
}
