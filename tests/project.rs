mod common;

use std::fs;
use std::io::Cursor;

use common::{
    bed_from_lines, blast_reader, copy_fixture_files, fixture_dir, read_decoded, synten_cmd,
};
use synten::io::{Anchor, AnchorScore, BedIndex, BedParseOptions, SyntenyBlock, read_anchors};
use synten::project::{
    CscoreConfig, DEFAULT_ITER, DEFAULT_NM, DEFAULT_RBH_CUTOFF, McscanConfig, ProjectError,
    cscore_file, extract_cscore_replay, make_ortholog, make_ortholog_streams, project_tracks,
    write_blocks, write_cscore,
};

fn make_block(pairs: &[(&str, &str, i64, bool)]) -> SyntenyBlock {
    SyntenyBlock {
        anchors: pairs
            .iter()
            .map(|&(q, s, score, lifted)| Anchor {
                query: q.to_string(),
                subject: s.to_string(),
                score: if lifted {
                    AnchorScore::lifted(score)
                } else {
                    AnchorScore::scanned(score)
                },
            })
            .collect(),
    }
}

fn render_blocks(bed: &BedIndex, tracks: &[Vec<Option<String>>]) -> String {
    let mut buf = Vec::new();
    write_blocks(&mut buf, bed, tracks).expect("write blocks");
    String::from_utf8(buf).expect("valid utf-8")
}

#[test]
fn mcscan_cross_small_matches_golden_bidirectional_blocks() {
    let dir = fixture_dir("cross_small");
    let abed = BedIndex::from_path(dir.join("A.bed"), BedParseOptions::default()).unwrap();
    let bbed = BedIndex::from_path(dir.join("B.bed"), BedParseOptions::default()).unwrap();
    let blocks = read_anchors(dir.join("A.B.1x1.lifted.anchors")).unwrap();

    let cfg = McscanConfig {
        iter: 1,
        nm: DEFAULT_NM,
    };

    let res_ab = project_tracks(&abed, &blocks, &cfg).unwrap();
    assert_eq!(res_ab.tracks.len(), 1);
    assert_eq!(
        render_blocks(&abed, &res_ab.tracks),
        read_decoded(&dir.join("A.B.1x1.blocks"))
    );

    let res_ba = project_tracks(&bbed, &blocks, &cfg).unwrap();
    assert_eq!(res_ba.tracks.len(), 1);
    assert_eq!(
        render_blocks(&bbed, &res_ba.tracks),
        read_decoded(&dir.join("B.A.1x1.blocks"))
    );
}

#[test]
fn mcscan_strict_non_overlap_separates_touching_endpoints_across_tracks() {
    // 6 genes on Chr1: ranks 0..=5.
    // Block 0 covers ranks [0, 2] (weight 3), Block 1 covers ranks [2, 5] (weight 4).
    // Span < 2*Nm (no clipping). Endpoints touch at rank 2 (end_A == start_B == 2).
    // Strict `end_A < start_B` forbids both in Track 1 -> Track 1 picks Block 1 (weight 4),
    // Track 2 picks Block 0 (weight 3).
    let bed = bed_from_lines(&[
        "Chr1\t0\t100\tG0",
        "Chr1\t100\t200\tG1",
        "Chr1\t200\t300\tG2",
        "Chr1\t300\t400\tG3",
        "Chr1\t400\t500\tG4",
        "Chr1\t500\t600\tG5",
    ]);
    let blocks = vec![
        make_block(&[
            ("G0", "X0", 100, false),
            ("G1", "X1", 100, false),
            ("G2", "X2", 100, false),
        ]),
        make_block(&[
            ("G2", "Y2", 100, false),
            ("G3", "Y3", 100, false),
            ("G4", "Y4", 100, false),
            ("G5", "Y5", 100, false),
        ]),
    ];

    let cfg = McscanConfig {
        iter: DEFAULT_ITER,
        nm: DEFAULT_NM,
    };
    let res = project_tracks(&bed, &blocks, &cfg).unwrap();
    assert_eq!(res.tracks.len(), 2);
    assert_eq!(
        render_blocks(&bed, &res.tracks),
        "G0\t.\tX0\nG1\t.\tX1\nG2\tY2\tX2\nG3\tY3\t.\nG4\tY4\t.\nG5\tY5\t.\n"
    );

    // Now move Block 1 to start at rank 3 (strictly greater than end_A = 2): both fit in Track 1!
    let disjoint_blocks = vec![
        make_block(&[
            ("G0", "X0", 100, false),
            ("G1", "X1", 100, false),
            ("G2", "X2", 100, false),
        ]),
        make_block(&[
            ("G3", "Y3", 100, false),
            ("G4", "Y4", 100, false),
            ("G5", "Y5", 100, false),
        ]),
    ];
    let res_disjoint = project_tracks(&bed, &disjoint_blocks, &cfg).unwrap();
    assert_eq!(res_disjoint.tracks.len(), 1);
    assert_eq!(
        render_blocks(&bed, &res_disjoint.tracks),
        "G0\tX0\nG1\tX1\nG2\tX2\nG3\tY3\nG4\tY4\nG5\tY5\n"
    );
}

