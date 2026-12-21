mod common;

use std::fs;

use common::{bed_from_lines, blast_reader_detailed as blast_reader, fixture_dir};
use synten::io::{Anchor, AnchorScore, BedIndex, BedParseOptions, SyntenyBlock};
use synten::liftover::{FULL_DEFAULT_DIST, LiftoverConfig, liftover_reader, liftover_to_file};
use tempfile::tempdir;

fn assert_golden_liftover_parity(
    rel_dir: &str,
    qbed_name: &str,
    sbed_name: &str,
    blast_name: &str,
    anchors_name: &str,
    expected_lifted_name: &str,
    config: &LiftoverConfig,
) {
    let dir = fixture_dir(rel_dir);
    let qbed =
        BedIndex::from_path(dir.join(qbed_name), BedParseOptions::default()).expect("load qbed");
    let sbed =
        BedIndex::from_path(dir.join(sbed_name), BedParseOptions::default()).expect("load sbed");
    let out_dir = tempdir().expect("tempdir");
    let out_path = out_dir.path().join("actual.lifted.anchors");

    liftover_to_file(
        dir.join(blast_name),
        dir.join(anchors_name),
        &out_path,
        &qbed,
        &sbed,
        config,
    )
    .expect("golden liftover should succeed");

    let actual = fs::read_to_string(&out_path).expect("read actual lifted anchors");
    let expected =
        fs::read_to_string(dir.join(expected_lifted_name)).expect("read expected lifted anchors");
    assert_eq!(
        actual, expected,
        "byte-exact parity mismatch for {rel_dir}/{expected_lifted_name} (input {blast_name})"
    );
}

#[test]
fn rescues_hits_within_strict_l1_dist_and_skips_zero_and_boundary() {
    let q_lines: Vec<String> = (0..25)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..25)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let anchors = vec![SyntenyBlock::new(vec![
        Anchor {
            query: "Aq07".into(),
            subject: "Bs07".into(),
            score: AnchorScore::scanned(500),
        },
        Anchor {
            query: "Aq10".into(),
            subject: "Bs10".into(),
            score: AnchorScore::scanned(500),
        },
    ])];

    // (10,10) -> d_L1 = 0 (skip rescue, keep existing once)
    // (15,14) -> d_L1 = |15-10| + |14-10| = 9 < 10 (rescued as 310L, fractional 310.9 truncated)
    // (15,15) -> d_L1 = |15-10| + |15-10| = 10 == dist (strictly excluded)
    // (02,04) -> d_L1 = |2-7| + |4-7| = 8 < 10 (rescued as 220L, appended AFTER (15,14) preserving raw input order, NOT re-sorted)
    let hits = [
        ("Aq07", "Bs07", 92.0, 1e-50, 500.0),
        ("Aq10", "Bs10", 92.0, 1e-50, 500.0),
        ("Aq15", "Bs14", 85.0, 1e-25, 310.9),
        ("Aq15", "Bs15", 85.0, 1e-25, 320.0),
        ("Aq02", "Bs04", 84.0, 1e-20, 220.4),
    ];

    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("liftover succeeds");

    assert_eq!(res.blocks.len(), 1);
    let rows: Vec<(&str, &str, AnchorScore)> = res.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str(), a.score))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("Aq07", "Bs07", AnchorScore::scanned(500)),
            ("Aq10", "Bs10", AnchorScore::scanned(500)),
            ("Aq15", "Bs14", AnchorScore::lifted(310)),
            ("Aq02", "Bs04", AnchorScore::lifted(220)),
        ]
    );
    assert_eq!(res.stats.lifted_anchor_count, 2);
}

