mod common;

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Cursor;

use common::{bed_from_lines, copy_fixture_files, fixtures_dir, synten_cmd};
use synten::io::{Anchor, AnchorScore, BedIndex, BedParseOptions, SyntenyBlock, read_anchors};
use synten::report::{
    Orientation, ReportError, ScreenConfig, SimpleConfig, build_simple_blocks, compute_depth,
    default_simple_path, format_depth_report, format_summary_report, parse_ids_file, screen_blocks,
    screen_to_file, simple_to_file, summarize_anchors_file, summarize_blocks, write_depth_file,
    write_depth_result, write_simple,
};
use tempfile::TempDir;

#[test]
fn simple_matches_cross_small_golden_under_jcvi_compat_and_fixes_header_canonically() {
    let fx = fixtures_dir().join("cross_small");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).expect("qbed");
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).expect("sbed");
    let expected_jcvi = fs::read_to_string(fx.join("A.B.simple")).expect("read golden A.B.simple");

    let dir = TempDir::new().expect("tempdir");

    // 1) --jcvi-compat: byte-exact parity with pinned JCVI golden (swapped header quirk).
    let compat_out = dir.path().join("A.B.compat.simple");
    let rows = simple_to_file(
        fx.join("A.B.anchors"),
        &compat_out,
        &qbed,
        &sbed,
        &SimpleConfig {
            noheader: false,
            jcvi_compat: true,
        },
    )
    .expect("simple compat");
    assert_eq!(rows.len(), 4);
    assert_eq!(
        fs::read_to_string(&compat_out).expect("read"),
        expected_jcvi
    );

    // 2) Canonical default: fixed header `Score\tOrientation`, identical data rows.
    let canon_out = dir.path().join("A.B.canon.simple");
    simple_to_file(
        fx.join("A.B.anchors"),
        &canon_out,
        &qbed,
        &sbed,
        &SimpleConfig {
            noheader: false,
            jcvi_compat: false,
        },
    )
    .expect("simple canonical");
    let canon_text = fs::read_to_string(&canon_out).expect("read canon");
    let mut expected_lines = expected_jcvi.lines();
    let _old_header = expected_lines.next().expect("header");
    let body: Vec<&str> = expected_lines.collect();
    let expected_canon = format!(
        "StartGeneA\tEndGeneA\tStartGeneB\tEndGeneB\tScore\tOrientation\n{}\n",
        body.join("\n")
    );
    assert_eq!(canon_text, expected_canon);

    // 3) --noheader suppresses header completely.
    let noheader_out = dir.path().join("A.B.noheader.simple");
    simple_to_file(
        fx.join("A.B.anchors"),
        &noheader_out,
        &qbed,
        &sbed,
        &SimpleConfig {
            noheader: true,
            jcvi_compat: false,
        },
    )
    .expect("simple noheader");
    assert_eq!(
        fs::read_to_string(&noheader_out).expect("read noheader"),
        format!("{}\n", body.join("\n"))
    );
}

#[test]
fn simple_matches_self_small_golden_under_jcvi_compat() {
    let fx = fixtures_dir().join("self_small");
    let bed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).expect("S.bed");
    let expected = fs::read_to_string(fx.join("S.S.simple")).expect("read golden S.S.simple");

    let blocks = read_anchors(fx.join("S.S.anchors")).expect("read S.S.anchors");
    let rows = build_simple_blocks(&blocks, &bed, &bed).expect("build simple");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].orientation, Orientation::Plus);
    assert_eq!(rows[0].score, 5);
    assert_eq!(rows[1].orientation, Orientation::Minus);
    assert_eq!(rows[1].score, 22);

    let mut buf = Vec::new();
    write_simple(
        &mut buf,
        &rows,
        &SimpleConfig {
            noheader: false,
            jcvi_compat: true,
        },
    )
    .expect("write simple");
    assert_eq!(String::from_utf8(buf).expect("utf8"), expected);
}