#[test]
fn mcscan_tip_clipping_boundary_2x_nm() {
    // Construct 40 genes on Chr1 (ranks 0..=39) with Nm = 10 (2 * Nm = 20, clip/2 = 5).
    // Case A (span == 20 >= 2*Nm): Block 0 spans [0, 20] -> clipped to [5, 15].
    //   Block 1 spans [16, 36] -> clipped to [21, 31].
    //   Clipped intervals [5, 15] and [21, 31] satisfy 15 < 21 -> BOTH fit in 1 track!
    // Case B (span == 19 < 2*Nm): Block 0 spans [0, 19] (unclipped [0, 19]).
    //   Block 1 spans [16, 35] (span 19 < 20, unclipped [16, 35]).
    //   Unclipped intervals [0, 19] and [16, 35] overlap -> separated into 2 tracks!
    let lines: Vec<String> = (0..40)
        .map(|i| format!("Chr1\t{}\t{}\tG{i:02}", i * 100, (i + 1) * 100))
        .collect();
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let bed = bed_from_lines(&line_refs);

    let clipped_blocks = vec![
        make_block(&[("G00", "A0", 500, false), ("G20", "A20", 500, false)]),
        make_block(&[("G16", "B16", 500, false), ("G36", "B36", 500, false)]),
    ];
    let cfg = McscanConfig { iter: 10, nm: 10 };
    let res_clipped = project_tracks(&bed, &clipped_blocks, &cfg).unwrap();
    assert_eq!(
        res_clipped.tracks.len(),
        1,
        "span == 2*Nm must clip by Nm/2 from each end and allow single-track chaining"
    );
    assert_eq!(res_clipped.tracks[0][0].as_deref(), Some("A0"));
    assert_eq!(res_clipped.tracks[0][20].as_deref(), Some("A20"));
    assert_eq!(res_clipped.tracks[0][16].as_deref(), Some("B16"));
    assert_eq!(res_clipped.tracks[0][36].as_deref(), Some("B36"));

    let unclipped_blocks = vec![
        make_block(&[("G00", "A0", 500, false), ("G19", "A19", 500, false)]),
        make_block(&[("G16", "B16", 500, false), ("G35", "B35", 500, false)]),
    ];
    let res_unclipped = project_tracks(&bed, &unclipped_blocks, &cfg).unwrap();
    assert_eq!(
        res_unclipped.tracks.len(),
        2,
        "span == 2*Nm - 1 must NOT clip, keeping overlapping blocks in separate tracks"
    );
}

#[test]
fn mcscan_multi_track_iter_limit_and_exact_dp_weight() {
    // 3 overlapping blocks on [0, 5]:
    //   Block 0: [0, 2] weight 2
    //   Block 1: [3, 5] weight 2
    //   Block 2: [0, 5] weight 3
    // Optimal Track 1 chains Block 0 + Block 1 (total weight 4 > 3), NOT greedy Block 2 (weight 3)!
    // Track 2 takes Block 2 (weight 3).
    // With iter = 1, only Track 1 is emitted.
    let bed = bed_from_lines(&[
        "Chr1\t0\t100\tG0",
        "Chr1\t100\t200\tG1",
        "Chr1\t200\t300\tG2",
        "Chr1\t300\t400\tG3",
        "Chr1\t400\t500\tG4",
        "Chr1\t500\t600\tG5",
    ]);
    let blocks = vec![
        make_block(&[("G0", "A0", 100, false), ("G2", "A2", 100, false)]),
        make_block(&[("G3", "B3", 100, false), ("G5", "B5", 100, false)]),
        make_block(&[
            ("G0", "C0", 100, false),
            ("G2", "C2", 100, false),
            ("G5", "C5", 100, false),
        ]),
    ];

    let res_all = project_tracks(&bed, &blocks, &McscanConfig { iter: 10, nm: 10 }).unwrap();
    assert_eq!(res_all.tracks.len(), 2);
    assert_eq!(
        render_blocks(&bed, &res_all.tracks),
        "G0\tA0\tC0\nG1\t.\t.\nG2\tA2\tC2\nG3\tB3\t.\nG4\t.\t.\nG5\tB5\tC5\n"
    );

    let res_one = project_tracks(&bed, &blocks, &McscanConfig { iter: 1, nm: 10 }).unwrap();
    assert_eq!(res_one.tracks.len(), 1);
    assert_eq!(
        render_blocks(&bed, &res_one.tracks),
        "G0\tA0\nG1\t.\nG2\tA2\nG3\tB3\nG4\t.\nG5\tB5\n"
    );

    let err = project_tracks(&bed, &blocks, &McscanConfig { iter: 0, nm: 10 }).unwrap_err();
    assert!(matches!(err, ProjectError::InvalidIter(0)));
}

#[test]
fn mcscan_self_block_mirroring_and_single_use_across_tracks() {
    // Self comparison: S.bed has Chr1 (S0..S2) and Chr2 (S3..S5).
    // One self-block pairs (S0,S3), (S1,S4), (S2,S5).
    // Because both sides are in S.bed, mcscan mirrors the block into [0,2] (S0..S2 -> S3..S5)
    // AND [3,5] (S3..S5 -> S0..S2) sharing block_id 0.
    // Since [0,2] and [3,5] do not overlap, both appear in Track 1, and block_id 0 is removed
    // so Track 2 is not created.
    let bed = bed_from_lines(&[
        "Chr1\t0\t100\tS0",
        "Chr1\t100\t200\tS1",
        "Chr1\t200\t300\tS2",
        "Chr2\t0\t100\tS3",
        "Chr2\t100\t200\tS4",
        "Chr2\t200\t300\tS5",
    ]);
    let blocks = vec![make_block(&[
        ("S0", "S3", 500, false),
        ("S1", "S4", 510, false),
        ("S2", "S5", 520, false),
    ])];

    let res = project_tracks(&bed, &blocks, &McscanConfig::default()).unwrap();
    assert_eq!(res.tracks.len(), 1);
    assert_eq!(
        render_blocks(&bed, &res.tracks),
        "S0\tS3\nS1\tS4\nS2\tS5\nS3\tS0\nS4\tS1\nS5\tS2\n"
    );

    // Overlapping self-block mirror: (S0,S2), (S2,S4) -> forward [0,2] and mirror [2,4] touch at 2!
    // Strict non-overlap picks one direction in Track 1; removing by candidate index (not shared
    // block_id) retains the unplaced half for Track 2 when --iter > 1 (or 1 track when --iter = 1).
    let overlapping_self = vec![make_block(&[
        ("S0", "S2", 500, false),
        ("S2", "S4", 510, false),
    ])];
    let res_ov = project_tracks(&bed, &overlapping_self, &McscanConfig::default()).unwrap();
    assert_eq!(res_ov.tracks.len(), 2);
    let res_ov_iter1 = project_tracks(
        &bed,
        &overlapping_self,
        &McscanConfig {
            iter: 1,
            nm: DEFAULT_NM,
        },
    )
    .unwrap();
    assert_eq!(res_ov_iter1.tracks.len(), 1);

    // Unused Cursor import check suppressed cleanly if not needed yet:
    let _ = Cursor::new(Vec::<u8>::new());
}