#[test]
fn breaks_equidistant_l1_ties_by_block_then_anchor_index_even_when_ranks_reversed() {
    let q_lines: Vec<String> = (0..20)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..20)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    // Place Block 0 at HIGHER rank (12,12) and Block 1 at LOWER rank (8,8).
    // Candidate (10,10) is equidistant (d_L1 = 4) from both. Even though (8,8) sorts
    // earlier by rank, deterministic `(block_index, anchor_index)` tie-breaking MUST assign
    // (10,10) to Block 0.
    let anchors = vec![
        SyntenyBlock::new(vec![Anchor {
            query: "Aq12".into(),
            subject: "Bs12".into(),
            score: AnchorScore::scanned(500),
        }]),
        SyntenyBlock::new(vec![Anchor {
            query: "Aq08".into(),
            subject: "Bs08".into(),
            score: AnchorScore::scanned(500),
        }]),
    ];

    let hits = [
        ("Aq12", "Bs12", 92.0, 1e-50, 500.0),
        ("Aq08", "Bs08", 92.0, 1e-50, 500.0),
        ("Aq10", "Bs10", 88.0, 1e-30, 350.0),
    ];

    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("liftover succeeds");

    assert_eq!(res.blocks.len(), 2);
    assert_eq!(res.blocks[0].anchors.len(), 2);
    assert_eq!(res.blocks[0].anchors[1].query, "Aq10");
    assert_eq!(res.blocks[0].anchors[1].subject, "Bs10");
    assert_eq!(res.blocks[0].anchors[1].score, AnchorScore::lifted(350));
    assert_eq!(res.blocks[1].anchors.len(), 1);
}

#[test]
fn first_hsp_wins_for_both_score_sync_and_rescue() {
    let q_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let anchors = vec![SyntenyBlock::new(vec![
        Anchor {
            query: "Aq00".into(),
            subject: "Bs00".into(),
            score: AnchorScore::scanned(500),
        },
        Anchor {
            query: "Aq01".into(),
            subject: "Bs01".into(),
            score: AnchorScore::scanned(520),
        },
    ])];

    let hits = [
        ("Aq00", "Bs00", 85.0, 1e-30, 300.0), // first HSP wins over 500
        ("Aq00", "Bs00", 95.0, 1e-60, 500.0),
        ("Aq01", "Bs01", 92.0, 1e-55, 520.0),
        ("Aq02", "Bs02", 80.0, 1e-20, 250.0), // first HSP wins over 290
        ("Aq02", "Bs02", 84.0, 1e-25, 290.0),
    ];

    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("liftover succeeds");

    assert_eq!(res.blocks.len(), 1);
    assert_eq!(res.blocks[0].anchors[0].score, AnchorScore::scanned(300));
    assert_eq!(res.blocks[0].anchors[1].score, AnchorScore::scanned(520));
    assert_eq!(res.blocks[0].anchors[2].score, AnchorScore::lifted(250));
    assert_eq!(res.stats.duplicate_pairs_dropped, 2);
    assert_eq!(res.stats.scores_updated, 1);
}