#[test]
fn simple_handles_single_anchor_vertical_line_and_negative_ols_slope() {
    let qbed = bed_from_lines(&[
        "Chr1\t100\t200\tQ1",
        "Chr1\t300\t400\tQ2",
        "Chr1\t500\t600\tQ3",
        "Chr1\t700\t800\tQ4",
    ]);
    let sbed = bed_from_lines(&[
        "Chr1\t100\t200\tS1",
        "Chr1\t300\t400\tS2",
        "Chr1\t500\t600\tS3",
        "Chr1\t700\t800\tS4",
    ]);

    let single_anchor = SyntenyBlock::new(vec![Anchor {
        query: "Q2".to_string(),
        subject: "S3".to_string(),
        score: AnchorScore::scanned(100),
    }]);

    // All anchors share Q1 (zero x-variance -> slope undefined -> '+').
    let vertical_block = SyntenyBlock::new(vec![
        Anchor {
            query: "Q1".to_string(),
            subject: "S4".to_string(),
            score: AnchorScore::scanned(100),
        },
        Anchor {
            query: "Q1".to_string(),
            subject: "S1".to_string(),
            score: AnchorScore::scanned(100),
        },
    ]);

    // Strictly decreasing subject rank with increasing query rank -> '-'.
    let negative_block = SyntenyBlock::new(vec![
        Anchor {
            query: "Q1".to_string(),
            subject: "S4".to_string(),
            score: AnchorScore::scanned(100),
        },
        Anchor {
            query: "Q2".to_string(),
            subject: "S3".to_string(),
            score: AnchorScore::scanned(100),
        },
        Anchor {
            query: "Q4".to_string(),
            subject: "S1".to_string(),
            score: AnchorScore::scanned(100),
        },
    ]);

    let rows = build_simple_blocks(
        &[single_anchor, vertical_block, negative_block],
        &qbed,
        &sbed,
    )
    .expect("build simple edge cases");

    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].start_gene_a, "Q2");
    assert_eq!(rows[0].end_gene_a, "Q2");
    assert_eq!(rows[0].start_gene_b, "S3");
    assert_eq!(rows[0].end_gene_b, "S3");
    assert_eq!(rows[0].score, 1);
    assert_eq!(rows[0].orientation, Orientation::Plus);

    // Vertical: aspan=1, bspan=4 -> int(sqrt(4)) = 2, orientation = '+'
    assert_eq!(rows[1].score, 2);
    assert_eq!(rows[1].orientation, Orientation::Plus);

    // Negative: start_gene_b is min-rank S1, end_gene_b is max-rank S4, score=int(sqrt(4*4))=4, '-'
    assert_eq!(rows[2].start_gene_a, "Q1");
    assert_eq!(rows[2].end_gene_a, "Q4");
    assert_eq!(rows[2].start_gene_b, "S1");
    assert_eq!(rows[2].end_gene_b, "S4");
    assert_eq!(rows[2].score, 4);
    assert_eq!(rows[2].orientation, Orientation::Minus);

    // Verify writer produces exact TSV with Cursor.
    let mut out = Cursor::new(Vec::new());
    write_simple(
        &mut out,
        &rows,
        &SimpleConfig {
            noheader: true,
            jcvi_compat: false,
        },
    )
    .expect("write");
    assert_eq!(
        String::from_utf8(out.into_inner()).expect("utf8"),
        "Q2\tQ2\tS3\tS3\t1\t+\nQ1\tQ1\tS1\tS4\t2\t+\nQ1\tQ4\tS1\tS4\t4\t-\n"
    );
}

#[test]
fn simple_errors_when_anchor_gene_missing_from_bed() {
    let qbed = bed_from_lines(&["Chr1\t100\t200\tQ1"]);
    let sbed = bed_from_lines(&["Chr1\t100\t200\tS1"]);
    let bad_block = SyntenyBlock::new(vec![Anchor {
        query: "Q_MISSING".to_string(),
        subject: "S1".to_string(),
        score: AnchorScore::scanned(100),
    }]);

    let err = build_simple_blocks(&[bad_block], &qbed, &sbed).unwrap_err();
    assert!(
        matches!(err, ReportError::MissingGene { .. }),
        "expected MissingGene error, got {err:?}"
    );
}

#[test]
fn screen_ids_matches_cross_small_1x1_golden_and_emits_noheader_simple() {
    let fx = fixtures_dir().join("cross_small");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).expect("qbed");
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).expect("sbed");
    let ids = parse_ids_file(fx.join("A.B.1x1")).expect("parse A.B.1x1");
    assert_eq!(ids, HashSet::from([0usize, 2, 3]));

    let dir = TempDir::new().expect("tempdir");
    let out_anchors = dir.path().join("A.B.screened.anchors");
    let res = screen_to_file(
        fx.join("A.B.anchors"),
        &out_anchors,
        &qbed,
        &sbed,
        &ScreenConfig {
            ids: Some(ids),
            emit_simple: true,
            ..ScreenConfig::default()
        },
    )
    .expect("screen_to_file");

    assert_eq!(res.input_block_count, 4);
    assert_eq!(res.retained_block_count, 3);

    let expected_anchors =
        fs::read_to_string(fx.join("A.B.1x1.anchors")).expect("read golden A.B.1x1.anchors");
    assert_eq!(
        fs::read_to_string(&out_anchors).expect("read screened anchors"),
        expected_anchors
    );

    // --simple writes `<out_no_ext>.simple` with noheader = true.
    let out_simple = dir.path().join("A.B.screened.simple");
    assert!(out_simple.is_file(), "expected companion .simple file");
    let simple_text = fs::read_to_string(&out_simple).expect("read companion simple");
    assert_eq!(
        simple_text,
        "A1g01\tA1g17\tB1g01\tB1g17\t17\t+\n\
         A10g01\tA10g05\tB10g01\tB10g05\t5\t+\n\
         A2g01\tA2g05\tB2g12\tB2g18\t5\t-\n"
    );
}