#[test]
fn mcscan_wgd_self_block_retains_unplaced_forward_half_for_track_two() {
    // Exact WGD self-comparison scenario:
    // - Chr1[0..15] (15 genes), Chr2[0..10] (10 genes), Chr3[0..15] (15 genes)
    // - Block 0: Chr1[0..10] <-> Chr2[0..10] (weight 10)
    // - Block 1: Chr1[0..15] <-> Chr3[0..15] (weight 15)
    // Track 1: On Chr1, Block 1 forward (weight 15) beats Block 0 forward (weight 10).
    //          On Chr2, Block 0 mirror (Chr2 -> Chr1, weight 10) wins.
    //          On Chr3, Block 1 mirror (Chr3 -> Chr1, weight 15) wins.
    // Track 2: Block 0's unplaced forward half (Chr1[0..10] -> Chr2[0..10]) MUST remain available!
    let mut lines = Vec::new();
    for i in 0..15u32 {
        lines.push(format!("Chr1\t{}\t{}\tC1_{i:02}", i * 100, (i + 1) * 100));
    }
    for i in 0..10u32 {
        lines.push(format!("Chr2\t{}\t{}\tC2_{i:02}", i * 100, (i + 1) * 100));
    }
    for i in 0..15u32 {
        lines.push(format!("Chr3\t{}\t{}\tC3_{i:02}", i * 100, (i + 1) * 100));
    }
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let bed = bed_from_lines(&line_refs);

    let block0_pairs: Vec<(String, String)> = (0..10)
        .map(|i| (format!("C1_{i:02}"), format!("C2_{i:02}")))
        .collect();
    let block1_pairs: Vec<(String, String)> = (0..15)
        .map(|i| (format!("C1_{i:02}"), format!("C3_{i:02}")))
        .collect();
    let block0 = SyntenyBlock::new(
        block0_pairs
            .iter()
            .map(|(q, s)| Anchor {
                query: q.clone(),
                subject: s.clone(),
                score: AnchorScore::scanned(500),
            })
            .collect(),
    );
    let block1 = SyntenyBlock::new(
        block1_pairs
            .iter()
            .map(|(q, s)| Anchor {
                query: q.clone(),
                subject: s.clone(),
                score: AnchorScore::scanned(500),
            })
            .collect(),
    );

    let res = project_tracks(
        &bed,
        &[block0, block1],
        &McscanConfig {
            iter: 10,
            nm: DEFAULT_NM,
        },
    )
    .unwrap();
    assert_eq!(res.tracks.len(), 2, "expected Track 1 and Track 2");

    // Track 1: Chr1 -> Chr3, Chr2 -> Chr1, Chr3 -> Chr1.
    for i in 0..15 {
        let r1 = bed.rank_of(&format!("C1_{i:02}")).unwrap().as_usize();
        assert_eq!(
            res.tracks[0][r1].as_deref(),
            Some(format!("C3_{i:02}").as_str())
        );
        let r3 = bed.rank_of(&format!("C3_{i:02}")).unwrap().as_usize();
        assert_eq!(
            res.tracks[0][r3].as_deref(),
            Some(format!("C1_{i:02}").as_str())
        );
    }
    for i in 0..10 {
        let r2 = bed.rank_of(&format!("C2_{i:02}")).unwrap().as_usize();
        assert_eq!(
            res.tracks[0][r2].as_deref(),
            Some(format!("C1_{i:02}").as_str())
        );
    }

    // Track 2: Chr1[0..10] -> Chr2[0..10] retained (not dropped when its Chr2 mirror won Track 1).
    for i in 0..10 {
        let r1 = bed.rank_of(&format!("C1_{i:02}")).unwrap().as_usize();
        assert_eq!(
            res.tracks[1][r1].as_deref(),
            Some(format!("C2_{i:02}").as_str())
        );
    }
    for i in 10..15 {
        let r1 = bed.rank_of(&format!("C1_{i:02}")).unwrap().as_usize();
        assert_eq!(res.tracks[1][r1], None);
    }
}

#[test]
fn cscore_cross_small_matches_golden_rbh_across_plain_zst_gz() {
    let dir = fixture_dir("cross_small");
    let expected = read_decoded(&dir.join("A.B.rbh"));
    let tmp = tempfile::tempdir().unwrap();

    for input_name in ["A.B.last", "A.B.last.zst", "A.B.last.gz"] {
        let out_path = tmp.path().join(format!("{input_name}.rbh"));
        let res = cscore_file(&dir.join(input_name), &out_path, &CscoreConfig::default()).unwrap();
        assert_eq!(res.pairs.len(), 21);
        assert_eq!(
            read_decoded(&out_path),
            expected,
            "mismatch for {input_name}"
        );
    }
}