#[test]
fn syncs_scores_preserves_matching_l_suffix_and_drops_missing_and_empty_blocks() {
    let q_lines: Vec<String> = (0..12)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..12)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let anchors = vec![
        SyntenyBlock::new(vec![
            Anchor {
                query: "Aq00".into(),
                subject: "Bs00".into(),
                score: AnchorScore::scanned(999), // mismatch -> 420
            },
            Anchor {
                query: "Aq01".into(),
                subject: "Bs01".into(),
                score: AnchorScore::lifted(430), // matches 430.8 -> keep 430L
            },
            Anchor {
                query: "Aq02".into(),
                subject: "Bs02".into(),
                score: AnchorScore::lifted(888), // mismatch -> overwrite to 435 (no L)
            },
            Anchor {
                query: "Aq03".into(),
                subject: "Bs03".into(),
                score: AnchorScore::scanned(777), // missing from raw hits -> drop
            },
            Anchor {
                query: "Aq04".into(),
                subject: "Bs04".into(),
                score: AnchorScore::scanned(440), // matches -> keep 440
            },
        ]),
        SyntenyBlock::new(vec![
            Anchor {
                query: "Aq08".into(),
                subject: "Bs08".into(),
                score: AnchorScore::scanned(600), // missing -> entire block dropped
            },
            Anchor {
                query: "Aq09".into(),
                subject: "Bs09".into(),
                score: AnchorScore::scanned(610),
            },
        ]),
    ];

    let hits = [
        ("Aq00", "Bs00", 91.0, 1e-45, 420.0),
        ("Aq01", "Bs01", 91.5, 1e-46, 430.8),
        ("Aq02", "Bs02", 91.8, 1e-46, 435.0),
        ("Aq04", "Bs04", 92.0, 1e-47, 440.0),
    ];

    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("liftover succeeds");

    assert_eq!(res.blocks.len(), 1);
    let rows: Vec<(&str, &str, AnchorScore)> = res.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str(), a.score))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("Aq00", "Bs00", AnchorScore::scanned(420)),
            ("Aq01", "Bs01", AnchorScore::lifted(430)),
            ("Aq02", "Bs02", AnchorScore::scanned(435)),
            ("Aq04", "Bs04", AnchorScore::scanned(440)),
        ]
    );
    assert_eq!(res.stats.existing_anchors_dropped, 3);
    assert_eq!(res.stats.scores_updated, 2);
    assert_eq!(res.stats.empty_blocks_dropped, 1);
    assert_eq!(res.stats.output_block_count, 1);
    assert_eq!(res.stats.output_anchor_count, 4);
}

#[test]
fn normalizes_ids_and_respects_no_strip_names() {
    let qbed_norm = bed_from_lines(&[
        "Chr1\t1000\t2000\tev123.1\t0\t+",
        "Chr1\t3000\t4000\tgeneA\t0\t+",
        "Chr1\t5000\t6000\tgeneB.10\t0\t+",
    ]);
    let sbed_norm = bed_from_lines(&[
        "Chr1\t1000\t2000\tB1\t0\t+",
        "Chr1\t3000\t4000\tB2\t0\t+",
        "Chr1\t5000\t6000\tB3\t0\t+",
    ]);

    let anchors = vec![SyntenyBlock::new(vec![Anchor {
        query: "ev123.1".into(),
        subject: "B1".into(),
        score: AnchorScore::scanned(500),
    }])];
    let hits = [
        ("ev123.1|desc", "B1.1|iso", 94.0, 1e-60, 500.0),
        ("geneA.1|x", "B2.1", 92.0, 1e-50, 410.0),
        ("geneB.10|tag", "B3.1", 91.0, 1e-45, 420.0),
    ];

    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed_norm,
        &sbed_norm,
        &LiftoverConfig::default(),
    )
    .expect("normalized liftover succeeds");
    assert_eq!(res.blocks.len(), 1);
    assert_eq!(res.blocks[0].anchors.len(), 3);
    assert_eq!(res.blocks[0].anchors[1].query, "geneA");
    assert_eq!(res.blocks[0].anchors[1].score, AnchorScore::lifted(410));
    assert_eq!(res.blocks[0].anchors[2].query, "geneB.10");
    assert_eq!(res.blocks[0].anchors[2].score, AnchorScore::lifted(420));

    // With no_strip_names=true, raw IDs with `.1` and `|tag` are matched verbatim.
    let qbed_raw = bed_from_lines(&[
        "Chr1\t1000\t2000\tev123.1|desc\t0\t+",
        "Chr1\t3000\t4000\tgeneA.1|x\t0\t+",
    ]);
    let sbed_raw = bed_from_lines(&[
        "Chr1\t1000\t2000\tB1.1|iso\t0\t+",
        "Chr1\t3000\t4000\tB2.1\t0\t+",
    ]);
    let raw_anchors = vec![SyntenyBlock::new(vec![Anchor {
        query: "ev123.1|desc".into(),
        subject: "B1.1|iso".into(),
        score: AnchorScore::scanned(500),
    }])];
    let raw_cfg = LiftoverConfig {
        no_strip_names: true,
        ..LiftoverConfig::default()
    };
    let raw_res = liftover_reader(
        blast_reader(&hits),
        &raw_anchors,
        &qbed_raw,
        &sbed_raw,
        &raw_cfg,
    )
    .expect("no_strip_names liftover succeeds");
    assert_eq!(raw_res.blocks.len(), 1);
    assert_eq!(raw_res.blocks[0].anchors.len(), 2);
    assert_eq!(raw_res.blocks[0].anchors[1].query, "geneA.1|x");
    assert_eq!(raw_res.blocks[0].anchors[1].subject, "B2.1");
    assert_eq!(raw_res.stats.unmatched_hits_dropped, 1);
}

