mod common;

use std::fs;
use std::time::Instant;

use synten::io::{Anchor, AnchorScore, BedIndex, BedParseOptions, SyntenyBlock, read_anchors};
use synten::quota::{
    BipConstraint, BipProblem, BipSolution, BipSolver, DEFAULT_NM, PureRustBipSolver, QuotaConfig,
    QuotaError, QuotaRatio, build_quota_problem, default_quota_paths, quota_anchors_file,
    quota_screen_blocks, quota_screen_blocks_with_solver,
};
use tempfile::TempDir;

#[test]
fn quota_ratio_parses_valid_and_flips_axis_depths() {
    let r = QuotaRatio::parse("1:2").expect("valid 1:2 ratio");
    assert_eq!(r.qa, 1);
    assert_eq!(r.qb, 2);
    assert_eq!(r.to_string(), "1:2");
    assert_eq!(r.file_tag(), "1x2");
    // Flipped Quota Ratio caps: query X locus capped at qb, subject Y locus capped at qa.
    assert_eq!(r.depth_x(), 2);
    assert_eq!(r.depth_y(), 1);

    let r2: QuotaRatio = "3:1".parse().expect("FromStr works");
    assert_eq!(r2.depth_x(), 1);
    assert_eq!(r2.depth_y(), 3);
}

#[test]
fn quota_ratio_rejects_invalid_and_zero_values() {
    for bad in ["", "1", "1:0", "0:1", "0:0", "-1:1", "1:2:3", "a:b", "1: 2"] {
        let err = QuotaRatio::parse(bad).expect_err(&format!("expected error for '{bad}'"));
        assert!(
            matches!(err, QuotaError::InvalidQuotaRatio { .. }),
            "unexpected error for '{bad}': {err:?}"
        );
    }
}

#[test]
fn quota_config_rejects_asymmetric_self_ratio() {
    let mut cfg = QuotaConfig::new(QuotaRatio::new(1, 2).expect("1:2"));
    assert_eq!(cfg.nm, DEFAULT_NM);
    cfg.validate().expect("asymmetric non-self is valid");

    cfg.is_self = true;
    let err = cfg.validate().expect_err("asymmetric self quota must fail");
    assert!(matches!(
        err,
        QuotaError::AsymmetricSelfQuota { qa: 1, qb: 2 }
    ));

    let mut self_sym = QuotaConfig::new(QuotaRatio::new(2, 2).expect("2:2"));
    self_sym.is_self = true;
    self_sym.validate().expect("symmetric self quota is valid");
}

#[test]
fn pure_rust_bip_solver_solves_basic_conflict_and_fractional_odd_cycle() {
    let solver = PureRustBipSolver;

    // Classic 4-block problem matching cross_small structure:
    // weights [8, 6, 5, 5], cliques {0, 1} <= 1 and {1, 3} <= 1 -> optimal {0, 2, 3} (18).
    let problem = BipProblem {
        weights: vec![8, 6, 5, 5],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 3],
                cap: 1,
            },
        ],
    };
    let sol = solver.solve(&problem).expect("solve basic");
    assert_eq!(sol.objective, 18);
    assert_eq!(sol.selected, vec![0, 2, 3]);

    // Odd 3-cycle where LP optimum is fractional (0.5, 0.5, 0.5) with LP obj = 15,
    // while integer optimum is 10 (selecting 1 variable, deterministic lowest index 0).
    let cycle = BipProblem {
        weights: vec![10, 10, 10],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 2],
                cap: 1,
            },
            BipConstraint {
                vars: vec![0, 2],
                cap: 1,
            },
        ],
    };
    let sol_cycle = solver.solve(&cycle).expect("solve odd cycle");
    assert_eq!(sol_cycle.objective, 10);
    assert_eq!(sol_cycle.selected, vec![0]);
}

/// Simple deterministic xorshift64 PRNG so randomized tests need zero external crates.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

fn brute_force_optimum(problem: &BipProblem) -> u64 {
    let n = problem.weights.len();
    assert!(n <= 20, "brute force oracle only for small n");
    let mut best = 0u64;
    for mask in 0u32..(1u32 << n) {
        let mut feasible = true;
        for c in &problem.constraints {
            let mut used = 0u32;
            let mut seen = 0u32;
            for &v in &c.vars {
                let bit = 1u32 << v;
                if (seen & bit) == 0 {
                    seen |= bit;
                    if (mask & bit) != 0 {
                        used += 1;
                    }
                }
            }
            if used > c.cap {
                feasible = false;
                break;
            }
        }
        if feasible {
            let mut obj = 0u64;
            for (j, &w) in problem.weights.iter().enumerate() {
                if (mask & (1u32 << j)) != 0 {
                    obj += w;
                }
            }
            if obj > best {
                best = obj;
            }
        }
    }
    best
}

