//! Offline integrity tests for pinned JCVI golden fixtures under `tests/fixtures/`.
//!
//! Runs with zero Python or LAST binaries installed so every M0–M3 ticket can
//! rely on clean, self-contained fixtures.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn read_non_empty(path: &Path) -> String {
    assert!(path.exists(), "missing fixture file: {}", path.display());
    let content = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    assert!(
        !content.trim().is_empty(),
        "expected non-empty fixture file: {}",
        path.display()
    );
    content
}

fn assert_bed_valid(path: &Path) {
    let content = read_non_empty(path);
    let mut rows = 0usize;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert!(
            cols.len() >= 4,
            "{}:{}: BED row has < 4 columns: {line}",
            path.display(),
            idx + 1
        );
        assert!(
            !cols[0].is_empty(),
            "{}:{}: empty seqid",
            path.display(),
            idx + 1
        );
        let start: u64 = cols[1].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid BED start {}: {e}",
                path.display(),
                idx + 1,
                cols[1]
            )
        });
        let end: u64 = cols[2].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid BED end {}: {e}",
                path.display(),
                idx + 1,
                cols[2]
            )
        });
        assert!(
            end >= start,
            "{}:{}: BED end ({end}) < start ({start})",
            path.display(),
            idx + 1
        );
        assert!(
            !cols[3].is_empty(),
            "{}:{}: empty gene_id",
            path.display(),
            idx + 1
        );
        rows += 1;
    }
    assert!(rows > 0, "{}: BED file has no data rows", path.display());
}

fn assert_blasttab_valid(path: &Path, allow_empty: bool) {
    assert!(path.exists(), "missing BlastTab file: {}", path.display());
    let content = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let mut rows = 0usize;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            cols.len(),
            12,
            "{}:{}: expected 12 BlastTab columns, got {}: {line}",
            path.display(),
            idx + 1,
            cols.len()
        );
        assert!(!cols[0].is_empty() && !cols[1].is_empty());
        let _: f64 = cols[2].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid pctid {}: {e}",
                path.display(),
                idx + 1,
                cols[2]
            )
        });
        for &c in &[3usize, 4, 5, 6, 7, 8, 9] {
            let _: u64 = cols[c].parse().unwrap_or_else(|e| {
                panic!(
                    "{}:{}: invalid int col {c} ({}): {e}",
                    path.display(),
                    idx + 1,
                    cols[c]
                )
            });
        }
        let _: f64 = cols[10].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid evalue {}: {e}",
                path.display(),
                idx + 1,
                cols[10]
            )
        });
        let _: f64 = cols[11].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid score {}: {e}",
                path.display(),
                idx + 1,
                cols[11]
            )
        });
        rows += 1;
    }
    if !allow_empty {
        assert!(
            rows > 0,
            "{}: BlastTab file has no data rows",
            path.display()
        );
    }
}

fn assert_anchors_valid(
    path: &Path,
    allow_empty: bool,
    allow_lifted: bool,
) -> (usize, usize, usize) {
    assert!(path.exists(), "missing anchors file: {}", path.display());
    let content = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let mut blocks = 0usize;
    let mut anchors = 0usize;
    let mut lifted = 0usize;
    let mut in_block = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "###" {
            blocks += 1;
            in_block = true;
            continue;
        }
        assert!(
            in_block,
            "{}:{}: anchor row before `###` delimiter: {line}",
            path.display(),
            idx + 1
        );
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            cols.len(),
            3,
            "{}:{}: expected 3 anchor columns, got {}: {line}",
            path.display(),
            idx + 1,
            cols.len()
        );
        assert!(!cols[0].is_empty() && !cols[1].is_empty());
        let score_str = if let Some(stripped) = cols[2].strip_suffix('L') {
            assert!(
                allow_lifted,
                "{}:{}: unexpected lifted suffix `L` in scanned anchors",
                path.display(),
                idx + 1
            );
            lifted += 1;
            stripped
        } else {
            cols[2]
        };
        let _: i64 = score_str.parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid anchor score {}: {e}",
                path.display(),
                idx + 1,
                cols[2]
            )
        });
        anchors += 1;
    }
    if !allow_empty {
        assert!(
            blocks > 0 && anchors > 0,
            "{}: expected non-empty anchors (blocks={blocks}, anchors={anchors})",
            path.display()
        );
    }
    (blocks, anchors, lifted)
}