#[test]
fn ignores_non_anchor_chr_pairs_unmatched_ids_empty_anchors_and_zero_dist() {
    let qbed = bed_from_lines(&[
        "Chr1\t1000\t2000\tA1g0\t0\t+",
        "Chr1\t3000\t4000\tA1g1\t0\t+",
        "Chr2\t1000\t2000\tA2g0\t0\t+",
    ]);
    let sbed = bed_from_lines(&[
        "Chr1\t1000\t2000\tB1g0\t0\t+",
        "Chr1\t3000\t4000\tB1g1\t0\t+",
        "Chr2\t1000\t2000\tB2g0\t0\t+",
    ]);
    let hits = [
        ("A1g0", "B1g0", 95.0, 1e-60, 500.0),
        ("A1g1", "B1g1", 92.0, 1e-50, 450.0),
        ("A2g0", "B2g0", 96.0, 1e-70, 600.0), // Chr2-Chr2 has no anchors
        ("MISSING", "B1g0", 95.0, 1e-60, 500.0),
    ];

    // Empty input anchors -> empty output
    let empty_res = liftover_reader(
        blast_reader(&hits),
        &[],
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("empty anchors succeeds");
    assert!(empty_res.blocks.is_empty());

    // Only Chr1-Chr1 has anchors; Chr2-Chr2 dropped, MISSING dropped.
    let anchors = vec![SyntenyBlock::new(vec![Anchor {
        query: "A1g0".into(),
        subject: "B1g0".into(),
        score: AnchorScore::scanned(999),
    }])];
    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("liftover succeeds");
    assert_eq!(res.blocks.len(), 1);
    assert_eq!(res.blocks[0].anchors.len(), 2);
    assert_eq!(res.stats.non_anchor_chr_pair_dropped, 1);
    assert_eq!(res.stats.unmatched_hits_dropped, 1);

    // dist == 0 rescues nothing, still syncs existing anchor score.
    let zero_dist_cfg = LiftoverConfig {
        dist: 0,
        ..LiftoverConfig::default()
    };
    let res_zero = liftover_reader(blast_reader(&hits), &anchors, &qbed, &sbed, &zero_dist_cfg)
        .expect("dist=0 liftover succeeds");
    assert_eq!(res_zero.blocks.len(), 1);
    assert_eq!(res_zero.blocks[0].anchors.len(), 1);
    assert_eq!(
        res_zero.blocks[0].anchors[0].score,
        AnchorScore::scanned(500)
    );
    assert_eq!(res_zero.stats.lifted_anchor_count, 0);
}

#[test]
fn self_comparison_applies_inline_prefilter_fold_and_diag40_boundaries() {
    let mut lines = Vec::new();
    for i in 0..80 {
        lines.push(format!(
            "Chr1\t{}\t{}\tS1g{i:03}\t0\t+",
            i * 1000,
            i * 1000 + 500
        ));
    }
    for i in 0..10 {
        lines.push(format!(
            "Chr2\t{}\t{}\tS2g{i:03}\t0\t+",
            i * 1000,
            i * 1000 + 500
        ));
    }
    let bed = bed_from_lines(&lines.iter().map(String::as_str).collect::<Vec<_>>());

    // Block 0 on Chr1-Chr1 at (10, 50) (si - qi = 40)
    // Block 1 on Chr1-Chr2 at (78, 80) (cross-chr, si - qi = 2 < 40 -> allowed!)
    let anchors = vec![
        SyntenyBlock::new(vec![Anchor {
            query: "S1g010".into(),
            subject: "S1g050".into(),
            score: AnchorScore::scanned(500),
        }]),
        SyntenyBlock::new(vec![Anchor {
            query: "S1g078".into(),
            subject: "S2g000".into(),
            score: AnchorScore::scanned(550),
        }]),
    ];

    let hits = [
        // Raw query == subject dropped BEFORE normalization
        ("S1g010.1", "S1g010.1", 90.0, 1e-50, 900.0),
        // Exact prefilter boundary pctid == 98.0 && evalue == 0.01 -> DROPPED (must not overwrite 500!)
        ("S1g010", "S1g050", 98.0, 0.01, 999.0),
        // Distinct raw isoforms normalizing to same gene -> dropped by qi == si
        ("S1g010.1", "S1g010.2", 90.0, 1e-50, 700.0),
        // Existing anchor (10, 50) passing prefilter (pctid == 97.99 && evalue == 0.01 -> KEPT)
        ("S1g010.1", "S1g050.1", 97.99, 0.01, 500.0),
        // Same-chr si - qi == 39 -> DROPPED even though d_L1 == 1 from (10, 50)
        ("S1g011", "S1g050", 90.0, 1e-40, 410.0),
        // Same-chr si - qi == 40, reversed (qi > si) folded to (11, 51), pctid == 98.0 && evalue == 0.011 -> KEPT & RESCUED!
        ("S1g051", "S1g011", 98.0, 0.011, 420.0),
        // Mirrored duplicate of (11, 51) -> dropped as duplicate
        ("S1g011", "S1g051", 90.0, 1e-40, 999.0),
        // Cross-chr existing anchor (78, 80), reversed in raw file -> folded & kept
        ("S2g000", "S1g078", 92.0, 1e-50, 550.0),
        // Cross-chr neighbor (79, 81) has si - qi = 2 < 40, NOT dropped because cross-chr -> RESCUED!
        ("S2g001", "S1g079", 91.0, 1e-45, 480.0),
    ];

    let cfg = LiftoverConfig {
        is_self: true,
        ..LiftoverConfig::default()
    };
    let res = liftover_reader(blast_reader(&hits), &anchors, &bed, &bed, &cfg)
        .expect("self liftover succeeds");

    assert_eq!(res.blocks.len(), 2);
    assert_eq!(res.blocks[0].anchors.len(), 2);
    assert_eq!(res.blocks[0].anchors[0].score, AnchorScore::scanned(500));
    assert_eq!(res.blocks[0].anchors[1].query, "S1g011");
    assert_eq!(res.blocks[0].anchors[1].subject, "S1g051");
    assert_eq!(res.blocks[0].anchors[1].score, AnchorScore::lifted(420));

    assert_eq!(res.blocks[1].anchors.len(), 2);
    assert_eq!(res.blocks[1].anchors[0].score, AnchorScore::scanned(550));
    assert_eq!(res.blocks[1].anchors[1].query, "S1g079");
    assert_eq!(res.blocks[1].anchors[1].subject, "S2g001");
    assert_eq!(res.blocks[1].anchors[1].score, AnchorScore::lifted(480));

    assert_eq!(res.stats.self_identical_dropped, 1);
    assert_eq!(res.stats.self_prefilter_dropped, 1);
    assert_eq!(res.stats.self_same_gene_dropped, 1);
    assert_eq!(res.stats.self_near_diag_dropped, 1);
    assert_eq!(res.stats.duplicate_pairs_dropped, 1);
}

#[test]
fn self_comparison_uses_qbed_rank_space_even_when_sbed_is_smaller_and_distinct() {
    let q_lines: Vec<String> = (0..70)
        .map(|i| format!("Chr1\t{}\t{}\tS1g{i:03}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    // Distinct and much smaller sbed: would panic on out-of-bounds rank or drop anchors/corrupt IDs
    // if `liftover_reader` did not bind `sbed = qbed` when `is_self` is true.
    let smaller_distinct_sbed =
        bed_from_lines(&["ChrX\t0\t100\tOther0\t0\t+", "ChrX\t200\t300\tOther1\t0\t+"]);

    let anchors = vec![SyntenyBlock::new(vec![Anchor {
        query: "S1g010".into(),
        subject: "S1g050".into(),
        score: AnchorScore::scanned(999),
    }])];
    let hits = [
        ("S1g010", "S1g050", 92.0, 1e-50, 500.0),
        ("S1g051", "S1g011", 91.0, 1e-45, 420.0), // reversed -> folded to (11, 51) and rescued
    ];

    let cfg = LiftoverConfig {
        is_self: true,
        ..LiftoverConfig::default()
    };
    let res = liftover_reader(
        blast_reader(&hits),
        &anchors,
        &qbed,
        &smaller_distinct_sbed,
        &cfg,
    )
    .expect("self liftover must use qbed rank space without panicking");

    assert_eq!(res.blocks.len(), 1);
    let rows: Vec<(&str, &str, AnchorScore)> = res.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str(), a.score))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("S1g010", "S1g050", AnchorScore::scanned(500)),
            ("S1g011", "S1g051", AnchorScore::lifted(420)),
        ]
    );
    assert_eq!(res.stats.lifted_anchor_count, 1);
    assert_eq!(res.stats.scores_updated, 1);
}