fn assert_solution_feasible(problem: &BipProblem, selected: &[usize], objective: u64) {
    let n = problem.weights.len();
    let mut mask = vec![false; n];
    let mut prev: Option<usize> = None;
    let mut sum = 0u64;
    for &v in selected {
        assert!(v < n, "selected index out of bounds: {v}");
        if let Some(p) = prev {
            assert!(v > p, "selected indices must be strictly ascending");
        }
        prev = Some(v);
        mask[v] = true;
        sum += problem.weights[v];
    }
    assert_eq!(
        sum, objective,
        "objective must equal sum of selected weights"
    );

    for (ci, c) in problem.constraints.iter().enumerate() {
        let mut vars = c.vars.clone();
        vars.sort_unstable();
        vars.dedup();
        let used = vars.iter().filter(|&&v| mask[v]).count();
        assert!(
            used <= c.cap as usize,
            "constraint {ci} violated: used {used} > cap {}",
            c.cap
        );
    }
}

#[test]
fn pure_rust_bip_solver_matches_brute_force_on_200_random_instances() {
    let solver = PureRustBipSolver;
    let mut rng = Rng(0x5EED_CAFE_BABE_1234);

    for case in 0..200 {
        let n = 4 + rng.gen_range(11); // 4..=14 variables
        let m = 1 + rng.gen_range(18); // 1..=18 constraints
        let weights: Vec<u64> = (0..n).map(|_| rng.gen_range(25) as u64).collect();
        let mut constraints = Vec::with_capacity(m);
        for _ in 0..m {
            let k = 1 + rng.gen_range(n.min(7));
            let mut vars = Vec::with_capacity(k);
            for _ in 0..k {
                vars.push(rng.gen_range(n));
            }
            let cap = rng.gen_range(4) as u32; // includes cap == 0 edge case!
            constraints.push(BipConstraint { vars, cap });
        }

        let problem = BipProblem {
            weights,
            constraints,
        };
        let expected_opt = brute_force_optimum(&problem);
        let sol = solver.solve(&problem).expect("random BIP solve");
        assert_solution_feasible(&problem, &sol.selected, sol.objective);
        assert_eq!(
            sol.objective, expected_opt,
            "case {case}: solver objective {} != brute-force optimum {expected_opt}",
            sol.objective
        );
    }
}

#[test]
fn pure_rust_bip_solver_handles_tied_optima_deterministically_and_edge_errors() {
    let solver = PureRustBipSolver;

    // 6-variable even cycle with identical weights -> multiple tied optimal solutions of objective 30.
    let even_cycle = BipProblem {
        weights: vec![10, 10, 10, 10, 10, 10],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 2],
                cap: 1,
            },
            BipConstraint {
                vars: vec![2, 3],
                cap: 1,
            },
            BipConstraint {
                vars: vec![3, 4],
                cap: 1,
            },
            BipConstraint {
                vars: vec![4, 5],
                cap: 1,
            },
            BipConstraint {
                vars: vec![5, 0],
                cap: 1,
            },
        ],
    };
    let first = solver.solve(&even_cycle).expect("solve even cycle");
    assert_eq!(first.objective, 30);
    assert_solution_feasible(&even_cycle, &first.selected, first.objective);
    for _ in 0..10 {
        let again = solver.solve(&even_cycle).expect("repeat solve");
        assert_eq!(again, first, "tied optima selection must be deterministic");
    }

    // Empty problem.
    let empty = solver.solve(&BipProblem::default()).expect("empty problem");
    assert_eq!(empty.objective, 0);
    assert!(empty.selected.is_empty());

    // Out-of-bounds variable index -> InvalidProblem.
    let invalid = BipProblem {
        weights: vec![5, 5],
        constraints: vec![BipConstraint {
            vars: vec![0, 2],
            cap: 1,
        }],
    };
    let err = solver
        .solve(&invalid)
        .expect_err("out of bounds var must fail");
    assert!(matches!(err, QuotaError::InvalidProblem(_)));
}

fn make_chr_bed(prefix: &str, chrs: &[(&str, usize)]) -> BedIndex {
    let mut lines = Vec::new();
    for &(chr, count) in chrs {
        for i in 0..count {
            let start = i * 100;
            let end = start + 80;
            lines.push(format!("{chr}\t{start}\t{end}\t{prefix}_{chr}_g{i:04}"));
        }
    }
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    common::bed_from_lines(&refs)
}

