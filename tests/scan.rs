mod common;

use std::fs;
use std::io::Write;

use common::{bed_from_lines, blast_reader, fixture_dir};
use synten::io::{AnchorScore, BedIndex, BedParseOptions, CompressionCodec, create_writer};
use synten::scan::{ScanConfig, ScanError, scan_filtered, scan_reader, scan_to_file};
use tempfile::tempdir;

#[test]
fn clusters_collinear_hits_at_exact_dist_and_min_size_boundaries() {
    // Query genes at ranks 0..=41 on Chr1, Subject genes at ranks 0..=61 on Chr1.
    let q_lines: Vec<String> = (0..=45)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..=70)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    // Exact del_x == 20 and del_y == 20 joins (0,0)-(20,20)-(21,21)-(22,22) -> 4 distinct q & s (kept).
    // (43,43) is del_x == 21 from (22,22) -> separate component of size 1 (dropped).
    let hits = [
        ("Aq00", "Bs00", 500.9),
        ("Aq20", "Bs20", 510.1),
        ("Aq21", "Bs21", 520.0),
        ("Aq22", "Bs22", 530.7),
        ("Aq43", "Bs43", 540.0),
    ];

    let result = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");

    assert_eq!(result.blocks.len(), 1);
    let anchors = &result.blocks[0].anchors;
    assert_eq!(anchors.len(), 4);
    assert_eq!(anchors[0].query, "Aq00");
    assert_eq!(anchors[0].subject, "Bs00");
    assert_eq!(anchors[0].score, AnchorScore::scanned(500));
    assert_eq!(anchors[1].query, "Aq20");
    assert_eq!(anchors[1].score, AnchorScore::scanned(510));
    assert_eq!(anchors[3].query, "Aq22");
    assert_eq!(anchors[3].score, AnchorScore::scanned(530));
}

#[test]
fn drops_component_when_min_unique_q_or_s_is_below_min_size() {
    let q_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    // 4 points, 4 distinct queries, but only 3 distinct subjects -> min(4, 3) = 3 < 4 -> dropped.
    let hits = [
        ("Aq00", "Bs00", 500.0),
        ("Aq01", "Bs01", 510.0),
        ("Aq02", "Bs02", 520.0),
        ("Aq03", "Bs02", 530.0),
    ];

    let result = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("canonical scan succeeds on 0 anchors");
    assert!(result.blocks.is_empty());
}

#[test]
fn clusters_inverted_and_crossing_local_hits_in_sorted_rank_order() {
    let q_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..20)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    // Inverted + locally crossing hits supplied out of order:
    // (0,10), (1,12), (2,9), (3,11), (4,7) — non-monotonic in s, all within dist=20.
    let hits = [
        ("Aq04", "Bs07", 540.0),
        ("Aq02", "Bs09", 520.0),
        ("Aq00", "Bs10", 500.0),
        ("Aq03", "Bs11", 530.0),
        ("Aq01", "Bs12", 510.0),
    ];

    let result = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");

    assert_eq!(result.blocks.len(), 1);
    let pairs: Vec<(&str, &str, i64)> = result.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str(), a.score.value))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("Aq00", "Bs10", 500),
            ("Aq01", "Bs12", 510),
            ("Aq02", "Bs09", 520),
            ("Aq03", "Bs11", 530),
            ("Aq04", "Bs07", 540),
        ]
    );
}

#[test]
fn deduplicates_pairs_keeping_first_and_tracks_unmatched_ids() {
    let q_lines: Vec<String> = (0..6)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..6)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let hits = [
        ("Aq00", "Bs00", 500.0),
        ("Aq00", "Bs00", 999.0), // duplicate: ignored
        ("MISSING_Q", "Bs01", 600.0),
        ("Aq01", "MISSING_S", 600.0),
        ("Aq01", "Bs01", 510.0),
        ("Aq02", "Bs02", 520.0),
        ("Aq03", "Bs03", 530.0),
    ];

    let result = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");

    assert_eq!(result.blocks.len(), 1);
    assert_eq!(result.blocks[0].anchors[0].score, AnchorScore::scanned(500));
    assert_eq!(result.stats.total_hits_read, 7);
    assert_eq!(result.stats.duplicate_pairs_dropped, 1);
    assert_eq!(result.stats.unmatched_hits_dropped, 2);
    assert_eq!(result.stats.retained_hits, 4);
}