#[test]
fn cscore_strict_cutoff_no_strip_names_self_skip_and_repeated_hsps() {
    let rows = vec![
        ("G1.1|tag", "H1.1|tag", 500.0),
        ("G1.1|tag", "H1.1|tag", 300.0), // repeated weaker HSP for same pair
        ("G2", "H2", 500.0),
        ("G2", "H3", 400.0), // cscore = 400 / 500 = 0.80
        ("G4", "G4", 999.0), // self-hit skipped
    ];

    // Strict cutoff == 0.80 drops (G2, H3) where cscore == 0.80 exactly; 0.799 keeps it.
    let res_strict = extract_cscore_replay(
        || Ok(blast_reader(&rows)),
        &CscoreConfig {
            cutoff: 0.8,
            no_strip_names: false,
            ..CscoreConfig::default()
        },
    )
    .unwrap();
    let mut buf = Vec::new();
    write_cscore(&mut buf, &res_strict.pairs).unwrap();
    assert_eq!(
        String::from_utf8(buf).unwrap(),
        "G1\tH1\t1.00\nG2\tH2\t1.00\n"
    );

    let res_below = extract_cscore_replay(
        || Ok(blast_reader(&rows)),
        &CscoreConfig {
            cutoff: 0.799,
            no_strip_names: true,
            ..CscoreConfig::default()
        },
    )
    .unwrap();
    let mut buf2 = Vec::new();
    write_cscore(&mut buf2, &res_below.pairs).unwrap();
    assert_eq!(
        String::from_utf8(buf2).unwrap(),
        "G1.1|tag\tH1.1|tag\t1.00\nG2\tH2\t1.00\nG2\tH3\t0.80\n"
    );

    assert!((DEFAULT_RBH_CUTOFF - 0.9999).abs() < 1e-12);
    for bad in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
        let err = extract_cscore_replay(
            || Ok(blast_reader(&rows)),
            &CscoreConfig {
                cutoff: bad,
                no_strip_names: false,
                ..CscoreConfig::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, ProjectError::InvalidCutoff(_)));
    }
}

#[test]
fn make_ortholog_cross_small_matches_golden_bidirectional_orthologs() {
    let dir = fixture_dir("cross_small");
    let tmp = tempfile::tempdir().unwrap();

    let ab_out = tmp.path().join("A.B.ortholog");
    let ab_stats =
        make_ortholog(&dir.join("A.B.1x1.blocks"), &dir.join("A.B.rbh"), &ab_out).unwrap();
    assert_eq!(
        read_decoded(&ab_out),
        read_decoded(&dir.join("A.B.ortholog"))
    );
    assert_eq!(ab_stats.recruited_rows, 1);

    let ba_out = tmp.path().join("B.A.ortholog");
    let ba_stats =
        make_ortholog(&dir.join("B.A.1x1.blocks"), &dir.join("A.B.rbh"), &ba_out).unwrap();
    assert_eq!(
        read_decoded(&ba_out),
        read_decoded(&dir.join("B.A.ortholog"))
    );
    assert_eq!(ba_stats.recruited_rows, 3);
}

#[test]
fn make_ortholog_recruits_only_gap_slots_and_handles_zero_track_blocks() {
    let blocks = "A1\tB_syn\nA2\t.\nA3\t.\n";
    let rbh = "A1\tB_rbh\t1.00\nA2\tB2\t1.00\n";
    let mut out = Vec::new();
    let stats = make_ortholog_streams(
        Cursor::new(blocks.as_bytes()),
        Cursor::new(rbh.as_bytes()),
        &mut out,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "A1\tB_syn\nA2\tB2'\nA3\t.\n"
    );
    assert_eq!(stats.total_rows, 3);
    assert_eq!(stats.syntenic_rows, 1);
    assert_eq!(stats.recruited_rows, 1);
    assert_eq!(stats.gap_rows, 1);

    // Zero-track `.blocks` (1-column gene list) still recruits RBH slots cleanly.
    let one_col = "B2\nB9\n";
    let mut out_zero = Vec::new();
    let stats_zero = make_ortholog_streams(
        Cursor::new(one_col.as_bytes()),
        Cursor::new(rbh.as_bytes()),
        &mut out_zero,
    )
    .unwrap();
    assert_eq!(String::from_utf8(out_zero).unwrap(), "B2\tA2'\nB9\t.\n");
    assert_eq!(stats_zero.recruited_rows, 1);
    assert_eq!(stats_zero.gap_rows, 1);
}