fn make_block(
    q_prefix: &str,
    q_chr: &str,
    q_indices: &[usize],
    s_prefix: &str,
    s_chr: &str,
    s_indices: &[usize],
) -> SyntenyBlock {
    assert_eq!(q_indices.len(), s_indices.len());
    let anchors = q_indices
        .iter()
        .zip(s_indices.iter())
        .map(|(&qi, &si)| Anchor {
            query: format!("{q_prefix}_{q_chr}_g{qi:04}"),
            subject: format!("{s_prefix}_{s_chr}_g{si:04}"),
            score: AnchorScore::scanned(500),
        })
        .collect();
    SyntenyBlock { anchors }
}

#[test]
fn quota_matches_cross_small_golden_byte_exact() {
    let dir = TempDir::new().expect("tempdir");
    common::copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );

    let qbed = BedIndex::from_path(dir.path().join("A.bed"), BedParseOptions::default())
        .expect("load A.bed");
    let sbed = BedIndex::from_path(dir.path().join("B.bed"), BedParseOptions::default())
        .expect("load B.bed");

    let mut cfg = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    cfg.screen = true;

    let (result, ids_path, screened_path) =
        quota_anchors_file(&dir.path().join("A.B.anchors"), &qbed, &sbed, &cfg, None)
            .expect("quota cross_small");

    assert_eq!(result.selected_ids, vec![0, 2, 3]);
    assert_eq!(result.objective, 18);
    assert_eq!(ids_path, dir.path().join("A.B.1x1"));
    let screened_path = screened_path.expect("screened anchors path");
    assert_eq!(screened_path, dir.path().join("A.B.1x1.anchors"));

    let golden_ids = fs::read_to_string(common::fixture_dir("cross_small").join("A.B.1x1"))
        .expect("golden A.B.1x1");
    let golden_anchors =
        fs::read_to_string(common::fixture_dir("cross_small").join("A.B.1x1.anchors"))
            .expect("golden A.B.1x1.anchors");

    assert_eq!(
        fs::read_to_string(&ids_path).expect("actual A.B.1x1"),
        golden_ids
    );
    assert_eq!(
        fs::read_to_string(&screened_path).expect("actual A.B.1x1.anchors"),
        golden_anchors
    );

    // Also verify in-memory `quota_screen_blocks` matches.
    let input_blocks = read_anchors(dir.path().join("A.B.anchors")).expect("read input anchors");
    let mem_res = quota_screen_blocks(&input_blocks, &qbed, &sbed, &cfg).expect("mem quota");
    assert_eq!(mem_res.selected_ids, vec![0, 2, 3]);
    assert_eq!(mem_res.objective, 18);
    assert_eq!(mem_res.blocks.len(), 3);
}

#[test]
fn quota_asymmetric_1_to_2_and_2_to_1_enforce_flipped_axis_caps() {
    let qbed = make_chr_bed("A", &[("Chr1", 30), ("Chr2", 30)]);
    let sbed = make_chr_bed("B", &[("Chr1", 30), ("Chr2", 30)]);

    // Block 0 (weight 10): X Chr1[0..20], Y Chr1[0..20]
    let b0 = make_block(
        "A",
        "Chr1",
        &[0, 2, 4, 6, 8, 10, 12, 14, 16, 18],
        "B",
        "Chr1",
        &[0, 2, 4, 6, 8, 10, 12, 14, 16, 18],
    );
    // Block 1 (weight 9): shares X Chr1[0..18] with Block 0, distinct Y Chr2[0..18]
    let b1 = make_block(
        "A",
        "Chr1",
        &[0, 2, 4, 6, 8, 10, 12, 14, 16],
        "B",
        "Chr2",
        &[0, 2, 4, 6, 8, 10, 12, 14, 16],
    );
    // Block 2 (weight 8): distinct X Chr2[0..16], shares Y Chr1[0..16] with Block 0
    let b2 = make_block(
        "A",
        "Chr2",
        &[0, 2, 4, 6, 8, 10, 12, 14],
        "B",
        "Chr1",
        &[0, 2, 4, 6, 8, 10, 12, 14],
    );
    let blocks = vec![b0, b1, b2];

    // 1:2 -> depth_x = 2 (allows {0, 1} on X), depth_y = 1 (forbids {0, 2} on Y) -> selects {0, 1} (19).
    let cfg_1x2 = QuotaConfig::new(QuotaRatio::new(1, 2).expect("1:2"));
    let res_1x2 = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg_1x2).expect("1:2");
    assert_eq!(res_1x2.selected_ids, vec![0, 1]);
    assert_eq!(res_1x2.objective, 19);

    // 2:1 -> depth_x = 1 (forbids {0, 1} on X), depth_y = 2 (allows {0, 2} on Y) -> selects {0, 2} (18).
    let cfg_2x1 = QuotaConfig::new(QuotaRatio::new(2, 1).expect("2:1"));
    let res_2x1 = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg_2x1).expect("2:1");
    assert_eq!(res_2x1.selected_ids, vec![0, 2]);
    assert_eq!(res_2x1.objective, 18);

    // 1:1 -> forbids both {0, 1} and {0, 2} -> selects {1, 2} (17 > 10).
    let cfg_1x1 = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    let res_1x1 = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg_1x1).expect("1:1");
    assert_eq!(res_1x1.selected_ids, vec![1, 2]);
    assert_eq!(res_1x1.objective, 17);
}