fn assert_simple_valid(path: &Path) {
    let content = read_non_empty(path);
    let mut rows = 0usize;
    for (idx, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if idx == 0 && line.starts_with("StartGeneA\t") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            cols.len(),
            6,
            "{}:{}: expected 6 .simple columns, got {}: {line}",
            path.display(),
            idx + 1,
            cols.len()
        );
        for c in &cols[..4] {
            assert!(!c.is_empty());
        }
        let _: u64 = cols[4].parse().unwrap_or_else(|e| {
            panic!(
                "{}:{}: invalid .simple score {}: {e}",
                path.display(),
                idx + 1,
                cols[4]
            )
        });
        assert!(
            cols[5] == "+" || cols[5] == "-",
            "{}:{}: invalid orientation {}",
            path.display(),
            idx + 1,
            cols[5]
        );
        rows += 1;
    }
    assert!(rows > 0, "{}: .simple has no rows", path.display());
}

fn assert_projection_valid(path: &Path) {
    let content = read_non_empty(path);
    let mut rows = 0usize;
    for (idx, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert!(
            cols.len() >= 2,
            "{}:{}: expected >= 2 columns in projection/ortholog table: {line}",
            path.display(),
            idx + 1
        );
        assert!(!cols[0].is_empty() && !cols[1].is_empty());
        rows += 1;
    }
    assert!(
        rows > 0,
        "{}: projection/ortholog table has no rows",
        path.display()
    );
}

fn assert_magic(path: &Path, expected: &[u8]) {
    assert!(path.exists(), "missing compressed file: {}", path.display());
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    assert!(
        bytes.len() > expected.len() && bytes.starts_with(expected),
        "{}: unexpected magic bytes (len={}, prefix={:?})",
        path.display(),
        bytes.len(),
        &bytes[..bytes.len().min(4)]
    );
}

fn assert_compressed_matches(plain: &Path, zst: &Path, gz: &Path) {
    let expected =
        fs::read(plain).unwrap_or_else(|e| panic!("failed to read {}: {e}", plain.display()));

    assert_magic(zst, &[0x28, 0xB5, 0x2F, 0xFD]);
    let zst_bytes =
        fs::read(zst).unwrap_or_else(|e| panic!("failed to read {}: {e}", zst.display()));
    let zst_decoded = zstd::stream::decode_all(zst_bytes.as_slice())
        .unwrap_or_else(|e| panic!("failed to decode {}: {e}", zst.display()));
    assert_eq!(
        zst_decoded,
        expected,
        "{} decompressed bytes differ from {}",
        zst.display(),
        plain.display()
    );

    assert_magic(gz, &[0x1F, 0x8B]);
    let gz_bytes = fs::read(gz).unwrap_or_else(|e| panic!("failed to read {}: {e}", gz.display()));
    let mut gz_decoded = Vec::new();
    flate2::read::GzDecoder::new(gz_bytes.as_slice())
        .read_to_end(&mut gz_decoded)
        .unwrap_or_else(|e| panic!("failed to decode {}: {e}", gz.display()));
    assert_eq!(
        gz_decoded,
        expected,
        "{} decompressed bytes differ from {}",
        gz.display(),
        plain.display()
    );
}

#[test]
fn cross_small_fixtures_are_valid_and_complete() {
    let dir = fixtures_dir().join("cross_small");
    assert_bed_valid(&dir.join("A.bed"));
    assert_bed_valid(&dir.join("B.bed"));
    assert_blasttab_valid(&dir.join("A.B.last"), false);
    assert_compressed_matches(
        &dir.join("A.B.last"),
        &dir.join("A.B.last.zst"),
        &dir.join("A.B.last.gz"),
    );

    assert_blasttab_valid(&dir.join("A.B.last.filtered"), false);
    let (blocks, anchors, _) = assert_anchors_valid(&dir.join("A.B.anchors"), false, false);
    let (lifted_blocks, lifted_anchors, rescued) =
        assert_anchors_valid(&dir.join("A.B.lifted.anchors"), false, true);
    assert_eq!(blocks, lifted_blocks);
    assert!(
        lifted_anchors > anchors && rescued > 0,
        "cross_small should demonstrate liftover rescue (anchors={anchors}, lifted={lifted_anchors}, rescued={rescued})"
    );
    assert_simple_valid(&dir.join("A.B.simple"));

    let (q_blocks, _, _) = assert_anchors_valid(&dir.join("A.B.1x1.anchors"), false, false);
    assert!(
        q_blocks < blocks,
        "cross_small 1x1 quota should prune overlapping block (scanned={blocks}, 1x1={q_blocks})"
    );
    assert_anchors_valid(&dir.join("A.B.1x1.lifted.anchors"), false, true);
    assert_projection_valid(&dir.join("A.B.1x1.blocks"));
    assert_projection_valid(&dir.join("B.A.1x1.blocks"));
    assert_projection_valid(&dir.join("A.B.ortholog"));
    assert_projection_valid(&dir.join("B.A.ortholog"));

    let ortho = read_non_empty(&dir.join("A.B.ortholog"));
    assert!(
        ortho.lines().any(|l| l.ends_with('\'')),
        "cross_small A.B.ortholog should include at least one recruited RBH ortholog (`'` suffix)"
    );
}