#[test]
fn handles_input_anchors_absent_from_bed_for_partial_drop_and_all_missing_early_return() {
    let qbed = bed_from_lines(&[
        "Chr1\t1000\t2000\tAq00\t0\t+",
        "Chr1\t3000\t4000\tAq01\t0\t+",
    ]);
    let sbed = bed_from_lines(&[
        "Chr1\t1000\t2000\tBs00\t0\t+",
        "Chr1\t3000\t4000\tBs01\t0\t+",
    ]);
    let hits = [
        ("Aq00", "Bs00", 95.0, 1e-60, 500.0),
        ("Aq01", "Bs01", 92.0, 1e-50, 410.0),
    ];

    // 1) Partial drop: valid anchor is synced & rescues neighbor; BED-missing anchor is dropped.
    let partial_anchors = vec![SyntenyBlock::new(vec![
        Anchor {
            query: "Aq00".into(),
            subject: "Bs00".into(),
            score: AnchorScore::scanned(999),
        },
        Anchor {
            query: "MISSING_Q".into(),
            subject: "Bs01".into(),
            score: AnchorScore::scanned(600),
        },
    ])];
    let partial_res = liftover_reader(
        blast_reader(&hits),
        &partial_anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("partial missing BED anchor liftover succeeds");

    assert_eq!(partial_res.blocks.len(), 1);
    let rows: Vec<(&str, &str, AnchorScore)> = partial_res.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str(), a.score))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("Aq00", "Bs00", AnchorScore::scanned(500)),
            ("Aq01", "Bs01", AnchorScore::lifted(410)),
        ]
    );
    assert_eq!(partial_res.stats.input_block_count, 1);
    assert_eq!(partial_res.stats.input_anchor_count, 2);
    assert_eq!(partial_res.stats.lifted_anchor_count, 1);
    assert_eq!(partial_res.stats.existing_anchors_dropped, 1);
    assert_eq!(partial_res.stats.empty_blocks_dropped, 0);
    assert_eq!(partial_res.stats.scores_updated, 1);
    assert_eq!(partial_res.stats.output_block_count, 1);
    assert_eq!(partial_res.stats.output_anchor_count, 2);

    // 2) All input anchors missing from BED: early return with accurate drop counts and 0 hits read.
    let all_missing_anchors = vec![
        SyntenyBlock::new(vec![
            Anchor {
                query: "MISSING_Q1".into(),
                subject: "Bs00".into(),
                score: AnchorScore::scanned(500),
            },
            Anchor {
                query: "Aq00".into(),
                subject: "MISSING_S1".into(),
                score: AnchorScore::scanned(510),
            },
        ]),
        SyntenyBlock::new(vec![Anchor {
            query: "MISSING_Q2".into(),
            subject: "MISSING_S2".into(),
            score: AnchorScore::scanned(520),
        }]),
    ];
    let all_missing_res = liftover_reader(
        blast_reader(&hits),
        &all_missing_anchors,
        &qbed,
        &sbed,
        &LiftoverConfig::default(),
    )
    .expect("all-missing BED anchor liftover succeeds");

    assert!(all_missing_res.blocks.is_empty());
    assert_eq!(all_missing_res.stats.input_block_count, 2);
    assert_eq!(all_missing_res.stats.input_anchor_count, 3);
    assert_eq!(all_missing_res.stats.existing_anchors_dropped, 3);
    assert_eq!(all_missing_res.stats.empty_blocks_dropped, 2);
    assert_eq!(all_missing_res.stats.output_block_count, 0);
    assert_eq!(all_missing_res.stats.output_anchor_count, 0);
    assert_eq!(all_missing_res.stats.total_hits_read, 0);
}