#[test]
fn screen_filters_by_seqids_seqpairs_minsize_and_minspan() {
    let fx = fixtures_dir().join("cross_small");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).expect("qbed");
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).expect("sbed");
    let blocks = read_anchors(fx.join("A.B.anchors")).expect("read A.B.anchors");
    // Blocks in cross_small:
    // 0: (Chr1, Chr1),  len=8, aspan=17, bspan=17
    // 1: (Chr1, Chr2),  len=6, aspan=17, bspan=20
    // 2: (Chr10, Chr10), len=5, aspan=5, bspan=5
    // 3: (Chr2, Chr2),  len=5, aspan=5, bspan=7

    // --seqids requires BOTH query and subject seqid to be in the set.
    let r_seqids = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            seqids: Some(HashSet::from(["Chr1".to_string(), "Chr10".to_string()])),
            ..ScreenConfig::default()
        },
    )
    .expect("seqids");
    assert_eq!(r_seqids.retained_block_count, 2); // blocks 0 and 2 (block 1 has sseqid=Chr2)
    assert_eq!(r_seqids.blocks[0].anchors[0].query, "A1g01");
    assert_eq!(r_seqids.blocks[1].anchors[0].query, "A10g01");

    // --seqpairs on cross-species is directional (Chr1:Chr2 matches block 1, NOT Chr2:Chr1).
    let r_pairs = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            seqpairs: Some(HashSet::from([("Chr1".to_string(), "Chr2".to_string())])),
            ..ScreenConfig::default()
        },
    )
    .expect("seqpairs");
    assert_eq!(r_pairs.retained_block_count, 1);
    assert_eq!(r_pairs.blocks[0].anchors[0].subject, "B2g01");

    let r_pairs_rev = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            seqpairs: Some(HashSet::from([("Chr2".to_string(), "Chr1".to_string())])),
            ..ScreenConfig::default()
        },
    )
    .expect("seqpairs reversed");
    assert_eq!(r_pairs_rev.retained_block_count, 0);

    // --minsize filters on anchor count (len >= 6 keeps blocks 0 and 1).
    let r_size = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            minsize: 6,
            ..ScreenConfig::default()
        },
    )
    .expect("minsize");
    assert_eq!(r_size.retained_block_count, 2);

    // --minspan requires BOTH aspan >= minspan and bspan >= minspan.
    // Block 3 has aspan=5, bspan=7 -> dropped by minspan=6; blocks 0 and 1 survive.
    let r_span = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            minspan: 6,
            ..ScreenConfig::default()
        },
    )
    .expect("minspan");
    assert_eq!(r_span.retained_block_count, 2);

    // minspan=18 drops block 0 (17,17) and block 1 (17,20) too because aspan=17 < 18.
    let r_span_strict = screen_blocks(
        &blocks,
        &qbed,
        &sbed,
        &ScreenConfig {
            minspan: 18,
            ..ScreenConfig::default()
        },
    )
    .expect("minspan 18");
    assert_eq!(r_span_strict.retained_block_count, 0);
}

#[test]
fn screen_enforces_self_intrabound_and_zero_disables_it() {
    // Build a synthetic BED with 420 genes on Chr1 (ranks 0..=419) and 5 genes on Chr2.
    let mut lines = Vec::with_capacity(425);
    for i in 0..420u32 {
        lines.push(format!("Chr1\t{}\t{}\tG1_{i:03}", i * 100, (i + 1) * 100));
    }
    for i in 0..5u32 {
        lines.push(format!("Chr2\t{}\t{}\tG2_{i:03}", i * 100, (i + 1) * 100));
    }
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let bed = bed_from_lines(&line_refs);

    let mk_block = |q0: &str, s0: &str, q1: &str, s1: &str| {
        SyntenyBlock::new(vec![
            Anchor {
                query: q0.to_string(),
                subject: s0.to_string(),
                score: AnchorScore::scanned(500),
            },
            Anchor {
                query: q1.to_string(),
                subject: s1.to_string(),
                score: AnchorScore::scanned(500),
            },
        ])
    };

    // 1) Overlapping identical self-diagonal block [0, 400] vs [0, 400]: gap = 0 < 300 (dropped).
    let b_self_diag = mk_block("G1_000", "G1_000", "G1_400", "G1_400");
    // 2) Near-diagonal shifted overlapping block [0, 400] vs [5, 405]: gap = 0 < 300 (dropped).
    let b_near_diag = mk_block("G1_000", "G1_005", "G1_400", "G1_405");
    // 3) Reversed overlapping block [5, 405] vs [0, 400]: gap = 0 < 300 (dropped).
    let b_rev_overlap = mk_block("G1_005", "G1_000", "G1_405", "G1_400");
    // 4) Disjoint below intrabound: [0, 3] vs [302, 305] -> gap = 302 - 3 = 299 < 300 (dropped).
    let b_gap_299 = mk_block("G1_000", "G1_302", "G1_003", "G1_305");
    // 5) Disjoint at exact intrabound: [0, 3] vs [303, 306] -> gap = 303 - 3 = 300 >= 300 (kept).
    let b_gap_300 = mk_block("G1_000", "G1_303", "G1_003", "G1_306");
    // 6) Disjoint above intrabound: [0, 3] vs [304, 307] -> gap = 304 - 3 = 301 >= 300 (kept).
    let b_gap_301 = mk_block("G1_000", "G1_304", "G1_003", "G1_307");
    // 7) Inter-chromosome Chr1 vs Chr2 (always kept regardless of intrabound).
    let b_inter = mk_block("G1_000", "G2_000", "G1_001", "G2_001");

    let input = vec![
        b_self_diag,
        b_near_diag,
        b_rev_overlap,
        b_gap_299,
        b_gap_300,
        b_gap_301,
        b_inter,
    ];

    // Self with default intrabound=300: drops identical/shifted/reversed overlaps & gap=299;
    // retains gap=300, gap=301, and inter-chr.
    let res_self = screen_blocks(
        &input,
        &bed,
        &bed,
        &ScreenConfig {
            is_self: true,
            intrabound: 300,
            ..ScreenConfig::default()
        },
    )
    .expect("self screen");
    assert_eq!(res_self.retained_block_count, 3);
    assert_eq!(res_self.blocks[0].anchors[0].subject, "G1_303");
    assert_eq!(res_self.blocks[1].anchors[0].subject, "G1_304");
    assert_eq!(res_self.blocks[2].anchors[0].subject, "G2_000");

    // Self with intrabound=0: disables intrabound filter, keeps all 7.
    let res_disabled = screen_blocks(
        &input,
        &bed,
        &bed,
        &ScreenConfig {
            is_self: true,
            intrabound: 0,
            ..ScreenConfig::default()
        },
    )
    .expect("self screen intrabound=0");
    assert_eq!(res_disabled.retained_block_count, 7);

    // Self with --seqpairs Chr2:Chr1 matches folded (Chr1, Chr2) symmetrically via HashSet lookup.
    let res_sym_pair = screen_blocks(
        &input,
        &bed,
        &bed,
        &ScreenConfig {
            is_self: true,
            seqpairs: Some(HashSet::from([("Chr2".to_string(), "Chr1".to_string())])),
            ..ScreenConfig::default()
        },
    )
    .expect("self symmetric seqpairs");
    assert_eq!(res_sym_pair.retained_block_count, 1);
    assert_eq!(res_sym_pair.blocks[0].anchors[0].subject, "G2_000");

    // Non-self does not drop same-chr-name blocks even when interval distance < 300.
    let res_cross = screen_blocks(
        &input,
        &bed,
        &bed,
        &ScreenConfig {
            is_self: false,
            intrabound: 300,
            ..ScreenConfig::default()
        },
    )
    .expect("non-self screen");
    assert_eq!(res_cross.retained_block_count, 7);
}