#[test]
fn orders_chr_pairs_lexicographically_and_components_by_grouper_first_join() {
    // Chr1, Chr2, Chr10: lexicographic chr-pair order places ("Chr10","Chr10") before ("Chr2","Chr2").
    // Within ("Chr1","Chr1"):
    //   Component A starts at (0, 100) and joins at i=2 with (1, 101) — FIRST join!
    //   Component B starts at (0, 0) (earlier in sorted points!) and joins at i=3 with (2, 2) — SECOND join!
    let mut q_lines = Vec::new();
    let mut s_lines = Vec::new();
    for i in 0..10 {
        q_lines.push(format!(
            "Chr1\t{}\t{}\tA1g{i:02}\t0\t+",
            i * 100,
            i * 100 + 50
        ));
    }
    for i in 0..110 {
        s_lines.push(format!(
            "Chr1\t{}\t{}\tB1g{i:03}\t0\t+",
            i * 100,
            i * 100 + 50
        ));
    }
    for chr in ["Chr2", "Chr10"] {
        for i in 0..4 {
            q_lines.push(format!(
                "{chr}\t{}\t{}\tA_{chr}_{i}\t0\t+",
                i * 100,
                i * 100 + 50
            ));
            s_lines.push(format!(
                "{chr}\t{}\t{}\tB_{chr}_{i}\t0\t+",
                i * 100,
                i * 100 + 50
            ));
        }
    }
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let hits = [
        // Chr1 component B (starts at (0,0), second point at (2,2))
        ("A1g00", "B1g000", 400.0),
        ("A1g02", "B1g002", 400.0),
        ("A1g04", "B1g004", 400.0),
        ("A1g06", "B1g006", 400.0),
        // Chr1 component A (starts at (0,100), second point at (1,101) -> joins FIRST)
        ("A1g00", "B1g100", 500.0),
        ("A1g01", "B1g101", 500.0),
        ("A1g02", "B1g102", 500.0),
        ("A1g03", "B1g103", 500.0),
        // Chr2 block
        ("A_Chr2_0", "B_Chr2_0", 600.0),
        ("A_Chr2_1", "B_Chr2_1", 600.0),
        ("A_Chr2_2", "B_Chr2_2", 600.0),
        ("A_Chr2_3", "B_Chr2_3", 600.0),
        // Chr10 block
        ("A_Chr10_0", "B_Chr10_0", 700.0),
        ("A_Chr10_1", "B_Chr10_1", 700.0),
        ("A_Chr10_2", "B_Chr10_2", 700.0),
        ("A_Chr10_3", "B_Chr10_3", 700.0),
    ];

    let result = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");

    assert_eq!(result.blocks.len(), 4);
    assert_eq!(result.blocks[0].anchors[0].subject, "B1g100");
    assert_eq!(result.blocks[1].anchors[0].subject, "B1g000");
    assert_eq!(result.blocks[2].anchors[0].query, "A_Chr10_0");
    assert_eq!(result.blocks[3].anchors[0].query, "A_Chr2_0");
}