#[test]
fn quota_nm_clipping_touching_endpoints_and_swap_behavior() {
    let qbed = make_chr_bed("A", &[("Chr1", 40)]);
    let sbed = make_chr_bed("B", &[("Chr1", 40), ("Chr2", 40)]);

    // Block 0: X ranks [0..=15] (weight 6), Y on Chr1
    let b0 = make_block(
        "A",
        "Chr1",
        &[0, 3, 6, 9, 12, 15],
        "B",
        "Chr1",
        &[0, 3, 6, 9, 12, 15],
    );
    // Block 1: X ranks [5..=20] (weight 5), Y on Chr2 (no Y overlap)
    let b1 = make_block(
        "A",
        "Chr1",
        &[5, 8, 11, 14, 20],
        "B",
        "Chr2",
        &[0, 3, 6, 9, 12],
    );
    let blocks = vec![b0, b1];

    // With Nm = 10: b0 X=[0, 5], b1 X=[5, 10] -> touching at rank 5 STILL overlaps (LEFT < RIGHT)!
    let mut cfg = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    cfg.nm = 10;
    let res_touch = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg).expect("nm=10");
    assert_eq!(res_touch.selected_ids, vec![0]);
    assert_eq!(res_touch.objective, 6);

    // With Nm = 11: b0 X=[0, 4], b1 X=[5, 9] -> strictly disjoint -> both selected!
    cfg.nm = 11;
    let res_disjoint = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg).expect("nm=11");
    assert_eq!(res_disjoint.selected_ids, vec![0, 1]);
    assert_eq!(res_disjoint.objective, 11);

    // Short block swap check: X ranks [0..=4] with Nm = 10 -> xmax = 4 - 10 = -6 < 0 -> swapped to [-6, 0].
    // Overlaps another block starting at X rank 0 (interval [0, 10]) at touching endpoint 0!
    let b_short = make_block("A", "Chr1", &[0, 1, 2, 3, 4], "B", "Chr1", &[0, 1, 2, 3, 4]);
    let b_after = make_block(
        "A",
        "Chr1",
        &[0, 4, 8, 12, 16, 20],
        "B",
        "Chr2",
        &[0, 4, 8, 12, 16, 20],
    );
    cfg.nm = 10;
    let res_swap = quota_screen_blocks(&[b_short, b_after], &qbed, &sbed, &cfg).expect("swap");
    assert_eq!(res_swap.selected_ids, vec![1]);
    assert_eq!(res_swap.objective, 6);
}

#[test]
fn quota_block_weight_uses_min_unique_query_and_subject_genes() {
    let qbed = make_chr_bed("A", &[("Chr1", 30)]);
    let sbed = make_chr_bed("B", &[("Chr1", 30), ("Chr2", 30)]);

    // Block 0: 5 anchors, 5 unique query genes, only 2 unique subject genes -> weight = min(5, 2) = 2!
    let b0 = make_block(
        "A",
        "Chr1",
        &[0, 3, 6, 9, 15],
        "B",
        "Chr1",
        &[0, 0, 0, 1, 1],
    );
    // Block 1: 3 anchors, 3 unique query genes, 3 unique subject genes -> weight = 3 > 2.
    let b1 = make_block("A", "Chr1", &[0, 7, 15], "B", "Chr2", &[0, 7, 15]);

    let cfg = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    let res = quota_screen_blocks(&[b0, b1], &qbed, &sbed, &cfg).expect("min unique weight");
    assert_eq!(res.selected_ids, vec![1]);
    assert_eq!(res.objective, 3);
}