#[test]
fn parse_ids_file_handles_mixed_delimiters_empty_and_invalid_tokens() {
    let dir = TempDir::new().expect("tempdir");
    let mixed = dir.path().join("ids.txt");
    fs::write(&mixed, "0, 2\n4\t7, 10 \n").expect("write ids");
    assert_eq!(
        parse_ids_file(&mixed).expect("parse mixed"),
        HashSet::from([0usize, 2, 4, 7, 10])
    );

    let empty = dir.path().join("empty.txt");
    fs::write(&empty, "  \n\t\n").expect("write empty");
    assert!(parse_ids_file(&empty).expect("parse empty").is_empty());

    let bad = dir.path().join("bad.txt");
    fs::write(&bad, "0,abc,2\n").expect("write bad");
    assert!(matches!(
        parse_ids_file(&bad).unwrap_err(),
        ReportError::InvalidBlockId { .. }
    ));
}

#[test]
fn depth_cross_small_sums_to_bed_len_computes_peak_and_writes_depthfile() {
    let fx = fixtures_dir().join("cross_small");
    let qbed = BedIndex::from_path(fx.join("A.bed"), BedParseOptions::default()).expect("qbed");
    let sbed = BedIndex::from_path(fx.join("B.bed"), BedParseOptions::default()).expect("sbed");
    let blocks = read_anchors(fx.join("A.B.anchors")).expect("read A.B.anchors");

    let depth = compute_depth(&blocks, &qbed, &sbed, false).expect("compute_depth");

    // Query A (41 genes): half-open [min, max) -> {0: 17, 1: 8, 2: 16}, peak = 2.
    assert_eq!(depth.query.total_genes, qbed.len());
    assert_eq!(depth.query.depth_counts.values().sum::<usize>(), qbed.len());
    assert_eq!(
        depth.query.depth_counts,
        BTreeMap::from([(0, 17), (1, 8), (2, 16)])
    );
    assert_eq!(depth.query.peak_depth, 2);

    // Subject B (51 genes): half-open [min, max) -> {0: 12, 1: 33, 2: 6}, peak = 2.
    let subject = depth.subject.as_ref().expect("subject depth on cross");
    assert_eq!(subject.total_genes, sbed.len());
    assert_eq!(subject.depth_counts.values().sum::<usize>(), sbed.len());
    assert_eq!(
        subject.depth_counts,
        BTreeMap::from([(0, 12), (1, 33), (2, 6)])
    );
    assert_eq!(subject.peak_depth, 2);

    // Single-genome helper emits `<gene_id>\t<depth>\n` in natural-sorted BED order.
    let dir = TempDir::new().expect("tempdir");
    let depthfile = dir.path().join("A.depth");
    write_depth_file(&depthfile, &qbed, &depth.query).expect("write_depth_file");
    let lines: Vec<String> = fs::read_to_string(&depthfile)
        .expect("read depthfile")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines.len(), qbed.len());
    assert_eq!(lines[0], "A1g01\t2");
    assert_eq!(lines[15], "A1g16\t2");
    // Half-open [0, 16) excludes max_rank gene A1g17 (rank 16), matching JCVI range_depth.
    assert_eq!(lines[16], "A1g17\t0");
    assert_eq!(lines[17], "A1g18\t0");
    assert_eq!(lines[25], "A2g01\t1");
    assert_eq!(lines[28], "A2g04\t1");
    assert_eq!(lines[29], "A2g05\t0");
    assert_eq!(lines[35], "A10g01\t1");
    assert_eq!(lines[39], "A10g05\t0");
    assert_eq!(lines[40], "A10g06\t0");

    // Full DepthResult writer emits query followed by subject (matching JCVI --depthfile).
    let both_depthfile = dir.path().join("A.B.depth");
    write_depth_result(&both_depthfile, &depth, &qbed, &sbed).expect("write_depth_result");
    let both_lines: Vec<String> = fs::read_to_string(&both_depthfile)
        .expect("read A.B.depth")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(both_lines.len(), qbed.len() + sbed.len());
    assert_eq!(both_lines[0], "A1g01\t2");
    assert_eq!(both_lines[qbed.len()], "B1g01\t1");
    assert_eq!(both_lines[qbed.len() + 36], "B2g12\t2");
    assert_eq!(both_lines[qbed.len() + 42], "B2g18\t1");
    assert_eq!(both_lines[qbed.len() + 44], "B2g20\t0");

    let report_text = format_depth_report(&depth, "A", Some("B"));
    assert!(report_text.contains("Depth 0:"));
    assert!(report_text.contains("Depth 2:"));
    assert!(report_text.contains("2"));
}