#[test]
fn self_small_fixtures_are_valid_and_complete() {
    let dir = fixtures_dir().join("self_small");
    assert_bed_valid(&dir.join("S.bed"));
    assert_blasttab_valid(&dir.join("S.S.last"), false);
    assert_compressed_matches(
        &dir.join("S.S.last"),
        &dir.join("S.S.last.zst"),
        &dir.join("S.S.last.gz"),
    );

    assert_blasttab_valid(&dir.join("S.S.last.P98L0.inverse"), false);
    assert_blasttab_valid(&dir.join("S.S.last.P98L0.inverse.filtered"), false);

    let (blocks, anchors, _) = assert_anchors_valid(&dir.join("S.S.anchors"), false, false);
    let (lifted_blocks, lifted_anchors, rescued) =
        assert_anchors_valid(&dir.join("S.S.lifted.anchors"), false, true);
    assert_eq!(blocks, lifted_blocks);
    assert!(
        blocks >= 2,
        "self_small should contain both intra-chromosomal (dist>=300) and inter-chromosomal blocks"
    );
    assert!(
        lifted_anchors > anchors && rescued > 0,
        "self_small should demonstrate liftover rescue (anchors={anchors}, lifted={lifted_anchors}, rescued={rescued})"
    );
    assert_simple_valid(&dir.join("S.S.simple"));
}

#[test]
fn edge_case_boundary_cscore_enforces_strict_gt_0_7() {
    let dir = fixtures_dir().join("edge_cases").join("boundary_cscore");
    assert_bed_valid(&dir.join("A.bed"));
    assert_bed_valid(&dir.join("B.bed"));
    assert_blasttab_valid(&dir.join("A.B.last"), false);
    let filtered = read_non_empty(&dir.join("A.B.last.filtered"));
    assert_blasttab_valid(&dir.join("A.B.last.filtered"), false);

    assert!(
        !filtered.contains("Aq1\tBeq"),
        "cscore == 0.7 (350/500) must be dropped"
    );
    assert!(
        filtered.contains("Aq1\tBgt"),
        "cscore > 0.7 (351/500) must be retained"
    );
}

#[test]
fn edge_case_boundary_tandem_evalue_and_chains() {
    let dir = fixtures_dir()
        .join("edge_cases")
        .join("boundary_tandem_evalue");
    assert_bed_valid(&dir.join("A.bed"));
    assert_bed_valid(&dir.join("B.bed"));
    assert_blasttab_valid(&dir.join("A.B.last"), false);
    let filtered = read_non_empty(&dir.join("A.B.last.filtered"));
    assert_blasttab_valid(&dir.join("A.B.last.filtered"), false);

    // Pair with evalue == 1e-10 must NOT collapse into tandem cluster
    assert!(filtered.contains("Ae1\tBpartner1"));
    assert!(filtered.contains("Ae2\tBpartner1"));
    // Tandem chain spaced by exactly 10 ranks (At0 -> At10 -> At20) with evalue < 1e-10 collapses to longest Representative At10
    assert!(filtered.contains("At10\tBpartner2"));
    assert!(!filtered.contains("At00\tBpartner2"));
    assert!(!filtered.contains("At20\tBpartner2"));
    // Gene at gap 11 (> tandem_Nmax=10) stays separate
    assert!(filtered.contains("At31\tBpartner2"));
    // Equal-span tie-break elects alphabetical Representative AsA with highest score 480
    assert!(filtered.contains("AsA\tBpartner3\t"));
    assert!(!filtered.contains("AsB\tBpartner3\t"));
}