#[test]
fn golden_parity_cross_small_lifted_anchors_plain_zst_and_gz() {
    for blast_file in ["A.B.last", "A.B.last.zst", "A.B.last.gz"] {
        assert_golden_liftover_parity(
            "cross_small",
            "A.bed",
            "B.bed",
            blast_file,
            "A.B.anchors",
            "A.B.lifted.anchors",
            &LiftoverConfig::default(),
        );
    }
}

#[test]
fn golden_parity_cross_small_1x1_lifted_anchors() {
    assert_golden_liftover_parity(
        "cross_small",
        "A.bed",
        "B.bed",
        "A.B.last",
        "A.B.1x1.anchors",
        "A.B.1x1.lifted.anchors",
        &LiftoverConfig {
            dist: FULL_DEFAULT_DIST,
            ..LiftoverConfig::default()
        },
    );
}

#[test]
fn golden_parity_self_small_lifted_anchors_raw_compressed_and_prefiltered() {
    let self_cfg = LiftoverConfig {
        is_self: true,
        ..LiftoverConfig::default()
    };
    for blast_file in [
        "S.S.last",
        "S.S.last.zst",
        "S.S.last.gz",
        "S.S.last.P98L0.inverse",
    ] {
        assert_golden_liftover_parity(
            "self_small",
            "S.bed",
            "S.bed",
            blast_file,
            "S.S.anchors",
            "S.S.lifted.anchors",
            &self_cfg,
        );
    }
}