#[test]
fn depth_self_unions_query_and_subject_intervals_on_single_genome() {
    let fx = fixtures_dir().join("self_small");
    let bed = BedIndex::from_path(fx.join("S.bed"), BedParseOptions::default()).expect("S.bed");
    let blocks = read_anchors(fx.join("S.S.anchors")).expect("read S.S.anchors");

    let depth = compute_depth(&blocks, &bed, &bed, true).expect("compute_depth self");
    assert!(depth.subject.is_none(), "self depth reports single genome");
    assert_eq!(depth.query.total_genes, 370);
    assert_eq!(depth.query.depth_counts.values().sum::<usize>(), 370);
    assert_eq!(
        depth.query.depth_counts,
        BTreeMap::from([(0, 322), (1, 44), (2, 4)])
    );
    assert_eq!(depth.query.peak_depth, 1);
    // Spot-check overlapping self region [10, 14) (depth 2), excluded endpoint 14 (depth 1),
    // and subject-only S1g320 (depth 1) / S1g350 (depth 1).
    assert_eq!(depth.query.per_gene_depths[10], 2);
    assert_eq!(depth.query.per_gene_depths[13], 2);
    assert_eq!(depth.query.per_gene_depths[14], 1);
    assert_eq!(depth.query.per_gene_depths[320], 1);
    assert_eq!(depth.query.per_gene_depths[324], 0);
    assert_eq!(depth.query.per_gene_depths[350], 1);
    assert_eq!(depth.query.per_gene_depths[0], 0);
}

#[test]
fn depth_exact_0_9_peak_boundary_and_empty_blocks() {
    let lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tG{i:02}", i * 100, i * 100 + 50))
        .collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let bed = bed_from_lines(&refs);

    // 1) Empty blocks -> all 10 genes at depth 0, peak 0.
    let d_empty = compute_depth(&[], &bed, &bed, false).expect("empty depth");
    assert_eq!(d_empty.query.depth_counts, BTreeMap::from([(0, 10)]));
    assert_eq!(d_empty.query.peak_depth, 0);

    // 2) Half-open [0, 1) covers 1 gene at depth 1, 9 genes at depth 0 -> exact 9/10 == 0.9 -> peak 0.
    let two_gene_block = SyntenyBlock::new(vec![
        Anchor {
            query: "G00".to_string(),
            subject: "G00".to_string(),
            score: AnchorScore::scanned(100),
        },
        Anchor {
            query: "G01".to_string(),
            subject: "G01".to_string(),
            score: AnchorScore::scanned(100),
        },
    ]);
    let d_peak0 =
        compute_depth(std::slice::from_ref(&two_gene_block), &bed, &bed, false).expect("peak0");
    assert_eq!(d_peak0.query.depth_counts, BTreeMap::from([(0, 9), (1, 1)]));
    assert_eq!(d_peak0.query.peak_depth, 0);

    // 3) [0, 1) + [0, 2) -> 8 at depth 0, 1 at depth 1 (cum=9/10 == 0.9 exact), 1 at depth 2 -> peak 1.
    let three_gene_block = SyntenyBlock::new(vec![
        Anchor {
            query: "G00".to_string(),
            subject: "G00".to_string(),
            score: AnchorScore::scanned(100),
        },
        Anchor {
            query: "G02".to_string(),
            subject: "G02".to_string(),
            score: AnchorScore::scanned(100),
        },
    ]);
    let d_peak1 =
        compute_depth(&[two_gene_block, three_gene_block], &bed, &bed, false).expect("peak1");
    assert_eq!(
        d_peak1.query.depth_counts,
        BTreeMap::from([(0, 8), (1, 1), (2, 1)])
    );
    assert_eq!(d_peak1.query.peak_depth, 1);
}

#[test]
fn summary_computes_raw_and_nr_stats_accurately() {
    let fx = fixtures_dir().join("cross_small/A.B.anchors");
    let report = summarize_anchors_file(&fx).expect("summarize cross_small");
    assert_eq!(report.block_count, 4);
    assert_eq!(report.anchor_count, 24);
    assert_eq!(report.raw_sizes.count, 4);
    assert_eq!(report.raw_sizes.sum, 24);
    assert_eq!(report.raw_sizes.min, 5);
    assert_eq!(report.raw_sizes.max, 8);
    assert!((report.raw_sizes.mean - 6.0).abs() < 1e-12);
    assert!((report.raw_sizes.median - 5.5).abs() < 1e-12);
    assert!((report.raw_sizes.sd - 1.5_f64.sqrt()).abs() < 1e-12);
    assert_eq!(report.nr_sizes.sum, 24);

    // Block with duplicated genes on one side distinguishes raw vs NR stats.
    let mk = |pairs: &[(&str, &str)]| {
        SyntenyBlock::new(
            pairs
                .iter()
                .map(|&(q, s)| Anchor {
                    query: q.to_string(),
                    subject: s.to_string(),
                    score: AnchorScore::scanned(100),
                })
                .collect(),
        )
    };
    let blocks = vec![
        // raw=5, unique q=3, unique s=4 -> nr=3
        mk(&[
            ("Q1", "S1"),
            ("Q1", "S2"),
            ("Q2", "S3"),
            ("Q2", "S4"),
            ("Q3", "S4"),
        ]),
        // raw=3, unique q=3, unique s=3 -> nr=3
        mk(&[("Q4", "S5"), ("Q5", "S6"), ("Q6", "S7")]),
        // raw=7, unique q=5, unique s=4 -> nr=4
        mk(&[
            ("Qa", "Sa"),
            ("Qb", "Sb"),
            ("Qc", "Sc"),
            ("Qd", "Sd"),
            ("Qe", "Sd"),
            ("Qe", "Sc"),
            ("Qd", "Sb"),
        ]),
    ];

    let r = summarize_blocks(&blocks);
    assert_eq!(r.block_count, 3);
    assert_eq!(r.anchor_count, 15);
    assert_eq!(r.raw_sizes.min, 3);
    assert_eq!(r.raw_sizes.max, 7);
    assert!((r.raw_sizes.mean - 5.0).abs() < 1e-12);
    assert!((r.raw_sizes.median - 5.0).abs() < 1e-12);
    assert!((r.raw_sizes.sd - (8.0_f64 / 3.0).sqrt()).abs() < 1e-12);

    assert_eq!(r.nr_sizes.min, 3);
    assert_eq!(r.nr_sizes.max, 4);
    assert_eq!(r.nr_sizes.sum, 10);
    assert!((r.nr_sizes.mean - 10.0 / 3.0).abs() < 1e-12);
    assert!((r.nr_sizes.median - 3.0).abs() < 1e-12);
    assert!((r.nr_sizes.sd - (2.0_f64 / 9.0).sqrt()).abs() < 1e-12);

    let formatted = format_summary_report(&r);
    assert!(formatted.contains("15 anchors in 3 blocks"));
    assert!(formatted.contains("Raw block sizes:"));
    assert!(formatted.contains("NR block sizes:"));
}