#[test]
fn cli_mcscan_nested_and_flat_aliases_match_golden_and_validate_iter() {
    let tmp = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.1x1.lifted.anchors"],
        tmp.path(),
    );
    let golden_dir = fixture_dir("cross_small");

    // Nested `synteny mcscan` with explicit `-o`.
    let out1 = synten_cmd(tmp.path())
        .args([
            "synteny",
            "mcscan",
            "A.bed",
            "A.B.1x1.lifted.anchors",
            "--iter",
            "1",
            "-o",
            "A.B.1x1.blocks",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "synteny mcscan failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(
        read_decoded(&tmp.path().join("A.B.1x1.blocks")),
        read_decoded(&golden_dir.join("A.B.1x1.blocks"))
    );

    // Flat alias `mcscan` using default `<anchors_prefix>.blocks` path.
    let out2 = synten_cmd(tmp.path())
        .args(["mcscan", "B.bed", "A.B.1x1.lifted.anchors", "--iter=1"])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "flat mcscan failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert_eq!(
        read_decoded(&tmp.path().join("A.B.1x1.lifted.blocks")),
        read_decoded(&golden_dir.join("B.A.1x1.blocks"))
    );

    // `--iter 0` must exit with code 2 (usage error).
    let bad = synten_cmd(tmp.path())
        .args(["mcscan", "A.bed", "A.B.1x1.lifted.anchors", "--iter", "0"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn cli_cscore_matches_golden_and_validates_cutoff() {
    let tmp = tempfile::tempdir().unwrap();
    copy_fixture_files("cross_small", &["A.B.last", "A.B.last.zst"], tmp.path());
    let golden_rbh = read_decoded(&fixture_dir("cross_small").join("A.B.rbh"));

    let out1 = synten_cmd(tmp.path())
        .args(["cscore", "A.B.last", "-o", "A.B.rbh"])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "cscore failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(read_decoded(&tmp.path().join("A.B.rbh")), golden_rbh);

    // Default output path from `.last.zst` -> `A.B.last.cscore`.
    let out2 = synten_cmd(tmp.path())
        .args(["cscore", "A.B.last.zst"])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "cscore zst failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert_eq!(
        read_decoded(&tmp.path().join("A.B.last.cscore")),
        golden_rbh
    );

    // Invalid cutoff exits 2.
    let bad = synten_cmd(tmp.path())
        .args(["cscore", "A.B.last", "--cutoff", "1.5"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn cli_ortholog_full_cross_small_canonical_and_jcvi_compat_match_all_goldens() {
    let golden_dir = fixture_dir("cross_small");
    let small_outputs = [
        "A.B.anchors",
        "A.B.1x1",
        "A.B.1x1.anchors",
        "A.B.1x1.lifted.anchors",
        "A.B.1x1.blocks",
        "B.A.1x1.blocks",
        "A.B.rbh",
        "A.B.ortholog",
        "B.A.ortholog",
    ];

    // 1. Canonical mode via nested `catalog ortholog --full` + `--out-dir`.
    let canon_dir = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        canon_dir.path(),
    );
    let out_sub = canon_dir.path().join("results");

    let out_canon = synten_cmd(canon_dir.path())
        .args([
            "catalog",
            "ortholog",
            "A",
            "B",
            "--full",
            "--out-dir",
            out_sub.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out_canon.status.success(),
        "canonical ortholog --full failed: {}",
        String::from_utf8_lossy(&out_canon.stderr)
    );
    assert!(out_sub.join("A.B.last.filtered.zst").exists());
    assert_eq!(
        read_decoded(&out_sub.join("A.B.last.filtered.zst")),
        read_decoded(&golden_dir.join("A.B.last.filtered"))
    );
    for file in small_outputs {
        assert_eq!(
            read_decoded(&out_sub.join(file)),
            read_decoded(&golden_dir.join(file)),
            "canonical mismatch for {file}"
        );
    }

    // 2. `--jcvi-compat` mode via flat `ortholog --full`.
    let compat_dir = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        compat_dir.path(),
    );

    let out_compat = synten_cmd(compat_dir.path())
        .args(["ortholog", "A", "B", "--full", "--jcvi-compat"])
        .output()
        .unwrap();
    assert!(
        out_compat.status.success(),
        "jcvi-compat ortholog --full failed: {}",
        String::from_utf8_lossy(&out_compat.stderr)
    );
    assert!(compat_dir.path().join("A.B.last.filtered").exists());
    assert_eq!(
        read_decoded(&compat_dir.path().join("A.B.last.filtered")),
        read_decoded(&golden_dir.join("A.B.last.filtered"))
    );
    for file in small_outputs {
        assert_eq!(
            read_decoded(&compat_dir.path().join(file)),
            read_decoded(&golden_dir.join(file)),
            "jcvi-compat mismatch for {file}"
        );
    }
}

#[test]
fn cli_ortholog_full_flag_forwarding_canonical_vs_jcvi_compat() {
    let golden_dir = fixture_dir("cross_small");

    // (a) `-n 6`: canonical honors `-n 6` (only 8-anchor Chr1 block survives, 1 block total);
    // `--jcvi-compat` ignores `-n 6` and hardcodes `4` (all 3 1x1 blocks survive).
    let n_canon = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        n_canon.path(),
    );
    let st = synten_cmd(n_canon.path())
        .args(["ortholog", "A", "B", "--full", "-n", "6"])
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );
    let canon_blocks = read_anchors(n_canon.path().join("A.B.1x1.anchors")).unwrap();
    assert_eq!(
        canon_blocks.len(),
        1,
        "canonical --full must honor -n 6 and drop 5-anchor blocks"
    );

    let n_compat = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        n_compat.path(),
    );
    let st2 = synten_cmd(n_compat.path())
        .args(["ortholog", "A", "B", "--full", "-n", "6", "--jcvi-compat"])
        .output()
        .unwrap();
    assert!(
        st2.status.success(),
        "{}",
        String::from_utf8_lossy(&st2.stderr)
    );
    let compat_blocks = read_anchors(n_compat.path().join("A.B.1x1.anchors")).unwrap();
    assert_eq!(
        compat_blocks.len(),
        3,
        "--jcvi-compat --full must hardcode n=4 and retain all 3 1x1 blocks"
    );

    // (b) `--liftover_dist 1`: strict `0 < d_L1 < 1` rescues 0 hits in canonical mode;
    // `--jcvi-compat` ignores `--liftover_dist 1` and uses `--dist` (20), rescuing all lifted hits.
    let d_canon = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        d_canon.path(),
    );
    let st3 = synten_cmd(d_canon.path())
        .args(["ortholog", "A", "B", "--full", "--liftover_dist", "1"])
        .output()
        .unwrap();
    assert!(
        st3.status.success(),
        "{}",
        String::from_utf8_lossy(&st3.stderr)
    );
    let canon_lifted = read_decoded(&d_canon.path().join("A.B.1x1.lifted.anchors"));
    assert!(
        !canon_lifted.contains('L'),
        "canonical --full --liftover_dist 1 must rescue zero hits, got:\n{canon_lifted}"
    );

    let d_compat = tempfile::tempdir().unwrap();
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last"],
        d_compat.path(),
    );
    let st4 = synten_cmd(d_compat.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--full",
            "--liftover_dist",
            "1",
            "--jcvi-compat",
        ])
        .output()
        .unwrap();
    assert!(
        st4.status.success(),
        "{}",
        String::from_utf8_lossy(&st4.stderr)
    );
    assert_eq!(
        read_decoded(&d_compat.path().join("A.B.1x1.lifted.anchors")),
        read_decoded(&golden_dir.join("A.B.1x1.lifted.anchors")),
        "--jcvi-compat --full must ignore --liftover_dist and use dist=20"
    );

    // (c) `--no_strip_names` forwarding to `cscore` in `--full`:
    // BED genes have `.1` suffixes. Canonical forwards `--no_strip_names` to `cscore` -> recruits `A9.1\tB9.1'`.
    // `--jcvi-compat` drops `--no_strip_names` in `cscore` -> strips to `A9\tB9`, failing recruitment (`A9.1\t.`).
    let build_strip_fixture = |dir: &std::path::Path| {
        fs::write(
            dir.join("A.bed"),
            concat!(
                "Chr1\t0\t100\tA1.1\n",
                "Chr1\t100\t200\tA2.1\n",
                "Chr1\t200\t300\tA3.1\n",
                "Chr1\t300\t400\tA4.1\n",
                "Chr2\t0\t100\tA9.1\n",
            ),
        )
        .unwrap();
        fs::write(
            dir.join("B.bed"),
            concat!(
                "Chr1\t0\t100\tB1.1\n",
                "Chr1\t100\t200\tB2.1\n",
                "Chr1\t200\t300\tB3.1\n",
                "Chr1\t300\t400\tB4.1\n",
                "Chr2\t0\t100\tB9.1\n",
            ),
        )
        .unwrap();
        fs::write(
            dir.join("A.B.last"),
            concat!(
                "A1.1\tB1.1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t500\n",
                "A2.1\tB2.1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t510\n",
                "A3.1\tB3.1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t520\n",
                "A4.1\tB4.1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-60\t530\n",
                "A9.1\tB9.1\t97.00\t220\t5\t0\t1\t220\t1\t220\t1e-70\t600\n",
            ),
        )
        .unwrap();
    };

    let s_canon = tempfile::tempdir().unwrap();
    build_strip_fixture(s_canon.path());
    let st5 = synten_cmd(s_canon.path())
        .args(["ortholog", "A", "B", "--full", "--no_strip_names"])
        .output()
        .unwrap();
    assert!(
        st5.status.success(),
        "{}",
        String::from_utf8_lossy(&st5.stderr)
    );
    let rbh_canon = read_decoded(&s_canon.path().join("A.B.rbh"));
    assert!(rbh_canon.contains("A9.1\tB9.1\t1.00"));
    let ortho_canon = read_decoded(&s_canon.path().join("A.B.ortholog"));
    assert!(
        ortho_canon.contains("A9.1\tB9.1'\n"),
        "canonical --full --no_strip_names must recruit A9.1 -> B9.1', got:\n{ortho_canon}"
    );

    let s_compat = tempfile::tempdir().unwrap();
    build_strip_fixture(s_compat.path());
    let st6 = synten_cmd(s_compat.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--full",
            "--no_strip_names",
            "--jcvi-compat",
        ])
        .output()
        .unwrap();
    assert!(
        st6.status.success(),
        "{}",
        String::from_utf8_lossy(&st6.stderr)
    );
    let rbh_compat = read_decoded(&s_compat.path().join("A.B.rbh"));
    assert!(rbh_compat.contains("A9\tB9\t1.00"));
    let ortho_compat = read_decoded(&s_compat.path().join("A.B.ortholog"));
    assert!(
        ortho_compat.contains("A9.1\t.\n"),
        "--jcvi-compat --full must drop --no_strip_names in cscore, got:\n{ortho_compat}"
    );
}