#[test]
fn self_comparison_enforces_fold_diag40_and_intrabound_300_boundaries() {
    let lines: Vec<String> = (0..360)
        .map(|i| format!("Chr1\t{}\t{}\tS1g{i:03}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let bed = bed_from_lines(&lines.iter().map(String::as_str).collect::<Vec<_>>());

    let hits = [
        // Self-hit (qi == si) must be dropped.
        ("S1g000", "S1g000", 900.0),
        // Exact intrabound == 300 block, with one reversed hit (qi > si) folded + mirrored dup ignored.
        ("S1g300", "S1g000", 500.0), // folds to (0, 300)
        ("S1g000", "S1g300", 999.0), // duplicate after folding -> dropped
        ("S1g001", "S1g301", 501.0),
        ("S1g002", "S1g302", 502.0),
        ("S1g003", "S1g303", 503.0),
        // intrabound == 299 block: skipped under intrabound=300, kept under intrabound=0.
        ("S1g050", "S1g349", 500.0),
        ("S1g051", "S1g350", 500.0),
        ("S1g052", "S1g351", 500.0),
        ("S1g053", "S1g352", 500.0),
        // Exact same-chr diagonal si - qi == 40 kept (when intrabound=0), while si - qi == 39 dropped.
        ("S1g000", "S1g040", 450.0), // 40 - 0 = 40 (kept)
        ("S1g001", "S1g040", 450.0), // 40 - 1 = 39 (dropped)
        ("S1g002", "S1g042", 450.0), // 42 - 2 = 40 (kept)
        ("S1g004", "S1g044", 450.0), // 44 - 4 = 40 (kept)
        ("S1g006", "S1g046", 450.0), // 46 - 6 = 40 (kept)
    ];

    let cfg_default = ScanConfig {
        is_self: true,
        ..ScanConfig::default()
    };
    let res_default =
        scan_reader(blast_reader(&hits), &bed, &bed, &cfg_default).expect("self scan succeeds");
    assert_eq!(res_default.blocks.len(), 1);
    assert_eq!(res_default.blocks[0].anchors[0].query, "S1g000");
    assert_eq!(res_default.blocks[0].anchors[0].subject, "S1g300");
    assert_eq!(
        res_default.blocks[0].anchors[0].score,
        AnchorScore::scanned(500)
    );
    assert_eq!(res_default.stats.self_same_gene_dropped, 1);
    assert_eq!(res_default.stats.self_near_diag_dropped, 1);
    assert_eq!(res_default.stats.duplicate_pairs_dropped, 1);

    let cfg_no_intrabound = ScanConfig {
        is_self: true,
        intrabound: 0,
        ..ScanConfig::default()
    };
    let res_diag40 = scan_reader(blast_reader(&hits), &bed, &bed, &cfg_no_intrabound)
        .expect("self scan with intrabound=0 succeeds");
    assert_eq!(res_diag40.blocks.len(), 3);
    // Block 1 (second in Grouper order) is the diag40 block without S1g001/S1g040 (si - qi == 39).
    let diag40_queries: Vec<&str> = res_diag40.blocks[1]
        .anchors
        .iter()
        .map(|a| a.query.as_str())
        .collect();
    assert_eq!(diag40_queries, vec!["S1g000", "S1g002", "S1g004", "S1g006"]);
}

#[test]
fn self_comparison_diag40_only_applies_to_same_chromosome_hits() {
    // Chr1 has 20 genes (ranks 0..20); Chr2 has 20 genes (ranks 20..40).
    // Cross-chr hits (15, 20), (16, 21), (17, 22), (18, 23) have si - qi == 5 < 40,
    // which must NOT be dropped by the same-chr diag40 filter (kept when intrabound=0).
    let mut lines = Vec::new();
    for i in 0..20 {
        lines.push(format!(
            "Chr1\t{}\t{}\tS1g{i:02}\t0\t+",
            i * 100,
            i * 100 + 50
        ));
    }
    for i in 0..20 {
        lines.push(format!(
            "Chr2\t{}\t{}\tS2g{i:02}\t0\t+",
            i * 100,
            i * 100 + 50
        ));
    }
    let bed = bed_from_lines(&lines.iter().map(String::as_str).collect::<Vec<_>>());
    let hits = [
        ("S1g15", "S2g00", 500.0),
        ("S1g16", "S2g01", 510.0),
        ("S1g17", "S2g02", 520.0),
        ("S1g18", "S2g03", 530.0),
    ];

    let cfg = ScanConfig {
        is_self: true,
        intrabound: 0,
        ..ScanConfig::default()
    };
    let res = scan_reader(blast_reader(&hits), &bed, &bed, &cfg).expect("scan succeeds");
    assert_eq!(res.blocks.len(), 1);
    assert_eq!(res.stats.self_near_diag_dropped, 0);
}

#[test]
fn self_comparison_uses_qbed_rank_space_even_when_sbed_is_smaller_and_distinct() {
    let q_lines: Vec<String> = (0..320)
        .map(|i| format!("Chr1\t{}\t{}\tS1g{i:03}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    // Distinct and much smaller sbed: would panic on out-of-bounds rank or corrupt gene IDs
    // if `scan_reader` did not bind `sbed = qbed` when `is_self` is true.
    let smaller_distinct_sbed =
        bed_from_lines(&["ChrX\t0\t100\tOther0\t0\t+", "ChrX\t200\t300\tOther1\t0\t+"]);

    let hits = [
        ("S1g300", "S1g000", 500.0), // reversed -> folded to (0, 300)
        ("S1g001", "S1g301", 501.0),
        ("S1g002", "S1g302", 502.0),
        ("S1g003", "S1g303", 503.0),
    ];

    let cfg = ScanConfig {
        is_self: true,
        ..ScanConfig::default()
    };
    let res = scan_reader(blast_reader(&hits), &qbed, &smaller_distinct_sbed, &cfg)
        .expect("self scan must use qbed rank space without panicking");

    assert_eq!(res.blocks.len(), 1);
    let pairs: Vec<(&str, &str)> = res.blocks[0]
        .anchors
        .iter()
        .map(|a| (a.query.as_str(), a.subject.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("S1g000", "S1g300"),
            ("S1g001", "S1g301"),
            ("S1g002", "S1g302"),
            ("S1g003", "S1g303"),
        ]
    );
}

#[test]
fn zero_anchor_canonical_vs_jcvi_compat_and_ignore_flag() {
    let q_lines: Vec<String> = (0..5)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..5)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    // Only 3 hits (< default min_size = 4) -> 0 blocks.
    let hits = [
        ("Aq00", "Bs00", 500.0),
        ("Aq01", "Bs01", 510.0),
        ("Aq02", "Bs02", 520.0),
    ];

    // 1. Canonical reader: Ok(empty)
    let res = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("canonical succeeds on 0 anchors");
    assert!(res.blocks.is_empty());

    // 2. jcvi_compat reader without ignore_zero_anchor: Err(ZeroAnchors)
    let compat_cfg = ScanConfig {
        jcvi_compat: true,
        ..ScanConfig::default()
    };
    let err = scan_reader(blast_reader(&hits), &qbed, &sbed, &compat_cfg)
        .expect_err("jcvi_compat must fail on 0 anchors");
    assert!(matches!(err, ScanError::ZeroAnchors));

    // 3. jcvi_compat + ignore_zero_anchor reader: Ok(empty)
    let compat_ignore_cfg = ScanConfig {
        jcvi_compat: true,
        ignore_zero_anchor: true,
        ..ScanConfig::default()
    };
    let res = scan_reader(blast_reader(&hits), &qbed, &sbed, &compat_ignore_cfg)
        .expect("jcvi_compat + ignore_zero_anchor succeeds");
    assert!(res.blocks.is_empty());

    // 4. File output: writes 0-byte .anchors in ALL modes, returns Err only in jcvi_compat without ignore.
    let dir = tempdir().expect("tempdir");
    let filtered_path = dir.path().join("A.B.last.filtered");
    let mut filtered_text = String::new();
    for (q, s, score) in hits {
        filtered_text.push_str(&format!(
            "{q}\t{s}\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-50\t{score}\n"
        ));
    }
    fs::write(&filtered_path, filtered_text).expect("write filtered");

    let canonical_out = dir.path().join("canonical.anchors");
    let res = scan_to_file(
        &filtered_path,
        &canonical_out,
        &qbed,
        &sbed,
        &ScanConfig::default(),
    )
    .expect("canonical scan_to_file succeeds");
    assert!(res.blocks.is_empty());
    assert_eq!(fs::read(&canonical_out).expect("read canonical"), b"");

    let compat_out = dir.path().join("compat.anchors");
    let err = scan_to_file(&filtered_path, &compat_out, &qbed, &sbed, &compat_cfg)
        .expect_err("compat scan_to_file returns ZeroAnchors");
    assert!(matches!(err, ScanError::ZeroAnchors));
    assert_eq!(
        fs::read(&compat_out).expect("compat still writes empty .anchors"),
        b""
    );

    let compat_ignore_out = dir.path().join("compat_ignore.anchors");
    let res = scan_to_file(
        &filtered_path,
        &compat_ignore_out,
        &qbed,
        &sbed,
        &compat_ignore_cfg,
    )
    .expect("compat_ignore scan_to_file succeeds");
    assert!(res.blocks.is_empty());
    assert_eq!(
        fs::read(&compat_ignore_out).expect("read compat_ignore"),
        b""
    );
}

#[test]
fn scan_filtered_supports_transparent_zstd_and_gzip_inputs() {
    let dir = tempdir().expect("tempdir");
    let fixtures = fixture_dir("cross_small");
    let qbed = BedIndex::from_path(fixtures.join("A.bed"), BedParseOptions::default())
        .expect("load A.bed");
    let sbed = BedIndex::from_path(fixtures.join("B.bed"), BedParseOptions::default())
        .expect("load B.bed");
    let raw_filtered = fs::read(fixtures.join("A.B.last.filtered")).expect("read filtered");

    let zst_path = dir.path().join("A.B.last.filtered.zst");
    let mut zst_w = create_writer(&zst_path, CompressionCodec::Zstd).expect("zst writer");
    zst_w.write_all(&raw_filtered).expect("write zst");
    zst_w.finish().expect("finish zst");

    let gz_path = dir.path().join("A.B.last.filtered.gz");
    let mut gz_w = create_writer(&gz_path, CompressionCodec::Gzip).expect("gz writer");
    gz_w.write_all(&raw_filtered).expect("write gz");
    gz_w.finish().expect("finish gz");

    let plain = scan_filtered(
        fixtures.join("A.B.last.filtered"),
        &qbed,
        &sbed,
        &ScanConfig::default(),
    )
    .expect("scan plain");
    let from_zst =
        scan_filtered(&zst_path, &qbed, &sbed, &ScanConfig::default()).expect("scan zst");
    let from_gz = scan_filtered(&gz_path, &qbed, &sbed, &ScanConfig::default()).expect("scan gz");

    assert_eq!(from_zst.blocks, plain.blocks);
    assert_eq!(from_gz.blocks, plain.blocks);
}

#[test]
fn del_y_exceeding_dist_continues_instead_of_breaking_inner_scan() {
    // Points sorted by (qi, si):
    //   0: (0, 0)
    //   1: (1, 50)  <- del_y > 20 from (2, 20), must NOT break before checking (0, 0)!
    //   2: (2, 20)  <- del_x = 2 <= 20, del_y = 20 == dist from (0, 0) -> joins!
    //   3: (3, 21)
    //   4: (4, 22)
    //   5: (5, 43)  <- del_y = 21 == dist + 1 from (4, 22) -> NOT joined!
    let q_lines: Vec<String> = (0..10)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..60)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let hits = [
        ("Aq00", "Bs00", 500.0),
        ("Aq01", "Bs50", 500.0),
        ("Aq02", "Bs20", 500.0),
        ("Aq03", "Bs21", 500.0),
        ("Aq04", "Bs22", 500.0),
        ("Aq05", "Bs43", 500.0),
    ];

    let res = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");
    assert_eq!(res.blocks.len(), 1);
    let qs: Vec<&str> = res.blocks[0]
        .anchors
        .iter()
        .map(|a| a.query.as_str())
        .collect();
    assert_eq!(qs, vec!["Aq00", "Aq02", "Aq03", "Aq04"]);
}

#[test]
fn merging_components_preserves_grouper_earliest_insertion_order() {
    // Component A joins first at (0,0)-(1,1), component B joins second at (2,100)-(3,101),
    // then component C at (20,20)-(21,21) bridges into A via (20,20) <-> (1,1) (del_x=19, del_y=19).
    // Merged AC must still be emitted BEFORE B (earliest Grouper insertion timestamp wins).
    let q_lines: Vec<String> = (0..30)
        .map(|i| format!("Chr1\t{}\t{}\tAq{i:02}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let s_lines: Vec<String> = (0..120)
        .map(|i| format!("Chr1\t{}\t{}\tBs{i:03}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let qbed = bed_from_lines(&q_lines.iter().map(String::as_str).collect::<Vec<_>>());
    let sbed = bed_from_lines(&s_lines.iter().map(String::as_str).collect::<Vec<_>>());

    let hits = [
        // Component A (joins at i=1)
        ("Aq00", "Bs000", 500.0),
        ("Aq01", "Bs001", 500.0),
        // Component B (joins at i=3)
        ("Aq02", "Bs100", 600.0),
        ("Aq03", "Bs101", 600.0),
        ("Aq04", "Bs102", 600.0),
        ("Aq05", "Bs103", 600.0),
        // Points bridging back to A (within dist=20 of (1,1))
        ("Aq20", "Bs020", 500.0),
        ("Aq21", "Bs021", 500.0),
    ];

    let res = scan_reader(blast_reader(&hits), &qbed, &sbed, &ScanConfig::default())
        .expect("scan succeeds");
    assert_eq!(res.blocks.len(), 2);
    assert_eq!(res.blocks[0].anchors[0].query, "Aq00");
    assert_eq!(res.blocks[0].anchors.len(), 4);
    assert_eq!(res.blocks[1].anchors[0].query, "Aq02");
    assert_eq!(res.blocks[1].anchors.len(), 4);
}

#[test]
fn self_comparison_intrabound_rejects_edge_when_either_endpoint_is_below_bound() {
    let lines: Vec<String> = (0..320)
        .map(|i| format!("Chr1\t{}\t{}\tS1g{i:03}\t0\t+", i * 1000, i * 1000 + 500))
        .collect();
    let bed = bed_from_lines(&lines.iter().map(String::as_str).collect::<Vec<_>>());

    // 3 points have |qi - si| == 300, 1 neighbor has |qj - sj| == 299 ->
    // min(300, 299) = 299 < 300, so the 4th point cannot join, leaving size 3 < 4 -> 0 blocks.
    let hits = [
        ("S1g000", "S1g299", 500.0), // |0 - 299| = 299
        ("S1g001", "S1g301", 500.0), // |1 - 301| = 300
        ("S1g002", "S1g302", 500.0), // |2 - 302| = 300
        ("S1g003", "S1g303", 500.0), // |3 - 303| = 300
    ];

    let cfg = ScanConfig {
        is_self: true,
        intrabound: 300,
        ..ScanConfig::default()
    };
    let res = scan_reader(blast_reader(&hits), &bed, &bed, &cfg).expect("scan succeeds");
    assert!(res.blocks.is_empty());
}

fn assert_golden_scan_parity(
    rel_dir: &str,
    qbed_name: &str,
    sbed_name: &str,
    filtered_name: &str,
    expected_anchors_name: &str,
    config: &ScanConfig,
) {
    let dir = fixture_dir(rel_dir);
    let qbed =
        BedIndex::from_path(dir.join(qbed_name), BedParseOptions::default()).expect("load qbed");
    let sbed =
        BedIndex::from_path(dir.join(sbed_name), BedParseOptions::default()).expect("load sbed");
    let out_dir = tempdir().expect("tempdir");
    let out_anchors = out_dir.path().join("actual.anchors");

    scan_to_file(dir.join(filtered_name), &out_anchors, &qbed, &sbed, config)
        .expect("golden scan should succeed");

    let actual = fs::read_to_string(&out_anchors).expect("read actual anchors");
    let expected =
        fs::read_to_string(dir.join(expected_anchors_name)).expect("read expected anchors");
    assert_eq!(
        actual, expected,
        "byte-exact parity mismatch for {rel_dir}/{expected_anchors_name}"
    );
}

#[test]
fn golden_parity_cross_small_anchors() {
    assert_golden_scan_parity(
        "cross_small",
        "A.bed",
        "B.bed",
        "A.B.last.filtered",
        "A.B.anchors",
        &ScanConfig::default(),
    );
}

#[test]
fn golden_parity_self_small_anchors() {
    assert_golden_scan_parity(
        "self_small",
        "S.bed",
        "S.bed",
        "S.S.last.P98L0.inverse.filtered",
        "S.S.anchors",
        &ScanConfig {
            is_self: true,
            ..ScanConfig::default()
        },
    );
}

#[test]
fn golden_parity_edge_boundary_self_scan_intrabound_and_diag40() {
    assert_golden_scan_parity(
        "edge_cases/boundary_self_scan",
        "S.bed",
        "S.bed",
        "S.S.last.filtered",
        "S.S.anchors",
        &ScanConfig {
            is_self: true,
            intrabound: 300,
            ..ScanConfig::default()
        },
    );

    assert_golden_scan_parity(
        "edge_cases/boundary_self_scan",
        "S.bed",
        "S.bed",
        "S.S.last.filtered",
        "S.S.anchors.diag40",
        &ScanConfig {
            is_self: true,
            intrabound: 0,
            ..ScanConfig::default()
        },
    );
}

#[test]
fn golden_parity_edge_repeated_hsps_anchors() {
    assert_golden_scan_parity(
        "edge_cases/repeated_hsps",
        "A.bed",
        "B.bed",
        "A.B.last.filtered",
        "A.B.anchors",
        &ScanConfig::default(),
    );
}

#[test]
fn golden_parity_edge_zero_anchors() {
    let dir = fixture_dir("edge_cases/zero_anchors");
    let qbed = BedIndex::from_path(dir.join("A.bed"), BedParseOptions::default()).expect("qbed");
    let sbed = BedIndex::from_path(dir.join("B.bed"), BedParseOptions::default()).expect("sbed");
    let expected = fs::read_to_string(dir.join("A.B.anchors")).expect("expected empty anchors");
    assert!(expected.is_empty());

    let out_dir = tempdir().expect("tempdir");

    // Canonical mode succeeds and matches empty golden file byte-for-byte.
    let canonical_out = out_dir.path().join("canonical.anchors");
    let res = scan_to_file(
        dir.join("A.B.last.filtered"),
        &canonical_out,
        &qbed,
        &sbed,
        &ScanConfig::default(),
    )
    .expect("canonical zero-anchor scan succeeds");
    assert_eq!(res.stats.block_count, 0);
    assert_eq!(res.stats.anchor_count, 0);
    assert_eq!(fs::read_to_string(&canonical_out).expect("read"), expected);

    // --jcvi-compat writes empty golden file and returns ZeroAnchors.
    let compat_out = out_dir.path().join("compat.anchors");
    let err = scan_to_file(
        dir.join("A.B.last.filtered"),
        &compat_out,
        &qbed,
        &sbed,
        &ScanConfig {
            jcvi_compat: true,
            ..ScanConfig::default()
        },
    )
    .expect_err("jcvi_compat returns ZeroAnchors");
    assert!(matches!(err, ScanError::ZeroAnchors));
    assert_eq!(fs::read_to_string(&compat_out).expect("read"), expected);
}