#[test]
fn summary_handles_empty_zero_block_anchors_safely() {
    let empty_path = fixtures_dir().join("edge_cases/zero_anchors/A.B.anchors");
    let r = summarize_anchors_file(&empty_path).expect("summarize empty anchors");
    assert_eq!(r.block_count, 0);
    assert_eq!(r.anchor_count, 0);
    assert_eq!(r.raw_sizes.count, 0);
    assert_eq!(r.raw_sizes.min, 0);
    assert_eq!(r.raw_sizes.max, 0);
    assert_eq!(r.raw_sizes.sum, 0);
    assert_eq!(r.raw_sizes.mean, 0.0);
    assert_eq!(r.raw_sizes.sd, 0.0);
    assert_eq!(r.raw_sizes.median, 0.0);
    assert_eq!(r.nr_sizes, r.raw_sizes);

    let formatted = format_summary_report(&r);
    assert!(formatted.contains("0 anchors in 0 blocks"));
}

#[test]
fn cli_simple_nested_and_flat_aliases_canonical_jcvi_compat_and_noheader() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );
    let golden_cross =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.simple")).expect("read golden");

    // 1) Nested `synteny simple` with --jcvi-compat matches golden A.B.simple byte-for-byte.
    let out = synten_cmd(dir.path())
        .args(["synteny", "simple", "A.B.anchors", "--jcvi-compat"])
        .output()
        .expect("run synteny simple");
    assert!(
        out.status.success(),
        "synteny simple failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.simple")).expect("read A.B.simple"),
        golden_cross
    );

    // 2) Flat alias `simple` canonical default writes fixed header to --out-dir.
    let out_dir = dir.path().join("canon");
    let out = synten_cmd(dir.path())
        .args(["simple", "A.B.anchors", "--out-dir"])
        .arg(&out_dir)
        .output()
        .expect("run flat simple");
    assert!(
        out.status.success(),
        "flat simple failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let canon = fs::read_to_string(out_dir.join("A.B.simple")).expect("read canon simple");
    assert!(canon.starts_with("StartGeneA\tEndGeneA\tStartGeneB\tEndGeneB\tScore\tOrientation\n"));
    assert_eq!(canon.lines().count(), 5);

    // 3) Kebab/snake --no-header and --no_header aliases with explicit -o.
    for flag in ["--noheader", "--no-header", "--no_header"] {
        let out_path = dir
            .path()
            .join(format!("out_{}.simple", flag.trim_start_matches('-')));
        let out = synten_cmd(dir.path())
            .args(["simple", "A.B.anchors", flag, "-o"])
            .arg(&out_path)
            .output()
            .expect("run simple noheader");
        assert!(out.status.success(), "flag {flag} failed");
        let text = fs::read_to_string(&out_path).expect("read out_path");
        assert_eq!(text.lines().count(), 4);
        assert!(text.starts_with("A1g01\tA1g17\t"));
    }

    // 4) Self comparison S.S.simple byte-exact under --jcvi-compat.
    let self_dir = TempDir::new().expect("self tempdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.anchors"], self_dir.path());
    let golden_self =
        fs::read_to_string(fixtures_dir().join("self_small/S.S.simple")).expect("read S.S.simple");
    let out = synten_cmd(self_dir.path())
        .args(["synteny", "simple", "S.S.anchors", "--jcvi-compat"])
        .output()
        .expect("run self simple");
    assert!(
        out.status.success(),
        "self simple failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(self_dir.path().join("S.S.simple")).expect("read S.S.simple"),
        golden_self
    );
}