#[test]
fn quota_self_comparison_unions_constraints_and_rejects_asymmetric() {
    let bed = make_chr_bed("S", &[("Chr1", 40), ("Chr2", 40)]);
    let dummy_sbed = make_chr_bed("OTHER", &[("ChrX", 5)]);

    // Two blocks overlapping on X Chr1 and sharing weight 7 vs 5.
    let b0 = make_block(
        "S",
        "Chr1",
        &[0, 4, 8, 12, 16, 20, 24],
        "S",
        "Chr2",
        &[0, 4, 8, 12, 16, 20, 24],
    );
    let b1 = make_block(
        "S",
        "Chr1",
        &[0, 5, 10, 15, 20],
        "S",
        "Chr2",
        &[0, 5, 10, 15, 20],
    );
    let blocks = vec![b0, b1];

    // Asymmetric self must error.
    let mut bad_cfg = QuotaConfig::new(QuotaRatio::new(1, 2).expect("1:2"));
    bad_cfg.is_self = true;
    let err = quota_screen_blocks(&blocks, &bed, &dummy_sbed, &bad_cfg)
        .expect_err("asymmetric self must error");
    assert!(matches!(
        err,
        QuotaError::AsymmetricSelfQuota { qa: 1, qb: 2 }
    ));

    // Symmetric self unions cx | cy (identical clique {0, 1} deduplicated to 1 constraint) and uses qbed for both sides.
    let mut ok_cfg = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    ok_cfg.is_self = true;
    let (problem, stats) =
        build_quota_problem(&blocks, &bed, &dummy_sbed, &ok_cfg).expect("build self problem");
    assert_eq!(stats.total_constraint_count, 1);
    assert_eq!(problem.constraints.len(), 1);
    assert_eq!(problem.constraints[0].vars, vec![0, 1]);
    assert_eq!(problem.constraints[0].cap, 1);

    let res = quota_screen_blocks(&blocks, &bed, &dummy_sbed, &ok_cfg).expect("solve self");
    assert_eq!(res.selected_ids, vec![0]);
    assert_eq!(res.objective, 7);
}

#[test]
fn quota_plant_scale_stress_test_1200_overlapping_blocks_solves_fast_and_feasible() {
    // Synthesize a 12-chromosome WGD-like plant synteny dataset (~1,200 overlapping blocks).
    let n_chrs = 12usize;
    let genes_per_chr = 4000usize;
    let chr_specs: Vec<(String, usize)> = (1..=n_chrs)
        .map(|i| (format!("Chr{i}"), genes_per_chr))
        .collect();
    let chr_refs: Vec<(&str, usize)> = chr_specs.iter().map(|(c, n)| (c.as_str(), *n)).collect();
    let qbed = make_chr_bed("A", &chr_refs);
    let sbed = make_chr_bed("B", &chr_refs);

    let mut rng = Rng(0xABCD_EF01_2345_6789);
    let mut blocks = Vec::with_capacity(1200);
    for idx in 0..1200 {
        // Pair chromosomes with WGD-like structure: primary pair + secondary paleolog pair + cross noise.
        let q_chr_idx = idx % n_chrs;
        let s_chr_idx = match rng.gen_range(5) {
            0 | 1 => q_chr_idx,
            2 | 3 => (q_chr_idx + 1) % n_chrs,
            _ => (q_chr_idx + 2) % n_chrs,
        };
        let q_chr = &chr_specs[q_chr_idx].0;
        let s_chr = &chr_specs[s_chr_idx].0;

        let span = 30 + rng.gen_range(120);
        let q_start = rng.gen_range(genes_per_chr - span - 1);
        let s_start = rng.gen_range(genes_per_chr - span - 1);
        let n_anchors = 5 + rng.gen_range(12);
        let step = (span / n_anchors).max(1);
        let q_idx: Vec<usize> = (0..n_anchors).map(|k| q_start + k * step).collect();
        let s_idx: Vec<usize> = (0..n_anchors).map(|k| s_start + k * step).collect();
        blocks.push(make_block("A", q_chr, &q_idx, "B", s_chr, &s_idx));
    }

    let cfg = QuotaConfig::new(QuotaRatio::new(1, 2).expect("1:2"));
    let (problem, stats) = build_quota_problem(&blocks, &qbed, &sbed, &cfg).expect("build problem");
    assert_eq!(stats.input_block_count, 1200);
    assert!(
        stats.total_constraint_count > 100,
        "expected substantial overlaps, got {}",
        stats.total_constraint_count
    );

    let start = Instant::now();
    let res = quota_screen_blocks(&blocks, &qbed, &sbed, &cfg).expect("solve plant-scale");
    let elapsed = start.elapsed();

    assert_solution_feasible(&problem, &res.selected_ids, res.objective);
    assert!(
        elapsed.as_secs_f64() < 5.0,
        "plant-scale 1200-block quota took too long: {elapsed:?}"
    );
}