#[test]
fn edge_case_boundary_self_prefilter_enforces_98_and_0_01() {
    let dir = fixtures_dir()
        .join("edge_cases")
        .join("boundary_self_prefilter");
    assert_bed_valid(&dir.join("S.bed"));
    assert_blasttab_valid(&dir.join("S.S.last"), false);
    let inv = read_non_empty(&dir.join("S.S.last.P98L0.inverse"));
    assert_blasttab_valid(&dir.join("S.S.last.P98L0.inverse"), false);
    assert_blasttab_valid(&dir.join("S.S.last.P98L0.inverse.filtered"), false);

    // Raw query == subject dropped
    assert!(!inv.contains("Sg01.1\tSg01.1"));
    // Exact pctid == 98.0 and evalue == 0.01 dropped
    assert!(!inv.contains("Sg01\tSg02"));
    // pctid == 97.99 and evalue == 0.01 kept
    assert!(inv.contains("Sg01\tSg03"));
    // pctid == 98.0 and evalue == 0.011 kept
    assert!(inv.contains("Sg01\tSg04"));
}

#[test]
fn edge_case_boundary_self_scan_enforces_40_and_intrabound_300() {
    let dir = fixtures_dir().join("edge_cases").join("boundary_self_scan");
    assert_bed_valid(&dir.join("S.bed"));
    assert_blasttab_valid(&dir.join("S.S.last.filtered"), false);
    let anchors = read_non_empty(&dir.join("S.S.anchors"));
    assert_anchors_valid(&dir.join("S.S.anchors"), false, false);
    assert_anchors_valid(&dir.join("S.S.anchors.diag40"), false, false);

    // Default intrabound=300: pair at diff 300 joins block; pair at diff 299 does not
    assert!(anchors.contains("S1g000\tS1g300"));
    assert!(!anchors.contains("S1g050\tS1g349"));

    // With --intrabound=0: si - qi == 40 is kept, si - qi == 39 is dropped
    let diag40 = read_non_empty(&dir.join("S.S.anchors.diag40"));
    assert!(diag40.contains("S1g000\tS1g040"));
    assert!(!diag40.contains("S1g001\tS1g040"));
}

#[test]
fn edge_case_boundary_liftover_dist_and_equidistant_anchors() {
    let dir = fixtures_dir()
        .join("edge_cases")
        .join("boundary_liftover_dist");
    assert_bed_valid(&dir.join("A.bed"));
    assert_bed_valid(&dir.join("B.bed"));
    assert_blasttab_valid(&dir.join("A.B.last"), false);
    assert_anchors_valid(&dir.join("A.B.anchors"), false, false);
    let lifted = read_non_empty(&dir.join("A.B.lifted.anchors"));
    assert_anchors_valid(&dir.join("A.B.lifted.anchors"), false, true);

    // d_L1 == 9 (< 10) rescued; d_L1 == 10 (== dist) excluded
    assert!(lifted.contains("Ag15\tBg14\t310L"));
    assert!(!lifted.contains("Ag15\tBg15"));

    // Equidistant candidate fixture
    let eq_dir = fixtures_dir()
        .join("edge_cases")
        .join("equidistant_anchors");
    assert_bed_valid(&eq_dir.join("A.bed"));
    assert_bed_valid(&eq_dir.join("B.bed"));
    assert_blasttab_valid(&eq_dir.join("A.B.last"), false);
    assert_anchors_valid(&eq_dir.join("A.B.anchors"), false, false);
    let (_, _, rescued) = assert_anchors_valid(&eq_dir.join("A.B.lifted.anchors"), false, true);
    assert_eq!(rescued, 1);
}