#[test]
fn cli_screen_nested_and_flat_aliases_filters_simple_and_validation() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors", "A.B.1x1"],
        dir.path(),
    );
    let expected_1x1 =
        fs::read_to_string(fixtures_dir().join("cross_small/A.B.1x1.anchors")).expect("golden");

    // 1) Nested `synteny screen --ids A.B.1x1 --simple`.
    let out = synten_cmd(dir.path())
        .args([
            "synteny",
            "screen",
            "A.B.anchors",
            "screened.anchors",
            "--ids",
            "A.B.1x1",
            "--simple",
        ])
        .output()
        .expect("run synteny screen");
    assert!(
        out.status.success(),
        "synteny screen failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("screened.anchors")).expect("read screened"),
        expected_1x1
    );
    let companion_simple =
        fs::read_to_string(dir.path().join("screened.simple")).expect("read screened.simple");
    assert_eq!(companion_simple.lines().count(), 3);
    assert!(!companion_simple.starts_with("StartGeneA"));

    // 1b) Nested `synteny screen --simple` on a `.anchors.new` target emits `.anchors.simple`
    // (matching JCVI `newanchorfile.rsplit(".", 1)[0] + ".simple"`).
    let out_new = synten_cmd(dir.path())
        .args([
            "synteny",
            "screen",
            "A.B.anchors",
            "A.B.anchors.new",
            "--ids",
            "A.B.1x1",
            "--simple",
        ])
        .output()
        .expect("run synteny screen .new");
    assert!(
        out_new.status.success(),
        "synteny screen .new failed: {}",
        String::from_utf8_lossy(&out_new.stderr)
    );
    assert!(
        dir.path().join("A.B.anchors.simple").is_file(),
        "expected A.B.anchors.simple alongside A.B.anchors.new"
    );
    assert!(
        !dir.path().join("A.B.anchors.new.simple").exists(),
        "must not emit A.B.anchors.new.simple"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors.simple")).expect("read .anchors.simple"),
        companion_simple
    );
    assert_eq!(
        default_simple_path("dir.v1/A.B.anchors.new.zst", None),
        std::path::PathBuf::from("dir.v1/A.B.anchors.simple")
    );
    assert_eq!(
        default_simple_path("dir.v1/noext", None),
        std::path::PathBuf::from("dir.v1/noext.simple")
    );

    // 2) Flat alias `screen` with --seqids, --seqpairs, --min-size, --min_span.
    let out = synten_cmd(dir.path())
        .args([
            "screen",
            "A.B.anchors",
            "filtered.anchors",
            "--seqids",
            "Chr1,Chr2",
            "--seqpairs",
            "Chr1:Chr2",
            "--min-size",
            "6",
            "--min_span",
            "17",
        ])
        .output()
        .expect("run flat screen");
    assert!(
        out.status.success(),
        "flat screen failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let blocks = read_anchors(dir.path().join("filtered.anchors")).expect("read filtered");
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].anchors[0].subject, "B2g01");

    // 3) Invalid --seqpairs format exits with code 2.
    let bad = synten_cmd(dir.path())
        .args([
            "screen",
            "A.B.anchors",
            "bad.anchors",
            "--seqpairs",
            "Chr1_no_colon",
        ])
        .output()
        .expect("run bad seqpairs");
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn cli_depth_nested_and_flat_aliases_cross_self_and_depthfile() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );

    // 1) Nested `synteny depth` with --depthfile.
    let out = synten_cmd(dir.path())
        .args(["synteny", "depth", "A.B.anchors", "--depthfile", "A.depth"])
        .output()
        .expect("run synteny depth");
    assert!(
        out.status.success(),
        "synteny depth failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Genome A (41 genes):"));
    assert!(stdout.contains("Genome B (51 genes):"));
    assert!(stdout.contains("Estimated syntenic depth (0.9 cumulative): 2"));
    let depth_lines: Vec<String> = fs::read_to_string(dir.path().join("A.depth"))
        .expect("read A.depth")
        .lines()
        .map(str::to_string)
        .collect();
    // Cross-species --depthfile emits query (41) followed by subject (51), matching JCVI.
    assert_eq!(depth_lines.len(), 41 + 51);
    assert_eq!(depth_lines[0], "A1g01\t2");
    assert_eq!(depth_lines[41], "B1g01\t1");

    // Unspecified `--histogram` flag must be rejected with exit code 2.
    let out_hist = synten_cmd(dir.path())
        .args(["synteny", "depth", "A.B.anchors", "--histogram"])
        .output()
        .expect("run synteny depth --histogram");
    assert_eq!(out_hist.status.code(), Some(2));

    // 2) Flat alias `depth` on self_small auto-detects self and accepts --depth-file alias.
    let self_dir = TempDir::new().expect("self tempdir");
    copy_fixture_files("self_small", &["S.bed", "S.S.anchors"], self_dir.path());
    let out = synten_cmd(self_dir.path())
        .args(["depth", "S.S.anchors", "--depth-file", "S.depth"])
        .output()
        .expect("run self depth");
    assert!(
        out.status.success(),
        "self depth failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let self_stdout = String::from_utf8_lossy(&out.stdout);
    assert!(self_stdout.contains("Genome S (370 genes):"));
    assert!(self_stdout.contains("Estimated syntenic depth (0.9 cumulative): 1"));
    assert_eq!(
        fs::read_to_string(self_dir.path().join("S.depth"))
            .expect("read S.depth")
            .lines()
            .count(),
        370
    );
}