#[test]
fn cli_quota_matches_cross_small_golden_offline_with_and_without_screen() {
    let dir = TempDir::new().expect("tempdir");
    common::copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );

    // Without --screen: emits A.B.1x1 only (NOT A.B.1x1.anchors).
    let out = common::synten_cmd(dir.path())
        .args(["quota", "A.B.anchors", "--quota=1:1"])
        .output()
        .expect("run synten quota");
    assert!(
        out.status.success(),
        "synten quota failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let golden_ids =
        fs::read_to_string(common::fixture_dir("cross_small").join("A.B.1x1")).expect("golden ids");
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.1x1")).expect("actual ids"),
        golden_ids
    );
    assert!(
        !dir.path().join("A.B.1x1.anchors").exists(),
        "without --screen, .1x1.anchors must not be written"
    );

    // With --screen and --out-dir: emits both into out-dir byte-exact.
    let out_dir = dir.path().join("out");
    let out_screen = common::synten_cmd(dir.path())
        .args([
            "--out-dir",
            out_dir.to_str().expect("utf8"),
            "quota",
            "A.B.anchors",
            "--quota",
            "1:1",
            "--Nm",
            "10",
            "--screen",
        ])
        .output()
        .expect("run synten quota --screen");
    assert!(
        out_screen.status.success(),
        "synten quota --screen failed: {}",
        String::from_utf8_lossy(&out_screen.stderr)
    );
    let golden_anchors =
        fs::read_to_string(common::fixture_dir("cross_small").join("A.B.1x1.anchors"))
            .expect("golden anchors");
    assert_eq!(
        fs::read_to_string(out_dir.join("A.B.1x1")).expect("out ids"),
        golden_ids
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("A.B.1x1.anchors")).expect("out anchors"),
        golden_anchors
    );
}

#[test]
fn cli_quota_exit_2_on_missing_invalid_or_asymmetric_self_ratio() {
    let dir = TempDir::new().expect("tempdir");
    common::copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.anchors"],
        dir.path(),
    );
    common::copy_fixture_files("self_small", &["S.bed", "S.S.anchors"], dir.path());

    // Missing required --quota -> exit 2.
    let missing = common::synten_cmd(dir.path())
        .args(["quota", "A.B.anchors"])
        .output()
        .expect("missing quota");
    assert_eq!(missing.status.code(), Some(2));

    // Invalid --quota=1:0 -> exit 2.
    let invalid = common::synten_cmd(dir.path())
        .args(["quota", "A.B.anchors", "--quota=1:0"])
        .output()
        .expect("invalid quota");
    assert_eq!(invalid.status.code(), Some(2));

    // Asymmetric --self (explicit --self on A.B or auto-detected S.S) -> exit 2.
    let self_asym = common::synten_cmd(dir.path())
        .args(["quota", "S.S.anchors", "--quota=1:2"])
        .output()
        .expect("self asymmetric quota");
    assert_eq!(self_asym.status.code(), Some(2));

    let explicit_self_asym = common::synten_cmd(dir.path())
        .args(["--self", "quota", "A.B.anchors", "--quota=2:1"])
        .output()
        .expect("explicit self asymmetric quota");
    assert_eq!(explicit_self_asym.status.code(), Some(2));

    // Symmetric self (--quota=1:1 on S.S.anchors) -> exit 0.
    let self_ok = common::synten_cmd(dir.path())
        .args(["quota", "S.S.anchors", "--quota=1:1", "--screen"])
        .output()
        .expect("self symmetric quota");
    assert!(
        self_ok.status.success(),
        "symmetric self quota failed: {}",
        String::from_utf8_lossy(&self_ok.stderr)
    );
    assert!(dir.path().join("S.S.1x1").exists());
    assert!(dir.path().join("S.S.1x1.anchors").exists());
}