#[test]
fn golden_parity_edge_boundary_liftover_dist() {
    assert_golden_liftover_parity(
        "edge_cases/boundary_liftover_dist",
        "A.bed",
        "B.bed",
        "A.B.last",
        "A.B.anchors",
        "A.B.lifted.anchors",
        &LiftoverConfig::default(),
    );
}

#[test]
fn golden_parity_edge_equidistant_anchors() {
    assert_golden_liftover_parity(
        "edge_cases/equidistant_anchors",
        "A.bed",
        "B.bed",
        "A.B.last",
        "A.B.anchors",
        "A.B.lifted.anchors",
        &LiftoverConfig::default(),
    );
}

#[test]
fn golden_parity_edge_repeated_hsps() {
    assert_golden_liftover_parity(
        "edge_cases/repeated_hsps",
        "A.bed",
        "B.bed",
        "A.B.last",
        "A.B.anchors",
        "A.B.lifted.anchors",
        &LiftoverConfig::default(),
    );
}

#[test]
fn golden_parity_edge_score_sync_empty_blocks() {
    assert_golden_liftover_parity(
        "edge_cases/score_sync_empty_blocks",
        "A.bed",
        "B.bed",
        "A.B.last",
        "A.B.anchors",
        "A.B.lifted.anchors",
        &LiftoverConfig::default(),
    );
}