#[test]
fn cli_summary_nested_and_flat_aliases_work_without_beds_and_on_empty_anchors() {
    // Copy ONLY the .anchors file (no BEDs present) to verify summary requires no BEDs.
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.B.anchors"], dir.path());

    let out = synten_cmd(dir.path())
        .args(["synteny", "summary", "A.B.anchors"])
        .output()
        .expect("run synteny summary");
    assert!(
        out.status.success(),
        "synteny summary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("A total of 24 anchors in 4 blocks."));
    assert!(stdout.contains("Min=5 Max=8 N=4 Mean=6.00"));

    // Flat alias `summary` on 0-block empty anchors exits 0 cleanly.
    let empty_dir = TempDir::new().expect("empty tempdir");
    copy_fixture_files(
        "edge_cases/zero_anchors",
        &["A.B.anchors"],
        empty_dir.path(),
    );
    let out = synten_cmd(empty_dir.path())
        .args(["summary", "A.B.anchors"])
        .output()
        .expect("run flat summary empty");
    assert!(
        out.status.success(),
        "empty summary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let empty_stdout = String::from_utf8_lossy(&out.stdout);
    assert!(empty_stdout.contains("A total of 0 anchors in 0 blocks."));
}

#[test]
fn report_subcommands_transparently_read_zstd_compressed_anchors() {
    let fx = fixtures_dir().join("cross_small");
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());

    // Compress A.B.anchors to A.B.anchors.zst
    let raw_anchors = fs::read(fx.join("A.B.anchors")).expect("read A.B.anchors");
    let zst_path = dir.path().join("A.B.anchors.zst");
    let mut writer =
        synten::io::create_writer(&zst_path, synten::io::CompressionCodec::Zstd).expect("zst");
    std::io::Write::write_all(&mut writer, &raw_anchors).expect("write zst");
    writer.finish().expect("finish zst");

    // 1) summary reads .anchors.zst transparently
    let out = synten_cmd(dir.path())
        .args(["summary", "A.B.anchors.zst"])
        .output()
        .expect("run summary zst");
    assert!(
        out.status.success(),
        "summary zst failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("A total of 24 anchors in 4 blocks."));

    // 2) simple infers A.bed/B.bed and default output A.B.simple from A.B.anchors.zst
    let out = synten_cmd(dir.path())
        .args(["simple", "A.B.anchors.zst", "--jcvi-compat"])
        .output()
        .expect("run simple zst");
    assert!(
        out.status.success(),
        "simple zst failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected = fs::read_to_string(fx.join("A.B.simple")).expect("read golden");
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.simple")).expect("read A.B.simple"),
        expected
    );
}

#[test]
fn write_depth_file_rejects_mismatched_bed_and_depth_lengths() {
    let dir = TempDir::new().expect("tempdir");
    let bed = bed_from_lines(&["Chr1\t0\t100\tG1", "Chr1\t100\t200\tG2"]);
    let mismatched = synten::report::GenomeDepth {
        total_genes: 1,
        depth_counts: BTreeMap::from([(0, 1)]),
        peak_depth: 0,
        per_gene_depths: vec![0],
    };
    let out_path = dir.path().join("bad.depth");
    let err = write_depth_file(&out_path, &bed, &mismatched).expect_err("length mismatch");
    assert!(
        matches!(
            err,
            ReportError::DepthLengthMismatch {
                bed_len: 2,
                depth_len: 1
            }
        ),
        "unexpected error: {err:?}"
    );
    assert!(
        !out_path.exists(),
        "mismatched write_depth_file must not create output file"
    );

    // Subject length mismatch in write_depth_result must also fail before creating output file.
    let valid_q = synten::report::GenomeDepth {
        total_genes: 2,
        depth_counts: BTreeMap::from([(0, 2)]),
        peak_depth: 0,
        per_gene_depths: vec![0, 0],
    };
    let bad_result = synten::report::DepthResult {
        query: valid_q,
        subject: Some(mismatched),
    };
    let out_both = dir.path().join("bad_both.depth");
    let err_both = write_depth_result(&out_both, &bad_result, &bed, &bed)
        .expect_err("subject length mismatch");
    assert!(
        matches!(
            err_both,
            ReportError::DepthLengthMismatch {
                bed_len: 2,
                depth_len: 1
            }
        ),
        "unexpected error: {err_both:?}"
    );
    assert!(
        !out_both.exists(),
        "mismatched write_depth_result must not create output file"
    );
}

#[test]
fn cli_report_and_mcscan_defer_out_dir_creation_until_after_validation_and_only_when_writing() {
    let dir = TempDir::new().expect("tempdir");
    copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );

    // 1) depth without --depthfile writes nothing to disk and must not create --out-dir
    let depth_out_dir = dir.path().join("unused-depth-out");
    let out = synten_cmd(dir.path())
        .args(["--out-dir"])
        .arg(&depth_out_dir)
        .args(["depth", "A.B.anchors"])
        .output()
        .expect("run depth stdout-only");
    assert!(
        out.status.success(),
        "depth failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !depth_out_dir.exists(),
        "stdout-only depth must not create --out-dir"
    );

    // 2) simple / screen / mcscan with invalid or missing BED inputs must not create --out-dir
    let simple_out_dir = dir.path().join("failed-simple-out");
    let out = synten_cmd(dir.path())
        .args(["--out-dir"])
        .arg(&simple_out_dir)
        .args(["simple", "no_inferable_beds.anchors"])
        .output()
        .expect("run simple invalid beds");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        !simple_out_dir.exists(),
        "simple must not create --out-dir when BED resolution fails"
    );

    let screen_out_dir = dir.path().join("failed-screen-out");
    let out = synten_cmd(dir.path())
        .args(["--out-dir"])
        .arg(&screen_out_dir)
        .args(["screen", "no_inferable_beds.anchors", "out.anchors"])
        .output()
        .expect("run screen invalid beds");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        !screen_out_dir.exists(),
        "screen must not create --out-dir when BED resolution fails"
    );

    let mcscan_out_dir = dir.path().join("failed-mcscan-out");
    let out = synten_cmd(dir.path())
        .args(["--out-dir"])
        .arg(&mcscan_out_dir)
        .args(["mcscan", "missing.bed", "A.B.anchors"])
        .output()
        .expect("run mcscan missing bed");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        !mcscan_out_dir.exists(),
        "mcscan must not create --out-dir when BED loading fails"
    );
}