#[cfg(unix)]
#[test]
fn cli_ortholog_full_works_with_live_last_when_saved_last_absent() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let golden_dir = fixture_dir("cross_small");
    copy_fixture_files("cross_small", &["A.bed", "B.bed"], tmp.path());
    fs::write(tmp.path().join("A.pep"), ">A1g01\nMKT\n").unwrap();
    fs::write(tmp.path().join("B.pep"), ">B1g01\nMKT\n").unwrap();

    let mock_bin = tmp.path().join("mock-last");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&mock_bin).unwrap();

    let lastdb = mock_bin.join("lastdb");
    fs::write(
        &lastdb,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"lastdb 1655\"; exit 0; fi\nif [ \"$1\" = \"-p\" ]; then prefix=\"$2\"; else prefix=\"$1\"; fi\necho \"version=1655\" > \"${prefix}.prj\"\n",
    )
    .unwrap();
    fs::set_permissions(&lastdb, fs::Permissions::from_mode(0o755)).unwrap();

    let last_fixture_path = golden_dir.join("A.B.last");
    let lastal = mock_bin.join("lastal");
    fs::write(
        &lastal,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"lastal 1655\"; exit 0; fi\nwhile IFS= read -r line; do printf '%s\\n' \"$line\"; done < \"{}\"\n",
            last_fixture_path.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&lastal, fs::Permissions::from_mode(0o755)).unwrap();

    let out = synten_cmd(tmp.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--full",
            "--dbtype",
            "prot",
            "--cpus",
            "1",
            "--last-dir",
            mock_bin.to_str().unwrap(),
            "--cache-dir",
            cache_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "live LAST ortholog --full failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(tmp.path().join("A.B.last.zst").exists());
    assert_eq!(
        read_decoded(&tmp.path().join("A.B.ortholog")),
        read_decoded(&golden_dir.join("A.B.ortholog"))
    );
    assert_eq!(
        read_decoded(&tmp.path().join("B.A.ortholog")),
        read_decoded(&golden_dir.join("B.A.ortholog"))
    );
}