#[test]
fn cli_ortholog_with_quota_runs_post_liftover_screening() {
    let dir = TempDir::new().expect("tempdir");
    common::copy_fixture_files(
        "cross_small",
        &["A.bed", "B.bed", "A.B.last.zst"],
        dir.path(),
    );

    let out = common::synten_cmd(dir.path())
        .args(["catalog", "ortholog", "A", "B", "--quota=1:1"])
        .output()
        .expect("run ortholog --quota");
    assert!(
        out.status.success(),
        "ortholog --quota failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Post-liftover quota writes A.B.lifted.1x1 and A.B.lifted.1x1.anchors.
    let ids_path = dir.path().join("A.B.lifted.1x1");
    let anchors_path = dir.path().join("A.B.lifted.1x1.anchors");
    assert!(ids_path.exists(), "expected A.B.lifted.1x1");
    assert!(anchors_path.exists(), "expected A.B.lifted.1x1.anchors");
    assert_eq!(
        fs::read_to_string(&ids_path).expect("read lifted 1x1"),
        "0,2,3\n"
    );
    let screened = read_anchors(&anchors_path).expect("parse lifted 1x1 anchors");
    assert_eq!(screened.len(), 3);

    // Asymmetric --quota on self ortholog must fail fast with exit 2 before writing outputs.
    let self_dir = TempDir::new().expect("self tempdir");
    common::copy_fixture_files("self_small", &["S.bed", "S.S.last"], self_dir.path());
    let bad_self = common::synten_cmd(self_dir.path())
        .args(["ortholog", "S", "S", "--quota=1:2"])
        .output()
        .expect("self ortholog asymmetric quota");
    assert_eq!(bad_self.status.code(), Some(2));
    assert!(
        !self_dir.path().join("S.S.anchors").exists(),
        "invalid --quota must fail fast before running stages"
    );
}

#[test]
fn quota_supports_custom_bip_solver_empty_anchors_and_compressed_path_naming() {
    struct FirstOnlySolver;
    impl BipSolver for FirstOnlySolver {
        fn solve(&self, problem: &BipProblem) -> Result<BipSolution, QuotaError> {
            if problem.weights.is_empty() {
                Ok(BipSolution::default())
            } else {
                Ok(BipSolution {
                    selected: vec![0],
                    objective: problem.weights[0],
                })
            }
        }
    }

    let qbed = make_chr_bed("A", &[("Chr1", 20)]);
    let sbed = make_chr_bed("B", &[("Chr1", 20)]);
    let b0 = make_block("A", "Chr1", &[0, 2, 4, 6], "B", "Chr1", &[0, 2, 4, 6]);
    let b1 = make_block(
        "A",
        "Chr1",
        &[10, 12, 14, 16, 18],
        "B",
        "Chr1",
        &[10, 12, 14, 16, 18],
    );

    let cfg = QuotaConfig::new(QuotaRatio::new(1, 1).expect("1:1"));
    let res = quota_screen_blocks_with_solver(&[b0, b1], &qbed, &sbed, &cfg, &FirstOnlySolver)
        .expect("custom solver");
    assert_eq!(res.selected_ids, vec![0]);
    assert_eq!(res.objective, 4);

    // Empty input blocks -> empty output, no error.
    let dir = TempDir::new().expect("tempdir");
    let empty_anchors = dir.path().join("A.B.anchors");
    fs::write(&empty_anchors, "").expect("write empty anchors");
    let mut screen_cfg = cfg;
    screen_cfg.screen = true;
    let (empty_res, ids_path, screened_path) =
        quota_anchors_file(&empty_anchors, &qbed, &sbed, &screen_cfg, None).expect("empty quota");
    assert!(empty_res.selected_ids.is_empty());
    assert_eq!(empty_res.objective, 0);
    assert_eq!(fs::read_to_string(ids_path).expect("read empty ids"), "\n");
    assert_eq!(
        fs::read_to_string(screened_path.expect("screened")).expect("read empty anchors"),
        ""
    );

    // Compressed `.anchors.zst` path naming strips both `.zst` and `.anchors`.
    let (ids, anchors) = default_quota_paths(
        std::path::Path::new("sub/A.B.lifted.anchors.zst"),
        QuotaRatio::new(1, 2).expect("1:2"),
        Some(std::path::Path::new("out")),
    );
    assert_eq!(ids, std::path::PathBuf::from("out/A.B.lifted.1x2"));
    assert_eq!(
        anchors,
        std::path::PathBuf::from("out/A.B.lifted.1x2.anchors")
    );
}

#[test]
fn pure_rust_bip_solver_handles_large_u64_weights_without_overflow_or_unsound_pruning() {
    let solver = PureRustBipSolver;

    // 1) Weights near u64::MAX / 2: sum of all 3 undecided weights exceeds u64::MAX,
    //    which must not overflow/panic while still returning the exact optimum {0, 2}.
    let half = u64::MAX / 2;
    let near_max = BipProblem {
        weights: vec![half, half, half],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 2],
                cap: 1,
            },
        ],
    };
    let sol_near_max = solver.solve(&near_max).expect("solve near u64::MAX / 2");
    assert_solution_feasible(&near_max, &sol_near_max.selected, sol_near_max.objective);
    assert_eq!(sol_near_max.selected, vec![0, 2]);
    assert_eq!(sol_near_max.objective, half * 2);

    // Asymmetric weights near u64::MAX / 2 where selecting {0, 2} beats {1} and tests exact comparison.
    let near_max_asym = BipProblem {
        weights: vec![half, half - 1, half - 2],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 2],
                cap: 1,
            },
        ],
    };
    let sol_asym = solver
        .solve(&near_max_asym)
        .expect("solve asymmetric near u64::MAX / 2");
    assert_solution_feasible(&near_max_asym, &sol_asym.selected, sol_asym.objective);
    assert_eq!(sol_asym.selected, vec![0, 2]);
    assert_eq!(sol_asym.objective, half + (half - 2));

    // Saturating objective when feasible selection itself exceeds u64::MAX: must not panic.
    let saturating = BipProblem {
        weights: vec![half, half, half, half],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1, 2],
                cap: 2,
            },
            BipConstraint {
                vars: vec![2, 3],
                cap: 2,
            },
        ],
    };
    let sol_sat = solver
        .solve(&saturating)
        .expect("solve saturating large weights");
    assert_eq!(sol_sat.objective, u64::MAX);
    assert!(sol_sat.selected.len() >= 3);

    // 2) Weights around 1e13..1e14 where f64 ULP > 1e-7 (~0.002..0.016):
    //    fractional LP relaxation (odd 5-cycle + conflicting edges) must NOT unsoundly prune
    //    the optimal branch when comparing 1-unit weight differences.
    let base: u64 = 100_000_000_000_000; // 1e14, f64 ULP = 1/64 = 0.015625 >> 1e-7
    let cycle5 = BipProblem {
        weights: vec![base + 1, base + 4, base + 2, base + 5, base + 3],
        constraints: vec![
            BipConstraint {
                vars: vec![0, 1],
                cap: 1,
            },
            BipConstraint {
                vars: vec![1, 2],
                cap: 1,
            },
            BipConstraint {
                vars: vec![2, 3],
                cap: 1,
            },
            BipConstraint {
                vars: vec![3, 4],
                cap: 1,
            },
            BipConstraint {
                vars: vec![4, 0],
                cap: 1,
            },
        ],
    };
    let expected_cycle5 = brute_force_optimum(&cycle5);
    let sol_cycle5 = solver.solve(&cycle5).expect("solve 1e14 5-cycle");
    assert_solution_feasible(&cycle5, &sol_cycle5.selected, sol_cycle5.objective);
    assert_eq!(sol_cycle5.objective, expected_cycle5);
    assert_eq!(sol_cycle5.selected, vec![1, 3]);

    // Additional randomized 1e13-scale instances checked against exact brute-force oracle.
    let mut rng = Rng(0x1E13_5EED_9876_5432);
    for case in 0..20 {
        let n = 6 + rng.gen_range(5);
        let m = 4 + rng.gen_range(8);
        let weights: Vec<u64> = (0..n)
            .map(|_| 10_000_000_000_000u64 + (rng.gen_range(50) as u64))
            .collect();
        let mut constraints = Vec::with_capacity(m);
        for _ in 0..m {
            let k = 2 + rng.gen_range(n.min(4) - 1);
            let mut vars = Vec::with_capacity(k);
            for _ in 0..k {
                vars.push(rng.gen_range(n));
            }
            let cap = 1 + (rng.gen_range(2) as u32);
            constraints.push(BipConstraint { vars, cap });
        }
        let problem = BipProblem {
            weights,
            constraints,
        };
        let expected = brute_force_optimum(&problem);
        let sol = solver.solve(&problem).expect("solve 1e13 random BIP");
        assert_solution_feasible(&problem, &sol.selected, sol.objective);
        assert_eq!(
            sol.objective, expected,
            "1e13 case {case}: objective {} != exact optimum {expected}",
            sol.objective
        );
    }
}