#[test]
fn edge_case_zero_anchors_repeated_hsps_score_sync_and_ids() {
    // 0-anchor output
    let zdir = fixtures_dir().join("edge_cases").join("zero_anchors");
    assert_bed_valid(&zdir.join("A.bed"));
    assert_bed_valid(&zdir.join("B.bed"));
    assert_blasttab_valid(&zdir.join("A.B.last"), false);
    assert_blasttab_valid(&zdir.join("A.B.last.filtered"), false);
    let (zblocks, zanchors, _) = assert_anchors_valid(&zdir.join("A.B.anchors"), true, false);
    assert_eq!((zblocks, zanchors), (0, 0));

    // Repeated HSPs (best-HSP dedup in blastfilter vs first-HSP in liftover)
    let rdir = fixtures_dir().join("edge_cases").join("repeated_hsps");
    assert_bed_valid(&rdir.join("A.bed"));
    assert_bed_valid(&rdir.join("B.bed"));
    assert_blasttab_valid(&rdir.join("A.B.last"), false);
    assert_blasttab_valid(&rdir.join("A.B.last.filtered"), false);
    assert_anchors_valid(&rdir.join("A.B.anchors"), false, false);
    assert_anchors_valid(&rdir.join("A.B.lifted.anchors"), false, true);

    // Score sync & empty blocks removal in liftover
    let sdir = fixtures_dir()
        .join("edge_cases")
        .join("score_sync_empty_blocks");
    assert_bed_valid(&sdir.join("A.bed"));
    assert_bed_valid(&sdir.join("B.bed"));
    assert_blasttab_valid(&sdir.join("A.B.last"), false);
    let (in_blocks, _, _) = assert_anchors_valid(&sdir.join("A.B.anchors"), false, true);
    let (out_blocks, _, _) = assert_anchors_valid(&sdir.join("A.B.lifted.anchors"), false, true);
    assert_eq!(in_blocks, 2);
    assert_eq!(out_blocks, 1, "empty block must be removed during liftover");
    let synced = read_non_empty(&sdir.join("A.B.lifted.anchors"));
    assert!(synced.contains("Ag00\tBg00\t420\n"));
    assert!(synced.contains("Ag01\tBg01\t430L\n"));
    assert!(synced.contains("Ag02\tBg02\t435\n"));
    assert!(!synced.contains("Ag03\tBg03"));

    // ID normalization: ev* vs .1 vs .10 + pipe truncation, and --no_strip_names
    let idir = fixtures_dir().join("edge_cases").join("id_normalization");
    assert_bed_valid(&idir.join("A.bed"));
    assert_bed_valid(&idir.join("B.bed"));
    assert_blasttab_valid(&idir.join("A.B.last"), false);
    let id_filt = read_non_empty(&idir.join("A.B.last.filtered"));
    assert_blasttab_valid(&idir.join("A.B.last.filtered"), false);
    assert!(id_filt.contains("ev123.1\tB1"));
    assert!(id_filt.contains("geneA\tB2"));
    assert!(id_filt.contains("geneB.10\tB3"));
    assert!(id_filt.contains("geneC\tB4"));

    let ndir = fixtures_dir().join("edge_cases").join("no_strip_names");
    assert_bed_valid(&ndir.join("A.bed"));
    assert_bed_valid(&ndir.join("B.bed"));
    assert_blasttab_valid(&ndir.join("A.B.last"), false);
    let ns_filt = read_non_empty(&ndir.join("A.B.last.filtered"));
    assert_blasttab_valid(&ndir.join("A.B.last.filtered"), false);
    assert!(ns_filt.contains("geneA.1\tB1.1"));
    assert!(ns_filt.contains("geneC.1|iso\tB2.1|iso"));

    // --exclude pairs before Pass 1 C-score
    let xdir = fixtures_dir().join("edge_cases").join("exclude_pairs");
    assert_bed_valid(&xdir.join("A.bed"));
    assert_bed_valid(&xdir.join("B.bed"));
    assert_blasttab_valid(&xdir.join("A.B.last"), false);
    assert_anchors_valid(&xdir.join("prev.anchors"), false, false);
    let x_filt = read_non_empty(&xdir.join("A.B.last.filtered"));
    assert_blasttab_valid(&xdir.join("A.B.last.filtered"), false);
    assert!(!x_filt.contains("Aq1\tBtop"));
    assert!(x_filt.contains("Aq1\tBsec"));
}

#[test]
fn manifest_pins_oracles_and_covers_all_fixture_dirs() {
    let root = fixtures_dir();
    let manifest = read_non_empty(&root.join("MANIFEST.toml"));
    let _readme = read_non_empty(&root.join("README.md"));

    assert!(
        manifest.contains("90e3811f7c04293689b52be61be31d379806031e"),
        "MANIFEST.toml must pin full JCVI commit SHA"
    );
    assert!(
        manifest.contains("74853097e479949c45736906b87b1ec9b1bd14a2"),
        "MANIFEST.toml must pin full LAST commit SHA"
    );

    let expected_dirs = [
        "cross_small",
        "self_small",
        "edge_cases/boundary_cscore",
        "edge_cases/boundary_tandem_evalue",
        "edge_cases/boundary_self_prefilter",
        "edge_cases/boundary_self_scan",
        "edge_cases/boundary_liftover_dist",
        "edge_cases/equidistant_anchors",
        "edge_cases/zero_anchors",
        "edge_cases/repeated_hsps",
        "edge_cases/score_sync_empty_blocks",
        "edge_cases/id_normalization",
        "edge_cases/no_strip_names",
        "edge_cases/exclude_pairs",
    ];
    for rel in expected_dirs {
        assert!(root.join(rel).is_dir(), "missing fixture directory: {rel}");
        assert!(
            manifest.contains(&format!("path = \"{rel}\"")),
            "MANIFEST.toml missing fixture entry for {rel}"
        );
    }
}