#[test]
fn mcscan_get_best_pair_prefers_highest_score_ignoring_lifted_suffix_and_first_on_tie() {
    let bed = bed_from_lines(&[
        "Chr1\t0\t100\tG0",
        "Chr1\t100\t200\tG1",
        "Chr1\t200\t300\tG2",
    ]);
    let blocks = vec![make_block(&[
        ("G0", "X_low", 400, false),
        ("G0", "X_high_lifted", 450, true), // higher score despite L suffix wins
        ("G1", "Y_first", 500, false),
        ("G1", "Y_tie_second", 500, false), // exact tie keeps first
    ])];

    let res = project_tracks(&bed, &blocks, &McscanConfig::default()).unwrap();
    assert_eq!(res.tracks.len(), 1);
    assert_eq!(
        render_blocks(&bed, &res.tracks),
        "G0\tX_high_lifted\nG1\tY_first\nG2\t.\n"
    );

    // Empty blocks list produces 0 tracks and 1-column gene output.
    let empty_res = project_tracks(&bed, &[], &McscanConfig::default()).unwrap();
    assert_eq!(empty_res.tracks.len(), 0);
    assert_eq!(render_blocks(&bed, &empty_res.tracks), "G0\nG1\nG2\n");
}

#[test]
fn cli_ortholog_full_self_comparison_completes_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    copy_fixture_files("self_small", &["S.bed", "S.S.last"], tmp.path());

    let out = synten_cmd(tmp.path())
        .args(["ortholog", "S", "S", "--full"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "self ortholog --full failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(tmp.path().join("S.S.1x1").exists());
    assert!(tmp.path().join("S.S.1x1.anchors").exists());
    assert!(tmp.path().join("S.S.1x1.lifted.anchors").exists());
    assert!(tmp.path().join("S.S.1x1.blocks").exists());
    assert!(tmp.path().join("S.S.rbh").exists());
    assert!(tmp.path().join("S.S.ortholog").exists());
}

#[test]
fn make_ortholog_guards_collisions_attributes_read_errors_and_stages_atomically() {
    use synten::io::IoError;

    let tmp = tempfile::tempdir().unwrap();
    let blocks = tmp.path().join("A.B.blocks");
    let rbh = tmp.path().join("A.B.rbh");
    fs::write(&blocks, "A1\t.\nA2\tB2\n").unwrap();
    fs::write(&rbh, "A1\tB1\t1.00\n").unwrap();

    // 1) Output colliding with blocks_path or rbh_path is rejected without modifying inputs.
    for colliding in [&blocks, &rbh] {
        let err = make_ortholog(&blocks, &rbh, colliding).expect_err("collision must fail");
        match err {
            ProjectError::Io(IoError::WriteFile { path, source }) => {
                assert_eq!(path, *colliding);
                assert_eq!(source.kind(), std::io::ErrorKind::InvalidInput);
            }
            other => panic!("expected WriteFile InvalidInput on collision, got: {other:?}"),
        }
    }
    assert_eq!(fs::read_to_string(&blocks).unwrap(), "A1\t.\nA2\tB2\n");
    assert_eq!(fs::read_to_string(&rbh).unwrap(), "A1\tB1\t1.00\n");

    // 2) Corrupt UTF-8 in rbh_path reports ReadFile(rbh_path) and leaves pre-existing output intact.
    let bad_rbh = tmp.path().join("bad.rbh");
    fs::write(&bad_rbh, b"A1\t\xFF\xFE\n").unwrap();
    let out = tmp.path().join("A.B.ortholog");
    fs::write(&out, "ORIGINAL_ORTHOLOG\n").unwrap();

    let err_rbh = make_ortholog(&blocks, &bad_rbh, &out).expect_err("invalid UTF-8 rbh must fail");
    match err_rbh {
        ProjectError::Io(IoError::ReadFile { path, .. }) => assert_eq!(path, bad_rbh),
        other => panic!("expected ReadFile on bad_rbh, got: {other:?}"),
    }
    assert_eq!(fs::read_to_string(&out).unwrap(), "ORIGINAL_ORTHOLOG\n");

    // 3) Corrupt UTF-8 mid-file in blocks_path reports ReadFile(blocks_path), cleans up staged
    //    temp file, and does not create or truncate output_path.
    let bad_blocks = tmp.path().join("bad.blocks");
    fs::write(&bad_blocks, b"A1\t.\nA2\t\xFF\xFE\n").unwrap();
    let fresh_out = tmp.path().join("fresh.ortholog");

    let err_blocks_fresh =
        make_ortholog(&bad_blocks, &rbh, &fresh_out).expect_err("bad blocks must fail");
    match err_blocks_fresh {
        ProjectError::Io(IoError::ReadFile { path, .. }) => assert_eq!(path, bad_blocks),
        other => panic!("expected ReadFile on bad_blocks, got: {other:?}"),
    }
    assert!(
        !fresh_out.exists(),
        "failed make_ortholog must not leave truncated fresh output"
    );

    let err_blocks_existing =
        make_ortholog(&bad_blocks, &rbh, &out).expect_err("bad blocks must fail");
    assert!(matches!(
        err_blocks_existing,
        ProjectError::Io(IoError::ReadFile { path, .. }) if path == bad_blocks
    ));
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        "ORIGINAL_ORTHOLOG\n",
        "failed make_ortholog must preserve pre-existing output"
    );

    let leftover_temps: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".synten-"))
        .collect();
    assert!(
        leftover_temps.is_empty(),
        "must not leave staged temp files behind: {leftover_temps:?}"
    );
}

