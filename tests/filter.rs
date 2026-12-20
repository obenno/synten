mod common;

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use common::{fixtures_dir, read_decoded as read_all_decoded};
use synten::filter::{
    DEFAULT_SELF_REMOVE, FilterConfig, default_filtered_path, filter_blast_file,
    inverse_output_path, is_self_comparison, normalize_gene_id, self_prefilter_drops_hit,
};
use synten::io::{
    BedIndex, BedParseOptions, BlastTabLine, CompressMode, CompressionCodec, IoError, create_writer,
};
use tempfile::tempdir;

fn test_line<'a>(
    query: &'a str,
    subject: &'a str,
    pctid: f64,
    evalue: f64,
    score: f64,
) -> BlastTabLine<'a> {
    BlastTabLine {
        query,
        subject,
        pctid,
        hitlen: 200,
        nmismatch: 0,
        ngaps: 0,
        qstart: 1,
        qstop: 200,
        sstart: 1,
        sstop: 200,
        evalue,
        score,
        raw_tail: "",
        line_number: 1,
    }
}

#[test]
fn normalize_gene_id_applies_pipe_ev_and_single_char_dot_rules() {
    // Truncate at first pipe, then strip 1-char suffix after last dot.
    assert_eq!(normalize_gene_id("geneA.1", true), "geneA");
    assert_eq!(normalize_gene_id("geneC.1|desc|extra", true), "geneC");
    assert_eq!(normalize_gene_id("A1g02.1|iso", true), "A1g02");

    // Multi-char suffix after last dot is preserved.
    assert_eq!(normalize_gene_id("geneB.10|tag", true), "geneB.10");
    assert_eq!(normalize_gene_id("geneB.10", true), "geneB.10");

    // `ev*` prefix preserves single-char dot suffix while still stripping after `|`.
    assert_eq!(normalize_gene_id("ev123.1|desc", true), "ev123.1");
    assert_eq!(normalize_gene_id("ev123.1", true), "ev123.1");

    // Multiple dots: only last dot checked.
    assert_eq!(normalize_gene_id("At1g01010.v2.1", true), "At1g01010.v2");
    assert_eq!(
        normalize_gene_id("At1g01010.v2.12", true),
        "At1g01010.v2.12"
    );

    // No dot or pipe: unchanged.
    assert_eq!(normalize_gene_id("plain_gene", true), "plain_gene");

    // `--no_strip_names` (strip_names = false) preserves everything verbatim.
    assert_eq!(normalize_gene_id("geneA.1", false), "geneA.1");
    assert_eq!(normalize_gene_id("geneC.1|iso", false), "geneC.1|iso");
    assert_eq!(normalize_gene_id("ev123.1|desc", false), "ev123.1|desc");
}

#[test]
fn self_comparison_detects_explicit_flag_and_canonical_bed_paths() {
    let dir = tempdir().unwrap();
    let bed_a = dir.path().join("A.bed");
    let bed_b = dir.path().join("B.bed");
    std::fs::write(&bed_a, "Chr1\t0\t100\tg1\n").unwrap();
    std::fs::write(&bed_b, "Chr1\t0\t100\tg1\n").unwrap();

    // Same file via non-canonical path (`dir/sub/../A.bed` vs `dir/A.bed`).
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let non_canonical = sub.join("..").join("A.bed");

    assert!(is_self_comparison(&bed_a, &bed_a, false));
    assert!(is_self_comparison(&bed_a, &non_canonical, false));
    assert!(!is_self_comparison(&bed_a, &bed_b, false));
    assert!(is_self_comparison(&bed_a, &bed_b, true));
    assert!(!is_self_comparison(
        Path::new("nonexistent_a.bed"),
        Path::new("nonexistent_b.bed"),
        false
    ));
}

#[test]
fn self_prefilter_enforces_raw_self_and_strict_pctid_evalue_boundaries() {
    // Identical raw query/subject dropped regardless of pctid/evalue.
    assert!(self_prefilter_drops_hit(
        &test_line("Sg01.1", "Sg01.1", 50.0, 0.5, 300.0),
        DEFAULT_SELF_REMOVE
    ));

    // Distinct raw isoforms that normalize to same gene are NOT dropped by raw self check.
    assert!(!self_prefilter_drops_hit(
        &test_line("Sg01.1", "Sg01.2", 95.0, 0.5, 300.0),
        DEFAULT_SELF_REMOVE
    ));

    // Boundary: pctid == 98.0 && evalue == 0.01 -> dropped.
    assert!(self_prefilter_drops_hit(
        &test_line("Sg01", "Sg02", 98.0, 0.01, 400.0),
        DEFAULT_SELF_REMOVE
    ));

    // Boundary: pctid == 97.99 && evalue == 0.01 -> kept.
    assert!(!self_prefilter_drops_hit(
        &test_line("Sg01", "Sg03", 97.99, 0.01, 395.0),
        DEFAULT_SELF_REMOVE
    ));

    // Boundary: pctid == 98.0 && evalue == 0.011 -> kept.
    assert!(!self_prefilter_drops_hit(
        &test_line("Sg01", "Sg04", 98.0, 0.011, 390.0),
        DEFAULT_SELF_REMOVE
    ));

    // High pctid with evalue > 0.01 -> kept.
    assert!(!self_prefilter_drops_hit(
        &test_line("S1g001", "S2g015", 99.0, 0.05, 150.0),
        DEFAULT_SELF_REMOVE
    ));
}