#[test]
fn cli_ortholog_rejects_full_combined_with_quota() {
    let tmp = tempfile::tempdir().unwrap();
    copy_fixture_files("cross_small", &["A.bed", "B.bed", "A.B.last"], tmp.path());

    for quota_arg in ["1:2", "1:1"] {
        let out = synten_cmd(tmp.path())
            .args(["ortholog", "A", "B", "--full", "--quota", quota_arg])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for --full --quota {quota_arg}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("--full") && stderr.contains("1:1"),
            "expected actionable 1:1 quota explanation, got: {stderr}"
        );
    }
}

#[test]
fn cscore_inline_self_prefilter_drops_high_identity_hits_and_preserves_paralog_rbh() {
    use synten::io::BlastTabReader;

    let raw_last = concat!(
        // Raw identical self-hit -> dropped in both modes.
        "S1.1\tS1.1\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-50\t1000\n",
        // High-identity self-comparison hit (pctid >= 98 && evalue <= 0.01) -> dropped when is_self=true.
        "S1\tS2\t98.00\t200\t4\t0\t1\t200\t1\t200\t0.01\t900\n",
        // Valid paralog RBH for S1 that would be suppressed if S1 vs S2 polluted best_score[S1]=900.
        "S1\tS5\t85.00\t180\t27\t0\t1\t180\t1\t180\t1e-30\t400\n",
        // High pctid but evalue > 0.01 -> survives inline self pre-filter.
        "S3\tS4\t99.50\t120\t1\t0\t1\t120\t1\t120\t0.011\t300\n",
    );

    // Without is_self: S1 vs S2 wins best_score=900 and suppresses S1 vs S5 (400/900 = 0.44).
    let res_non_self = extract_cscore_replay(
        || {
            Ok(BlastTabReader::new(
                Cursor::new(raw_last.as_bytes()),
                "inline.last",
            ))
        },
        &CscoreConfig::default(),
    )
    .unwrap();
    let pairs_non_self: Vec<(&str, &str)> = res_non_self
        .pairs
        .iter()
        .map(|p| (p.query.as_str(), p.subject.as_str()))
        .collect();
    assert_eq!(pairs_non_self, vec![("S1", "S2"), ("S3", "S4")]);
    assert_eq!(res_non_self.stats.self_prefilter_dropped, 0);

    // With is_self=true: S1 vs S2 is dropped before Pass 1 best_score so S1 vs S5 wins RBH!
    let res_self = extract_cscore_replay(
        || {
            Ok(BlastTabReader::new(
                Cursor::new(raw_last.as_bytes()),
                "inline.last",
            ))
        },
        &CscoreConfig {
            is_self: true,
            ..CscoreConfig::default()
        },
    )
    .unwrap();
    let pairs_self: Vec<(&str, &str)> = res_self
        .pairs
        .iter()
        .map(|p| (p.query.as_str(), p.subject.as_str()))
        .collect();
    assert_eq!(pairs_self, vec![("S1", "S5"), ("S3", "S4")]);
    assert_eq!(res_self.stats.self_hits_dropped, 1);
    assert_eq!(res_self.stats.self_prefilter_dropped, 1);

    // Invalid self_remove when is_self=true is rejected.
    for bad in [-1.0, 100.5, f64::NAN, f64::INFINITY] {
        let err = extract_cscore_replay(
            || {
                Ok(BlastTabReader::new(
                    Cursor::new(raw_last.as_bytes()),
                    "inline.last",
                ))
            },
            &CscoreConfig {
                is_self: true,
                self_remove: bad,
                ..CscoreConfig::default()
            },
        )
        .unwrap_err();
        assert!(matches!(err, ProjectError::InvalidSelfRemove(_)));
    }
}

#[test]
fn cli_ortholog_full_self_comparison_applies_inline_self_prefilter_before_rbh_recruitment() {
    let tmp = tempfile::tempdir().unwrap();
    copy_fixture_files("self_small", &["S.bed", "S.S.last"], tmp.path());

    // Append two hits for unanchored S1g000:
    //  1) High-identity hit (pctid=99.0 >= 98, evalue=1e-60 <= 0.01, score=950) -> MUST be dropped.
    //  2) Valid paralog hit (pctid=88.0, evalue=1e-35, score=400) -> MUST become RBH & be recruited.
    let last_path = tmp.path().join("S.S.last");
    let mut last_content = fs::read_to_string(&last_path).unwrap();
    last_content.push_str(
        "S1g000\tS2g014\t99.00\t240\t2\t0\t1\t240\t1\t240\t1e-60\t950\n\
         S1g000\tS2g013\t88.00\t180\t21\t0\t1\t180\t1\t180\t1e-35\t400\n",
    );
    fs::write(&last_path, last_content).unwrap();

    let out = synten_cmd(tmp.path())
        .args(["ortholog", "S", "S", "--full"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "self ortholog --full failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let rbh = read_decoded(&tmp.path().join("S.S.rbh"));
    assert!(
        !rbh.contains("S1g000\tS2g014\t"),
        "high-identity self hit S1g000->S2g014 must be pre-filtered out of S.S.rbh:\n{rbh}"
    );
    assert!(
        rbh.contains("S1g000\tS2g013\t1.00\n"),
        "valid paralog RBH S1g000->S2g013 must survive in S.S.rbh:\n{rbh}"
    );

    let ortholog = read_decoded(&tmp.path().join("S.S.ortholog"));
    assert!(
        ortholog.lines().any(|l| l == "S1g000\tS2g013"),
        "S.S.ortholog must recruit valid paralog S2g013 for S1g000:\n{ortholog}"
    );
    assert!(
        !ortholog.lines().any(|l| l == "S1g000\tS2g014"),
        "S.S.ortholog must NOT recruit pre-filtered S2g014 for S1g000:\n{ortholog}"
    );
}