#[test]
fn edge_boundary_cscore_matches_jcvi_golden_byte_for_byte() {
    let fx = fixtures_dir().join("edge_cases/boundary_cscore");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let cfg = FilterConfig {
        tandem_nmax: 0,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("A.B.last"),
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    let actual = fs::read_to_string(&out.filtered_path).unwrap();
    let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(out.stats.filtered_hits, 2);
}

#[test]
fn edge_id_normalization_and_no_strip_names_match_jcvi_golden() {
    for (case, no_strip_names) in [("id_normalization", false), ("no_strip_names", true)] {
        let fx = fixtures_dir().join("edge_cases").join(case);
        let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
        let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
        let dir = tempdir().unwrap();

        let cfg = FilterConfig {
            tandem_nmax: 0,
            no_strip_names,
            compress: CompressMode::None,
            ..FilterConfig::default()
        };
        let out = filter_blast_file(
            fx.join("A.B.last"),
            &qbed,
            &sbed,
            dir.path().join("A.B.last.filtered"),
            &cfg,
        )
        .unwrap();

        let actual = fs::read_to_string(&out.filtered_path).unwrap();
        let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();
        assert_eq!(actual, expected, "mismatch in {case}");
    }
}

#[test]
fn edge_exclude_pairs_applies_symmetrically_before_pass1_maxima() {
    let fx = fixtures_dir().join("edge_cases/exclude_pairs");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let cfg = FilterConfig {
        tandem_nmax: 0,
        compress: CompressMode::None,
        exclude_anchors: Some(fx.join("prev.anchors")),
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("A.B.last"),
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    let actual = fs::read_to_string(&out.filtered_path).unwrap();
    let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(out.stats.excluded_hits, 1);
}

#[test]
fn edge_repeated_hsps_keeps_highest_score_and_preserves_stable_tie_order() {
    let fx = fixtures_dir().join("edge_cases/repeated_hsps");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let cfg = FilterConfig {
        tandem_nmax: 0,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("A.B.last"),
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    let actual = fs::read_to_string(&out.filtered_path).unwrap();
    let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn edge_boundary_self_prefilter_inline_vs_jcvi_compat_inverse_file() {
    let fx = fixtures_dir().join("edge_cases/boundary_self_prefilter");
    let sbed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).unwrap();

    // Canonical mode: inline self pre-filter, no .P98L0.inverse emitted, default auto zstd.
    let canonical_dir = tempdir().unwrap();
    let canonical_cfg = FilterConfig {
        tandem_nmax: 0,
        is_self: true,
        ..FilterConfig::default()
    };
    let canonical_out = filter_blast_file(
        fx.join("S.S.last"),
        &sbed,
        &sbed,
        canonical_dir.path().join("S.S.last.filtered"),
        &canonical_cfg,
    )
    .unwrap();

    assert_eq!(canonical_out.inverse_path, None);
    assert!(!canonical_dir.path().join("S.S.last.P98L0.inverse").exists());
    assert_eq!(
        canonical_out.filtered_path,
        canonical_dir.path().join("S.S.last.filtered.zst")
    );
    let expected_filtered = fs::read_to_string(fx.join("S.S.last.P98L0.inverse.filtered")).unwrap();
    assert_eq!(
        read_all_decoded(&canonical_out.filtered_path),
        expected_filtered
    );

    // --jcvi-compat mode: plain text + emits byte-exact S.S.last.P98L0.inverse.
    let compat_dir = tempdir().unwrap();
    let compat_cfg = FilterConfig {
        tandem_nmax: 0,
        is_self: true,
        compress: CompressMode::None,
        jcvi_compat: true,
        ..FilterConfig::default()
    };
    let compat_out = filter_blast_file(
        fx.join("S.S.last"),
        &sbed,
        &sbed,
        compat_dir.path().join("S.S.last.filtered"),
        &compat_cfg,
    )
    .unwrap();

    let inverse_path = compat_out.inverse_path.expect("expected .P98L0.inverse");
    assert_eq!(
        inverse_path,
        compat_dir.path().join("S.S.last.P98L0.inverse")
    );
    assert_eq!(
        fs::read_to_string(&inverse_path).unwrap(),
        fs::read_to_string(fx.join("S.S.last.P98L0.inverse")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(&compat_out.filtered_path).unwrap(),
        expected_filtered
    );
}

#[test]
fn missing_bed_ids_are_dropped_and_reported_in_stats() {
    let dir = tempdir().unwrap();
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t100\tAq1\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t100\tBs1\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast_path = dir.path().join("A.B.last");
    fs::write(
        &blast_path,
        concat!(
            "MissingQ1.1\tBs1\t95.00\t200\t5\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "Aq1\tMissingS1\t95.00\t200\t5\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "Aq1\tBs1\t90.00\t180\t10\t0\t1\t180\t1\t180\t1e-40\t400\n",
        ),
    )
    .unwrap();

    let cfg = FilterConfig {
        tandem_nmax: 0,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast_path,
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(out.stats.raw_hits, 3);
    assert_eq!(out.stats.missing_bed_hits, 2);
    assert_eq!(
        out.stats.missing_id_examples,
        vec!["MissingQ1".to_string(), "MissingS1".to_string()]
    );
    assert_eq!(out.stats.filtered_hits, 1);
    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        "Aq1\tBs1\t90.00\t180\t10\t0\t1\t180\t1\t180\t1e-40\t400\n"
    );
}

#[test]
fn edge_boundary_tandem_evalue_matches_jcvi_golden_byte_for_byte() {
    let fx = fixtures_dir().join("edge_cases/boundary_tandem_evalue");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let cfg = FilterConfig {
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("A.B.last"),
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    let actual = fs::read_to_string(&out.filtered_path).unwrap();
    let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(out.stats.tandem_clusters_q, 2);
    assert_eq!(out.stats.tandem_clusters_s, 0);
}

#[test]
fn cross_small_matches_jcvi_golden_across_plain_zst_gz_and_compress_modes() {
    let fx = fixtures_dir().join("cross_small");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let expected = fs::read_to_string(fx.join("A.B.last.filtered")).unwrap();

    for (input_name, compress, expected_ext) in [
        ("A.B.last", CompressMode::None, "A.B.last.filtered"),
        ("A.B.last.zst", CompressMode::Auto, "A.B.last.filtered.zst"),
        ("A.B.last.gz", CompressMode::Gz, "A.B.last.filtered.gz"),
    ] {
        let dir = tempdir().unwrap();
        let cfg = FilterConfig {
            compress,
            ..FilterConfig::default()
        };
        let out = filter_blast_file(
            fx.join(input_name),
            &qbed,
            &sbed,
            dir.path().join("A.B.last.filtered"),
            &cfg,
        )
        .unwrap();

        assert_eq!(out.filtered_path, dir.path().join(expected_ext));
        assert_eq!(
            read_all_decoded(&out.filtered_path),
            expected,
            "mismatch for {input_name} with {compress:?}"
        );
    }
}

#[test]
fn self_small_matches_jcvi_golden_inline_and_jcvi_compat_across_codecs() {
    let fx = fixtures_dir().join("self_small");
    let sbed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).unwrap();
    let expected_filtered = fs::read_to_string(fx.join("S.S.last.P98L0.inverse.filtered")).unwrap();
    let expected_inverse = fs::read_to_string(fx.join("S.S.last.P98L0.inverse")).unwrap();

    for input_name in ["S.S.last", "S.S.last.zst", "S.S.last.gz"] {
        // Canonical inline mode: no .P98L0.inverse file, auto zstd .filtered.zst.
        let dir = tempdir().unwrap();
        let cfg = FilterConfig {
            is_self: true,
            ..FilterConfig::default()
        };
        let out = filter_blast_file(
            fx.join(input_name),
            &sbed,
            &sbed,
            dir.path().join("S.S.last.filtered"),
            &cfg,
        )
        .unwrap();
        assert_eq!(out.inverse_path, None);
        assert!(!dir.path().join("S.S.last.P98L0.inverse").exists());
        assert_eq!(
            read_all_decoded(&out.filtered_path),
            expected_filtered,
            "inline mismatch for {input_name}"
        );

        // --jcvi-compat mode: plain text .filtered + byte-exact .P98L0.inverse.
        let compat_dir = tempdir().unwrap();
        let compat_cfg = FilterConfig {
            is_self: true,
            compress: CompressMode::None,
            jcvi_compat: true,
            ..FilterConfig::default()
        };
        let compat_out = filter_blast_file(
            fx.join(input_name),
            &sbed,
            &sbed,
            compat_dir.path().join("S.S.last.filtered"),
            &compat_cfg,
        )
        .unwrap();
        let inv = compat_out.inverse_path.expect("expected inverse file");
        assert_eq!(inv, compat_dir.path().join("S.S.last.P98L0.inverse"));
        assert_eq!(fs::read_to_string(&inv).unwrap(), expected_inverse);
        assert_eq!(
            fs::read_to_string(&compat_out.filtered_path).unwrap(),
            expected_filtered
        );
    }
}

#[test]
fn edge_zero_anchors_filtered_matches_jcvi_golden() {
    let fx = fixtures_dir().join("edge_cases/zero_anchors");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).unwrap();
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let cfg = FilterConfig {
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("A.B.last"),
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        fs::read_to_string(fx.join("A.B.last.filtered")).unwrap()
    );
}

#[test]
fn tandem_collapse_never_merges_across_chromosomes_even_at_adjacent_ranks() {
    let dir = tempdir().unwrap();
    // A1 is last gene on Chr1 (rank 0); A2 is first gene on Chr2 (rank 1 -> diff == 1 <= 10).
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tA1\nChr2\t0\t3000\tA2\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tB1\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast = dir.path().join("A.B.last");
    fs::write(
        &blast,
        concat!(
            "A1\tB1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "A2\tB1\t94.00\t195\t11\t0\t1\t195\t1\t195\t1e-48\t480\n",
        ),
    )
    .unwrap();

    let cfg = FilterConfig {
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast,
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(out.stats.tandem_clusters_q, 0);
    assert_eq!(out.stats.filtered_hits, 2);
}

#[test]
fn self_tandem_collapse_merges_query_and_subject_clusters_and_drops_remapped_self_hits() {
    let dir = tempdir().unwrap();
    // Chr1: G0 (span 999), G1 (span 2999 - longest), G2 (span 999)
    // Chr2: P0 (span 999), P1 (span 999)
    // Hits:
    // - (G0, P0) and (G1, P0) => query-side cluster {G0, G1}
    // - (G1, G2) not needed; instead (P1, G1) and (P1, G2) => wait: on self, G1/G2 have lower ranks than P1,
    //   so folded as (G1, P1) and (G2, P1). To make one cluster query-side and one subject-side:
    //   Put anchor partner X0 on Chr0 (rank 0) and partner Y0 on Chr2 (rank 4).
    //   - (X0, G1) & (X0, G2) -> subject-side tandem cluster {G1, G2} (sharing query X0)
    //   - (G0, Y0) & (G1, Y0) -> query-side tandem cluster {G0, G1} (sharing subject Y0)
    //   Merged self cluster must be {G0, G1, G2} with Representative G1 (span 2999)!
    //   Plus a direct hit (G0, G2) must remap to (G1, G1) and be dropped!
    let sbed = BedIndex::from_reader(
        concat!(
            "Chr0\t0\t1000\tX0\n",
            "Chr1\t0\t1000\tG0\n",
            "Chr1\t5000\t8000\tG1\n",
            "Chr1\t10000\t11000\tG2\n",
            "Chr2\t0\t1000\tY0\n",
        )
        .as_bytes(),
        "S.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast = dir.path().join("S.S.last");
    fs::write(
        &blast,
        concat!(
            "X0\tG1\t92.00\t200\t15\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "X0\tG2\t91.00\t195\t17\t0\t1\t195\t1\t195\t1e-48\t480\n",
            "G0\tY0\t92.00\t200\t15\t0\t1\t200\t1\t200\t1e-50\t510\n",
            "G1\tY0\t91.00\t195\t17\t0\t1\t195\t1\t195\t1e-48\t490\n",
            "G0\tG2\t90.00\t190\t19\t0\t1\t190\t1\t190\t1e-45\t470\n",
        ),
    )
    .unwrap();

    let cfg = FilterConfig {
        is_self: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast,
        &sbed,
        &sbed,
        dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap();

    let actual = fs::read_to_string(&out.filtered_path).unwrap();
    // G0->Y0 (510) remaps to G1->Y0 (510), winning over G1->Y0 (490).
    // X0->G1 (500) wins over X0->G2 (480) remapped to X0->G1.
    // G0->G2 (470) remaps to G1->G1 and is dropped!
    assert_eq!(
        actual,
        concat!(
            "G1\tY0\t92.00\t200\t15\t0\t1\t200\t1\t200\t1e-50\t510\n",
            "X0\tG1\t92.00\t200\t15\t0\t1\t200\t1\t200\t1e-50\t500\n",
        )
    );
}

#[test]
fn empty_and_comment_only_blast_produces_empty_filtered() {
    let dir = tempdir().unwrap();
    let bed = BedIndex::from_reader(
        "Chr1\t0\t1000\tA1\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast = dir.path().join("A.B.last");
    fs::write(&blast, "# comment only\n\n").unwrap();

    let cfg = FilterConfig {
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast,
        &bed,
        &bed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(out.stats.raw_hits, 0);
    assert_eq!(out.stats.filtered_hits, 0);
    assert_eq!(fs::read_to_string(&out.filtered_path).unwrap(), "");
}

#[test]
fn path_helpers_build_filtered_and_inverse_paths_consistently() {
    assert_eq!(
        default_filtered_path("data/A.B.last", None),
        PathBuf::from("data/A.B.last.filtered")
    );
    assert_eq!(
        default_filtered_path("data/A.B.last.zst", None),
        PathBuf::from("data/A.B.last.filtered")
    );
    assert_eq!(
        default_filtered_path("data/A.B.last.gz", Some(Path::new("/tmp/out"))),
        PathBuf::from("/tmp/out/A.B.last.filtered")
    );
    assert_eq!(
        inverse_output_path("data/S.S.last.zst", Some(Path::new("/tmp/out")), 98.0),
        PathBuf::from("/tmp/out/S.S.last.P98L0.inverse")
    );
    assert_eq!(
        inverse_output_path("S.S.last", None, 95.0),
        PathBuf::from("S.S.last.P95L0.inverse")
    );
    // Idempotent when base path already ends with matching `.P{int(self_remove)}L0.inverse`.
    assert_eq!(
        inverse_output_path("S.S.last.P98L0.inverse", None, 98.0),
        PathBuf::from("S.S.last.P98L0.inverse")
    );
    assert_eq!(
        inverse_output_path(
            "data/S.S.last.P98L0.inverse.zst",
            Some(Path::new("/tmp/out")),
            98.0
        ),
        PathBuf::from("/tmp/out/S.S.last.P98L0.inverse")
    );
    assert_eq!(
        inverse_output_path("S.S.last.P95L0.inverse", None, 95.0),
        PathBuf::from("S.S.last.P95L0.inverse")
    );
    // Different threshold still appends its own suffix.
    assert_eq!(
        inverse_output_path("S.S.last.P98L0.inverse", None, 95.0),
        PathBuf::from("S.S.last.P98L0.inverse.P95L0.inverse")
    );
}

#[test]
fn shared_gene_id_across_query_and_subject_uses_shared_best_score() {
    let dir = tempdir().unwrap();
    // Both genomes contain a gene named "G1"; JCVI uses one shared best_score[g] dict.
    // Hit 1: (Aq_other, G1) score 500 -> raises shared best_score["G1"] to 500.
    // Hit 2: (G1, Bs_other) score 350 -> 350 / max(500, 350) = 0.7 -> NOT > 0.7 -> dropped!
    // Hit 3: (G1, Bs_high)  score 351 -> 351 / max(500, 351) = 0.702 > 0.7 -> kept!
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tAq_other\nChr1\t2000\t3000\tG1\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tG1\nChr1\t2000\t3000\tBs_other\nChr1\t4000\t5000\tBs_high\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast = dir.path().join("A.B.last");
    fs::write(
        &blast,
        concat!(
            "Aq_other\tG1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t500\n",
            "G1\tBs_other\t85.00\t160\t24\t0\t1\t160\t1\t160\t1e-30\t350\n",
            "G1\tBs_high\t85.50\t161\t23\t0\t1\t161\t1\t161\t1e-31\t351\n",
        ),
    )
    .unwrap();

    let cfg = FilterConfig {
        tandem_nmax: 0,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast,
        &qbed,
        &sbed,
        dir.path().join("A.B.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        concat!(
            "Aq_other\tG1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t500\n",
            "G1\tBs_high\t85.50\t161\t23\t0\t1\t161\t1\t161\t1e-31\t351\n",
        )
    );
}

#[test]
fn distinct_raw_isoforms_normalizing_to_same_gene_are_dropped_when_tandem_collapse_enabled() {
    let fx = fixtures_dir().join("edge_cases/boundary_self_prefilter");
    let sbed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    // With tandem_nmax = 10 (default), Sg01.1 vs Sg01.2 normalizes to Sg01 vs Sg01 and is dropped during tandem remapping.
    let cfg = FilterConfig {
        is_self: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("S.S.last"),
        &sbed,
        &sbed,
        dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        concat!(
            "Sg01\tSg03\t97.99\t200\t4\t0\t1\t200\t1\t200\t0.01\t395\n",
            "Sg01\tSg04\t98.00\t200\t4\t0\t1\t200\t1\t200\t0.011\t390\n",
        )
    );
}

#[test]
fn custom_self_remove_threshold_applies_inline_and_names_compat_inverse_file() {
    let fx = fixtures_dir().join("edge_cases/boundary_self_prefilter");
    let sbed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    // With self_remove = 95.0, Sg01 vs Sg03 (97.99, evalue 0.01) is ALSO dropped; Sg01 vs Sg04 (evalue 0.011) survives.
    let cfg = FilterConfig {
        is_self: true,
        self_remove: 95.0,
        tandem_nmax: 0,
        compress: CompressMode::None,
        jcvi_compat: true,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        fx.join("S.S.last"),
        &sbed,
        &sbed,
        dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap();

    let inv = out.inverse_path.expect("expected .P95L0.inverse");
    assert_eq!(inv, dir.path().join("S.S.last.P95L0.inverse"));
    assert_eq!(
        fs::read_to_string(&inv).unwrap(),
        concat!(
            "Sg01.1\tSg01.2\t95.00\t150\t7\t0\t1\t150\t1\t150\t0.5\t300\n",
            "Sg01\tSg04\t98.00\t200\t4\t0\t1\t200\t1\t200\t0.011\t390\n",
        )
    );
    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        concat!(
            "Sg01\tSg04\t98.00\t200\t4\t0\t1\t200\t1\t200\t0.011\t390\n",
            "Sg01\tSg01\t95.00\t150\t7\t0\t1\t150\t1\t150\t0.5\t300\n",
        )
    );
}

#[test]
fn cross_species_identical_raw_id_dropped_before_best_score_regardless_of_tandem_nmax() {
    let dir = tempdir().unwrap();
    // Two distinct genomes happen to share gene ID "G1".
    // A raw identical hit (G1 -> G1, score 1000) must be dropped before normalization/Pass 1
    // best_score calculation, so (G1 -> Bs, score 500) keeps cscore = 500/500 = 1.0 > 0.7
    // and output is identical for tandem_nmax = 0 and tandem_nmax = 10.
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tG1\nChr2\t2000\t3000\tAq2\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tG1\nChr1\t2000\t3000\tBs2\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast = dir.path().join("A.B.last");
    fs::write(
        &blast,
        concat!(
            "G1\tG1\t99.00\t300\t3\t0\t1\t300\t1\t300\t1e-100\t1000\n",
            "G1\tBs2\t90.00\t200\t20\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "Aq2\tBs2\t85.00\t180\t27\t0\t1\t180\t1\t180\t1e-40\t400\n",
        ),
    )
    .unwrap();

    for tandem_nmax in [0, 10] {
        let cfg = FilterConfig {
            is_self: false,
            tandem_nmax,
            compress: CompressMode::None,
            ..FilterConfig::default()
        };
        let out_path = dir.path().join(format!("A.B.t{tandem_nmax}.filtered"));
        let out = filter_blast_file(&blast, &qbed, &sbed, &out_path, &cfg).unwrap();
        assert_eq!(
            fs::read_to_string(&out.filtered_path).unwrap(),
            concat!(
                "G1\tBs2\t90.00\t200\t20\t0\t1\t200\t1\t200\t1e-50\t500\n",
                "Aq2\tBs2\t85.00\t180\t27\t0\t1\t180\t1\t180\t1e-40\t400\n",
            ),
            "unexpected output for tandem_nmax={tandem_nmax}"
        );
    }
}

#[test]
fn filter_blast_file_rejects_overwriting_input_plain_and_zst_without_truncating() {
    let dir = tempdir().unwrap();
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tA1\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tB1\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();

    let raw_payload = "A1\tB1\t95.00\t200\t5\t0\t1\t200\t1\t200\t1e-50\t500\n";

    // 1) Plain input path colliding with plain output path.
    let plain_path = dir.path().join("A.B.last");
    fs::write(&plain_path, raw_payload).unwrap();
    let plain_cfg = FilterConfig {
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let err = filter_blast_file(&plain_path, &qbed, &sbed, &plain_path, &plain_cfg).unwrap_err();
    match err {
        IoError::WriteFile { path, source } => {
            assert_eq!(path, plain_path);
            assert_eq!(source.kind(), ErrorKind::InvalidInput);
        }
        other => panic!("expected WriteFile InvalidInput, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&plain_path).unwrap(), raw_payload);

    // 2) Compressed `.zst` input path colliding with auto-resolved `.zst` output path.
    let zst_path = dir.path().join("A.B.last.zst");
    let mut writer = create_writer(&zst_path, CompressionCodec::Zstd).unwrap();
    writer.write_all(raw_payload.as_bytes()).unwrap();
    writer.finish().unwrap();
    let original_zst_bytes = fs::read(&zst_path).unwrap();

    let zst_cfg = FilterConfig {
        compress: CompressMode::Auto,
        ..FilterConfig::default()
    };
    let err = filter_blast_file(
        &zst_path,
        &qbed,
        &sbed,
        dir.path().join("A.B.last"),
        &zst_cfg,
    )
    .unwrap_err();
    match err {
        IoError::WriteFile { path, source } => {
            assert_eq!(path, zst_path);
            assert_eq!(source.kind(), ErrorKind::InvalidInput);
        }
        other => panic!("expected WriteFile InvalidInput for .zst collision, got {other:?}"),
    }
    assert_eq!(fs::read(&zst_path).unwrap(), original_zst_bytes);
}

#[test]
fn filter_blast_file_rejects_filtered_path_colliding_with_compat_inverse_path() {
    let dir = tempdir().unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tS1\nChr1\t2000\t3000\tS2\n".as_bytes(),
        "S.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast_path = dir.path().join("S.S.last");
    let payload = "S1\tS2\t90.00\t200\t20\t0\t1\t200\t1\t200\t1e-40\t400\n";
    fs::write(&blast_path, payload).unwrap();

    let colliding_out = dir.path().join("S.S.last.P98L0.inverse");
    let cfg = FilterConfig {
        is_self: true,
        jcvi_compat: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };

    let err = filter_blast_file(&blast_path, &sbed, &sbed, &colliding_out, &cfg).unwrap_err();
    match err {
        IoError::WriteFile { path, source } => {
            assert_eq!(path, colliding_out);
            assert_eq!(source.kind(), ErrorKind::InvalidInput);
        }
        other => panic!("expected WriteFile InvalidInput on inverse collision, got {other:?}"),
    }
    assert!(!colliding_out.exists());
    assert_eq!(fs::read_to_string(&blast_path).unwrap(), payload);
}

#[test]
fn filter_blast_file_does_not_create_output_file_on_parse_error() {
    let dir = tempdir().unwrap();
    let qbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tA1\n".as_bytes(),
        "A.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tB1\n".as_bytes(),
        "B.bed",
        BedParseOptions::default(),
    )
    .unwrap();

    let bad_blast = dir.path().join("A.B.last");
    fs::write(
        &bad_blast,
        concat!(
            "A1\tB1\t95.00\t200\t5\t0\t1\t200\t1\t200\t1e-50\t500\n",
            "malformed_row_with_too_few_columns\n",
        ),
    )
    .unwrap();

    for (compress, out_base, expected_out) in [
        (CompressMode::None, "plain.filtered", "plain.filtered"),
        (CompressMode::Auto, "auto.filtered", "auto.filtered.zst"),
    ] {
        let cfg = FilterConfig {
            compress,
            ..FilterConfig::default()
        };
        let err = filter_blast_file(&bad_blast, &qbed, &sbed, dir.path().join(out_base), &cfg)
            .unwrap_err();
        assert!(
            matches!(err, IoError::MalformedBlastTab { line: 2, .. }),
            "expected MalformedBlastTab at line 2, got {err:?}"
        );
        assert!(
            !dir.path().join(expected_out).exists(),
            "failed filter_blast_file must not leave behind {expected_out}"
        );
    }
}

#[test]
fn filter_blast_file_skips_inverse_write_when_input_is_already_inverse_file() {
    let fx = fixtures_dir().join("self_small");
    let sbed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).unwrap();
    let dir = tempdir().unwrap();

    let inv_input = dir.path().join("S.S.last.P98L0.inverse");
    let original_inverse = fs::read_to_string(fx.join("S.S.last.P98L0.inverse")).unwrap();
    fs::write(&inv_input, &original_inverse).unwrap();

    let cfg = FilterConfig {
        is_self: true,
        jcvi_compat: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &inv_input,
        &sbed,
        &sbed,
        dir.path().join("S.S.last.P98L0.inverse.filtered"),
        &cfg,
    )
    .unwrap();

    assert_eq!(out.inverse_path, None);
    assert!(
        !dir.path()
            .join("S.S.last.P98L0.inverse.P98L0.inverse")
            .exists(),
        "must not emit double-suffixed .P98L0.inverse.P98L0.inverse"
    );
    assert_eq!(fs::read_to_string(&inv_input).unwrap(), original_inverse);
    assert_eq!(
        fs::read_to_string(&out.filtered_path).unwrap(),
        fs::read_to_string(fx.join("S.S.last.P98L0.inverse.filtered")).unwrap()
    );
}

fn sorted_dir_entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn self_jcvi_compat_missing_input_does_not_create_or_truncate_inverse_or_leave_temps() {
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tS1\nChr1\t2000\t3000\tS2\n".as_bytes(),
        "S.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let cfg = FilterConfig {
        is_self: true,
        jcvi_compat: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };

    // 1) Missing input with no pre-existing inverse file creates neither inverse nor temp files.
    let fresh_dir = tempdir().unwrap();
    let missing_blast = fresh_dir.path().join("S.S.last");
    let err = filter_blast_file(
        &missing_blast,
        &sbed,
        &sbed,
        fresh_dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap_err();
    assert!(
        matches!(err, IoError::ReadFile { ref path, .. } if path == &missing_blast),
        "expected ReadFile for missing input, got {err:?}"
    );
    assert!(
        !fresh_dir.path().join("S.S.last.P98L0.inverse").exists(),
        "must not create .P98L0.inverse when input is missing"
    );
    assert!(sorted_dir_entries(fresh_dir.path()).is_empty());

    // 2) Missing input with a pre-existing inverse file preserves its contents and leaves no temps.
    let existing_dir = tempdir().unwrap();
    let existing_missing_blast = existing_dir.path().join("S.S.last");
    let preexisting_inv = existing_dir.path().join("S.S.last.P98L0.inverse");
    let sentinel = "S1\tS2\t90.00\t200\t20\t0\t1\t200\t1\t200\t1e-40\t400\n";
    fs::write(&preexisting_inv, sentinel).unwrap();

    let err = filter_blast_file(
        &existing_missing_blast,
        &sbed,
        &sbed,
        existing_dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap_err();
    assert!(
        matches!(err, IoError::ReadFile { ref path, .. } if path == &existing_missing_blast),
        "expected ReadFile for missing input, got {err:?}"
    );
    assert_eq!(fs::read_to_string(&preexisting_inv).unwrap(), sentinel);
    assert_eq!(
        sorted_dir_entries(existing_dir.path()),
        vec!["S.S.last.P98L0.inverse"]
    );
}

#[test]
fn self_jcvi_compat_midfile_parse_error_preserves_inverse_and_cleans_up_temp() {
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tS1\nChr1\t2000\t3000\tS2\n".as_bytes(),
        "S.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let cfg = FilterConfig {
        is_self: true,
        jcvi_compat: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    // Line 1 passes the self pre-filter and writes to the staged inverse temp file;
    // Line 2 fails parsing mid-file.
    let bad_blast_payload = concat!(
        "S1\tS2\t90.00\t200\t20\t0\t1\t200\t1\t200\t1e-40\t400\n",
        "malformed_row_midfile\n",
    );

    // 1) No pre-existing inverse file: no partial .P98L0.inverse, no .filtered, no sibling temp.
    let fresh_dir = tempdir().unwrap();
    let blast_path = fresh_dir.path().join("S.S.last");
    fs::write(&blast_path, bad_blast_payload).unwrap();

    let err = filter_blast_file(
        &blast_path,
        &sbed,
        &sbed,
        fresh_dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap_err();
    assert!(
        matches!(err, IoError::MalformedBlastTab { line: 2, .. }),
        "expected MalformedBlastTab at line 2, got {err:?}"
    );
    assert!(!fresh_dir.path().join("S.S.last.P98L0.inverse").exists());
    assert!(!fresh_dir.path().join("S.S.last.filtered").exists());
    assert_eq!(sorted_dir_entries(fresh_dir.path()), vec!["S.S.last"]);

    // 2) Pre-existing inverse file: original contents stay intact and sibling temp is removed.
    let existing_dir = tempdir().unwrap();
    let blast_path = existing_dir.path().join("S.S.last");
    fs::write(&blast_path, bad_blast_payload).unwrap();
    let preexisting_inv = existing_dir.path().join("S.S.last.P98L0.inverse");
    let sentinel = "S1\tS2\t88.00\t180\t21\t0\t1\t180\t1\t180\t1e-35\t350\n";
    fs::write(&preexisting_inv, sentinel).unwrap();

    let err = filter_blast_file(
        &blast_path,
        &sbed,
        &sbed,
        existing_dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap_err();
    assert!(
        matches!(err, IoError::MalformedBlastTab { line: 2, .. }),
        "expected MalformedBlastTab at line 2, got {err:?}"
    );
    assert_eq!(fs::read_to_string(&preexisting_inv).unwrap(), sentinel);
    assert!(!existing_dir.path().join("S.S.last.filtered").exists());
    assert_eq!(
        sorted_dir_entries(existing_dir.path()),
        vec!["S.S.last", "S.S.last.P98L0.inverse"]
    );
}

#[test]
fn self_jcvi_compat_valid_empty_blast_emits_empty_inverse_and_filtered_with_no_temps() {
    let dir = tempdir().unwrap();
    let sbed = BedIndex::from_reader(
        "Chr1\t0\t1000\tS1\nChr1\t2000\t3000\tS2\n".as_bytes(),
        "S.bed",
        BedParseOptions::default(),
    )
    .unwrap();
    let blast_path = dir.path().join("S.S.last");
    fs::write(&blast_path, "").unwrap();

    let cfg = FilterConfig {
        is_self: true,
        jcvi_compat: true,
        compress: CompressMode::None,
        ..FilterConfig::default()
    };
    let out = filter_blast_file(
        &blast_path,
        &sbed,
        &sbed,
        dir.path().join("S.S.last.filtered"),
        &cfg,
    )
    .unwrap();

    let inv_path = out
        .inverse_path
        .expect("valid empty self input under --jcvi-compat must emit .P98L0.inverse");
    assert_eq!(inv_path, dir.path().join("S.S.last.P98L0.inverse"));
    assert_eq!(fs::read_to_string(&inv_path).unwrap(), "");
    assert_eq!(fs::read_to_string(&out.filtered_path).unwrap(), "");
    assert_eq!(out.stats.raw_hits, 0);
    assert_eq!(out.stats.filtered_hits, 0);
    assert_eq!(
        sorted_dir_entries(dir.path()),
        vec!["S.S.last", "S.S.last.P98L0.inverse", "S.S.last.filtered"]
    );
}
