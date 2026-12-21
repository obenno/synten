//! 1D sweep-line overlap constraints and binary integer programming block screening (`QUOTA-ALIGN`).

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use rayon::prelude::*;
use thiserror::Error;

use crate::io::{
    BedIndex, CompressionCodec, IoError, SyntenyBlock, create_writer, read_anchors,
    strip_compression_ext, write_anchors_to_path,
};

/// Default upper-bound rank shrinkage applied to synteny blocks before 1D overlap detection (`--Nm`).
pub const DEFAULT_NM: u32 = 10;

/// Expected subgenome multiplicity ratio `qa:qb` between query genome A and subject genome B.
///
/// Under `QUOTA-ALIGN`, each locus in query genome A (X axis) may be covered by at most `qb`
/// retained blocks (`depth_x = qb`), while each locus in subject genome B (Y axis) may be covered
/// by at most `qa` retained blocks (`depth_y = qa`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QuotaRatio {
    pub qa: u32,
    pub qb: u32,
}

impl QuotaRatio {
    /// Constructs a validated [`QuotaRatio`], requiring `qa >= 1` and `qb >= 1`.
    pub fn new(qa: u32, qb: u32) -> Result<Self, QuotaError> {
        if qa == 0 || qb == 0 {
            return Err(QuotaError::InvalidQuotaRatio {
                value: format!("{qa}:{qb}"),
                reason: "both quota values must be >= 1".to_string(),
            });
        }
        Ok(Self { qa, qb })
    }

    /// Parses a `<qa>:<qb>` string (e.g., `"1:1"`, `"1:2"`, `"2:1"`).
    pub fn parse(raw: &str) -> Result<Self, QuotaError> {
        let mut parts = raw.split(':');
        let (Some(a_str), Some(b_str), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(QuotaError::InvalidQuotaRatio {
                value: raw.to_string(),
                reason: "expected '<qa>:<qb>' with positive integers (e.g. '1:1' or '1:2')"
                    .to_string(),
            });
        };

        if a_str.is_empty()
            || b_str.is_empty()
            || !a_str.bytes().all(|b| b.is_ascii_digit())
            || !b_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(QuotaError::InvalidQuotaRatio {
                value: raw.to_string(),
                reason: "expected '<qa>:<qb>' with positive integers (e.g. '1:1' or '1:2')"
                    .to_string(),
            });
        }

        let qa = a_str
            .parse::<u32>()
            .map_err(|e| QuotaError::InvalidQuotaRatio {
                value: raw.to_string(),
                reason: format!("invalid query quota '{a_str}': {e}"),
            })?;
        let qb = b_str
            .parse::<u32>()
            .map_err(|e| QuotaError::InvalidQuotaRatio {
                value: raw.to_string(),
                reason: format!("invalid subject quota '{b_str}': {e}"),
            })?;
        Self::new(qa, qb)
    }

    /// Returns the filename tag (`"<qa>x<qb>"`, e.g. `"1x1"`, `"1x2"`).
    pub fn file_tag(&self) -> String {
        format!("{}x{}", self.qa, self.qb)
    }

    /// Maximum retained block depth allowed at any locus on query genome A (flipped cap `qb`).
    #[inline]
    pub fn depth_x(&self) -> u32 {
        self.qb
    }

    /// Maximum retained block depth allowed at any locus on subject genome B (flipped cap `qa`).
    #[inline]
    pub fn depth_y(&self) -> u32 {
        self.qa
    }
}

impl fmt::Display for QuotaRatio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.qa, self.qb)
    }
}

impl FromStr for QuotaRatio {
    type Err = QuotaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// Configuration for `QUOTA-ALIGN` overlap constraint generation and BIP screening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaConfig {
    /// Target [`QuotaRatio`] (`qa:qb`).
    pub ratio: QuotaRatio,
    /// Rank shrinkage subtracted from each block's upper bound (`--Nm`, default `10`).
    pub nm: u32,
    /// Whether this run is a Self Comparison (requires `qa == qb` and unions X/Y constraints).
    pub is_self: bool,
    /// Whether file-level entrypoints should also emit `<prefix>.<qa>x<qb>.anchors`.
    pub screen: bool,
}

impl QuotaConfig {
    /// Creates a [`QuotaConfig`] with default `nm = 10`, `is_self = false`, `screen = false`.
    pub fn new(ratio: QuotaRatio) -> Self {
        Self {
            ratio,
            nm: DEFAULT_NM,
            is_self: false,
            screen: false,
        }
    }

    /// Validates semantic constraints (such as `qa == qb` under Self Comparison).
    pub fn validate(&self) -> Result<(), QuotaError> {
        if self.ratio.qa == 0 || self.ratio.qb == 0 {
            return Err(QuotaError::InvalidQuotaRatio {
                value: self.ratio.to_string(),
                reason: "both quota values must be >= 1".to_string(),
            });
        }
        if self.is_self && self.ratio.qa != self.ratio.qb {
            return Err(QuotaError::AsymmetricSelfQuota {
                qa: self.ratio.qa,
                qb: self.ratio.qb,
            });
        }
        Ok(())
    }
}

/// Errors returned by `quota` constraint building, validation, or BIP solving.
#[derive(Debug, Error)]
pub enum QuotaError {
    #[error(transparent)]
    Io(#[from] IoError),
    #[error("invalid --quota value '{value}': {reason}")]
    InvalidQuotaRatio { value: String, reason: String },
    #[error("self comparison requires a symmetric --quota ratio (qa == qb), got {qa}:{qb}")]
    AsymmetricSelfQuota { qa: u32, qb: u32 },
    #[error("invalid BIP problem: {0}")]
    InvalidProblem(String),
    #[error("BIP solver failed: {0}")]
    SolverFailed(String),
}

/// A single linear packing constraint `sum_{j in vars} x_j <= cap` over binary variables `x_j in {0, 1}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BipConstraint {
    pub vars: Vec<usize>,
    pub cap: u32,
}

/// Binary integer programming problem:
///
/// Maximize `sum_j weights[j] * x_j` subject to `sum_{j in c.vars} x_j <= c.cap` and `x_j in {0, 1}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BipProblem {
    pub weights: Vec<u64>,
    pub constraints: Vec<BipConstraint>,
}

impl BipProblem {
    /// Validates that all constraint variable indices are in bounds.
    pub fn validate(&self) -> Result<(), QuotaError> {
        let n = self.weights.len();
        for (idx, c) in self.constraints.iter().enumerate() {
            for &v in &c.vars {
                if v >= n {
                    return Err(QuotaError::InvalidProblem(format!(
                        "constraint {idx} references variable {v}, but problem only has {n} variables"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Optimal solution returned by a [`BipSolver`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BipSolution {
    /// Ascending, deduplicated 0-based indices of variables fixed to `1`.
    pub selected: Vec<usize>,
    /// Exact integer objective value `sum_{j in selected} weights[j]`.
    pub objective: u64,
}

/// Summary statistics collected during `QUOTA-ALIGN` constraint generation and BIP solving.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaStats {
    pub input_block_count: usize,
    pub active_block_count: usize,
    pub x_constraint_count: usize,
    pub y_constraint_count: usize,
    pub total_constraint_count: usize,
    pub selected_block_count: usize,
    pub objective: u64,
}

/// Output of `QUOTA-ALIGN` block screening.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaResult {
    /// Ascending 0-based indices of retained blocks in the input [`SyntenyBlock`] slice.
    pub selected_ids: Vec<usize>,
    /// Retained [`SyntenyBlock`]s in their original input order.
    pub blocks: Vec<SyntenyBlock>,
    /// Exact optimal objective value (`sum_{j in selected_ids} w_j`).
    pub objective: u64,
    pub stats: QuotaStats,
}

struct AxisInterval<'a> {
    chr: &'a str,
    left: i64,
    right: i64,
    block_id: usize,
}

/// Runs JCVI's 1D sweep-line overlap detector (`get_1D_overlap`) on per-chromosome intervals,
/// returning all sorted block-ID cliques whose active depth strictly exceeds `depth`.
///
/// Touching endpoints (`end_A == start_B`) are treated as overlapping because `LEFT (0) < RIGHT (1)`.
fn get_1d_overlap(intervals: &[AxisInterval<'_>], depth: u32) -> BTreeSet<Vec<usize>> {
    if intervals.len() <= depth as usize {
        return BTreeSet::new();
    }

    let mut ends: Vec<(&str, i64, u8, usize)> = Vec::with_capacity(intervals.len() * 2);
    for iv in intervals {
        ends.push((iv.chr, iv.left, 0u8, iv.block_id));
        ends.push((iv.chr, iv.right, 1u8, iv.block_id));
    }
    ends.sort_unstable();

    let mut overlap_set: BTreeSet<Vec<usize>> = BTreeSet::new();
    let mut active: BTreeSet<usize> = BTreeSet::new();
    let mut last_chr: Option<&str> = None;

    for (chr, _pos, kind, block_id) in ends {
        if last_chr != Some(chr) {
            active.clear();
            last_chr = Some(chr);
        }
        if kind == 0 {
            active.insert(block_id);
        } else {
            active.remove(&block_id);
        }
        if active.len() > depth as usize {
            overlap_set.insert(active.iter().copied().collect());
        }
    }

    overlap_set
}

/// Shrinks an interval's upper bound by `nm` using signed arithmetic, swapping if `max < min`.
#[inline]
fn shrink_upper_bound(min_rank: u32, max_rank: u32, nm: u32) -> (i64, i64) {
    let mut lo = i64::from(min_rank);
    let mut hi = i64::from(max_rank) - i64::from(nm);
    if hi < lo {
        std::mem::swap(&mut lo, &mut hi);
    }
    (lo, hi)
}

/// Builds the `QUOTA-ALIGN` [`BipProblem`] from synteny blocks and BED gene ranks.
///
/// Variables are 0-based indices into `blocks`. Empty or BED-unmatched blocks receive weight `0`
/// and contribute no intervals.
pub fn build_quota_problem(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &QuotaConfig,
) -> Result<(BipProblem, QuotaStats), QuotaError> {
    config.validate()?;
    let sbed = if config.is_self { qbed } else { sbed };

    let mut weights = vec![0u64; blocks.len()];
    let mut x_intervals: Vec<AxisInterval<'_>> = Vec::with_capacity(blocks.len());
    let mut y_intervals: Vec<AxisInterval<'_>> = Vec::with_capacity(blocks.len());
    let mut active_block_count = 0usize;

    let mut q_unique: HashSet<u32> = HashSet::new();
    let mut s_unique: HashSet<u32> = HashSet::new();

    for (block_id, block) in blocks.iter().enumerate() {
        q_unique.clear();
        s_unique.clear();

        let mut xchr: Option<&str> = None;
        let mut ychr: Option<&str> = None;
        let mut xmin = u32::MAX;
        let mut xmax = 0u32;
        let mut ymin = u32::MAX;
        let mut ymax = 0u32;

        for anchor in &block.anchors {
            let (Some(qgene), Some(sgene)) = (qbed.get(&anchor.query), sbed.get(&anchor.subject))
            else {
                continue;
            };
            let qr = qgene.rank.0;
            let sr = sgene.rank.0;
            if xchr.is_none() {
                xchr = Some(qgene.seqid.as_str());
                ychr = Some(sgene.seqid.as_str());
            }
            q_unique.insert(qr);
            s_unique.insert(sr);
            xmin = xmin.min(qr);
            xmax = xmax.max(qr);
            ymin = ymin.min(sr);
            ymax = ymax.max(sr);
        }

        let weight = q_unique.len().min(s_unique.len()) as u64;
        if weight == 0 {
            continue;
        }
        let (Some(xchr), Some(ychr)) = (xchr, ychr) else {
            continue;
        };

        weights[block_id] = weight;
        active_block_count += 1;

        let (x_left, x_right) = shrink_upper_bound(xmin, xmax, config.nm);
        let (y_left, y_right) = shrink_upper_bound(ymin, ymax, config.nm);
        x_intervals.push(AxisInterval {
            chr: xchr,
            left: x_left,
            right: x_right,
            block_id,
        });
        y_intervals.push(AxisInterval {
            chr: ychr,
            left: y_left,
            right: y_right,
            block_id,
        });
    }

    let depth_x = config.ratio.depth_x();
    let depth_y = config.ratio.depth_y();

    let cx = get_1d_overlap(&x_intervals, depth_x);
    let cy = get_1d_overlap(&y_intervals, depth_y);
    let x_constraint_count = cx.len();
    let y_constraint_count = cy.len();

    let constraints: Vec<BipConstraint> = if config.is_self {
        // Under Self Comparison, `qa == qb` (validated above) and X/Y cliques are unioned.
        let mut merged = cx;
        merged.extend(cy);
        merged
            .into_iter()
            .map(|vars| BipConstraint {
                vars,
                cap: config.ratio.qa,
            })
            .collect()
    } else {
        let mut all = Vec::with_capacity(cx.len() + cy.len());
        for vars in cx {
            all.push(BipConstraint { vars, cap: depth_x });
        }
        for vars in cy {
            all.push(BipConstraint { vars, cap: depth_y });
        }
        all
    };

    let stats = QuotaStats {
        input_block_count: blocks.len(),
        active_block_count,
        x_constraint_count,
        y_constraint_count,
        total_constraint_count: constraints.len(),
        selected_block_count: 0,
        objective: 0,
    };

    Ok((
        BipProblem {
            weights,
            constraints,
        },
        stats,
    ))
}

/// Screens in-memory [`SyntenyBlock`]s under `QUOTA-ALIGN` using the default [`PureRustBipSolver`].
pub fn quota_screen_blocks(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &QuotaConfig,
) -> Result<QuotaResult, QuotaError> {
    quota_screen_blocks_with_solver(blocks, qbed, sbed, config, &PureRustBipSolver)
}

/// Screens in-memory [`SyntenyBlock`]s under `QUOTA-ALIGN` using a caller-supplied [`BipSolver`].
pub fn quota_screen_blocks_with_solver<S: BipSolver>(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &QuotaConfig,
    solver: &S,
) -> Result<QuotaResult, QuotaError> {
    let (problem, mut stats) = build_quota_problem(blocks, qbed, sbed, config)?;
    let solution = solver.solve(&problem)?;

    let selected_blocks: Vec<SyntenyBlock> = solution
        .selected
        .iter()
        .map(|&idx| blocks[idx].clone())
        .collect();

    stats.selected_block_count = solution.selected.len();
    stats.objective = solution.objective;

    Ok(QuotaResult {
        selected_ids: solution.selected,
        blocks: selected_blocks,
        objective: solution.objective,
        stats,
    })
}

/// Computes the default `<prefix>.<qa>x<qb>` and `<prefix>.<qa>x<qb>.anchors` output paths
/// for an input `.anchors` path.
pub fn default_quota_paths(
    anchors_path: &Path,
    ratio: QuotaRatio,
    out_dir: Option<&Path>,
) -> (PathBuf, PathBuf) {
    let stripped = strip_compression_ext(anchors_path);
    let prefix = if stripped.extension().and_then(|e| e.to_str()) == Some("anchors") {
        stripped.with_extension("")
    } else {
        stripped
    };

    let tag = ratio.file_tag();
    let mut ids_os = prefix.as_os_str().to_os_string();
    ids_os.push(".");
    ids_os.push(&tag);
    let mut ids_path = PathBuf::from(ids_os);

    let mut anchors_os = ids_path.as_os_str().to_os_string();
    anchors_os.push(".anchors");
    let mut screened_path = PathBuf::from(anchors_os);

    if let Some(dir) = out_dir {
        if let Some(name) = ids_path.file_name() {
            ids_path = dir.join(name);
        }
        if let Some(name) = screened_path.file_name() {
            screened_path = dir.join(name);
        }
    }

    (ids_path, screened_path)
}

/// Writes ascending 0-based selected block IDs as a single comma-separated line (`0,2,3\n`).
pub fn write_quota_ids<P: AsRef<Path>>(path: P, selected_ids: &[usize]) -> Result<(), IoError> {
    let path = path.as_ref();
    let mut writer = create_writer(path, CompressionCodec::None)?;
    let line = selected_ids
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    writeln!(writer, "{line}").map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Runs `QUOTA-ALIGN` on an `.anchors` file, writing the selected block IDs to `ids_path`
/// and optionally writing the screened `.anchors` file to `screened_anchors_path`.
pub fn quota_anchors_to_paths(
    anchors_path: &Path,
    ids_path: &Path,
    screened_anchors_path: Option<&Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &QuotaConfig,
) -> Result<QuotaResult, QuotaError> {
    config.validate()?;
    let blocks = read_anchors(anchors_path)?;
    let result = quota_screen_blocks(&blocks, qbed, sbed, config)?;
    write_quota_ids(ids_path, &result.selected_ids)?;
    if let Some(screened_path) = screened_anchors_path {
        write_anchors_to_path(screened_path, &result.blocks)?;
    }
    Ok(result)
}

/// Runs `QUOTA-ALIGN` on an `.anchors` file using default JCVI output naming:
/// `<prefix>.<qa>x<qb>` and (when `config.screen` is true) `<prefix>.<qa>x<qb>.anchors`.
pub fn quota_anchors_file(
    anchors_path: &Path,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &QuotaConfig,
    out_dir: Option<&Path>,
) -> Result<(QuotaResult, PathBuf, Option<PathBuf>), QuotaError> {
    let (ids_path, screened_path) = default_quota_paths(anchors_path, config.ratio, out_dir);
    let screened_opt = if config.screen {
        Some(screened_path.as_path())
    } else {
        None
    };
    let result = quota_anchors_to_paths(anchors_path, &ids_path, screened_opt, qbed, sbed, config)?;
    let returned_screened = if config.screen {
        Some(screened_path)
    } else {
        None
    };
    Ok((result, ids_path, returned_screened))
}

/// Internal solver abstraction for `QUOTA-ALIGN` binary integer programming.
pub trait BipSolver: Send + Sync {
    fn solve(&self, problem: &BipProblem) -> Result<BipSolution, QuotaError>;
}

/// Default pure-Rust exact [`BipSolver`] using presolve, dominance elimination,
/// connected-component decomposition, and branch-and-bound with a bounded-variable
/// primal simplex LP relaxation and sound weak-duality pruning.
#[derive(Debug, Clone, Copy, Default)]
pub struct PureRustBipSolver;

impl BipSolver for PureRustBipSolver {
    fn solve(&self, problem: &BipProblem) -> Result<BipSolution, QuotaError> {
        problem.validate()?;
        if problem.weights.is_empty() {
            return Ok(BipSolution::default());
        }

        let n = problem.weights.len();
        let mut forced_zero = vec![false; n];
        for (j, &w) in problem.weights.iter().enumerate() {
            if w == 0 {
                forced_zero[j] = true;
            }
        }

        let mut cleaned_constraints: Vec<BipConstraint> =
            Vec::with_capacity(problem.constraints.len());
        for c in &problem.constraints {
            let mut vars = c.vars.clone();
            vars.sort_unstable();
            vars.dedup();
            if c.cap == 0 {
                for &v in &vars {
                    forced_zero[v] = true;
                }
                continue;
            }
            cleaned_constraints.push(BipConstraint { vars, cap: c.cap });
        }

        // Map surviving active variables to compact 0..active_n indices in ascending original order.
        let mut orig_to_active = vec![usize::MAX; n];
        let mut active_to_orig = Vec::with_capacity(n);
        let mut active_weights = Vec::with_capacity(n);
        for (orig_j, &w) in problem.weights.iter().enumerate() {
            if !forced_zero[orig_j] {
                orig_to_active[orig_j] = active_to_orig.len();
                active_to_orig.push(orig_j);
                active_weights.push(w);
            }
        }

        let mut compact_constraints: Vec<BipConstraint> = Vec::new();
        for c in cleaned_constraints {
            let mut vars: Vec<usize> = c
                .vars
                .into_iter()
                .filter_map(|v| {
                    let mapped = orig_to_active[v];
                    if mapped == usize::MAX {
                        None
                    } else {
                        Some(mapped)
                    }
                })
                .collect();
            vars.sort_unstable();
            vars.dedup();
            if vars.len() > c.cap as usize {
                compact_constraints.push(BipConstraint { vars, cap: c.cap });
            }
        }

        let selected_local = solve_reduced(&active_weights, &compact_constraints);
        let mut selected: Vec<usize> = selected_local
            .into_iter()
            .map(|local_j| active_to_orig[local_j])
            .collect();
        selected.sort_unstable();
        let objective = selected.iter().map(|&j| problem.weights[j]).sum();
        Ok(BipSolution {
            selected,
            objective,
        })
    }
}

/// Removes duplicate and subset-dominated constraints:
/// if `C_a` is a subset of `C_b` and `cap_a >= cap_b`, `C_a` is strictly redundant.
fn presolve_constraints(n_vars: usize, constraints: &[BipConstraint]) -> Vec<BipConstraint> {
    if constraints.is_empty() {
        return Vec::new();
    }

    // Filter non-trivial constraints (`|vars| > cap`) and sort by length desc, cap asc, vars lex.
    let mut cands: Vec<BipConstraint> = constraints
        .iter()
        .filter(|c| c.cap > 0 && c.vars.len() > c.cap as usize)
        .cloned()
        .collect();

    cands.sort_by(|a, b| {
        b.vars
            .len()
            .cmp(&a.vars.len())
            .then_with(|| a.cap.cmp(&b.cap))
            .then_with(|| a.vars.cmp(&b.vars))
    });

    let mut kept: Vec<BipConstraint> = Vec::with_capacity(cands.len());
    let mut var_to_kept: Vec<Vec<usize>> = vec![Vec::new(); n_vars];

    for c in cands {
        // Pick the variable in `c.vars` appearing in the fewest already-kept constraints.
        let mut min_var = c.vars[0];
        let mut min_len = var_to_kept[min_var].len();
        for &v in &c.vars[1..] {
            let l = var_to_kept[v].len();
            if l < min_len {
                min_len = l;
                min_var = v;
                if min_len == 0 {
                    break;
                }
            }
        }

        let mut dominated = false;
        if min_len > 0 {
            for &k_idx in &var_to_kept[min_var] {
                let k = &kept[k_idx];
                if k.cap <= c.cap && is_sorted_subset(&c.vars, &k.vars) {
                    dominated = true;
                    break;
                }
            }
        }

        if !dominated {
            let idx = kept.len();
            for &v in &c.vars {
                var_to_kept[v].push(idx);
            }
            kept.push(c);
        }
    }

    // Canonical order for determinism: sort by (vars, cap).
    kept.sort_by(|a, b| a.vars.cmp(&b.vars).then_with(|| a.cap.cmp(&b.cap)));
    kept
}

#[inline]
fn is_sorted_subset(sub: &[usize], sup: &[usize]) -> bool {
    if sub.len() > sup.len() {
        return false;
    }
    let mut j = 0usize;
    for &x in sub {
        while j < sup.len() && sup[j] < x {
            j += 1;
        }
        if j == sup.len() || sup[j] != x {
            return false;
        }
        j += 1;
    }
    true
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            if ra < rb {
                self.parent[rb] = ra;
            } else {
                self.parent[ra] = rb;
            }
        }
    }
}

/// Presolves free variables, removes dominated constraints, decomposes into connected components,
/// and solves each component exactly. Returns selected variable indices (ascending).
fn solve_reduced(weights: &[u64], constraints: &[BipConstraint]) -> Vec<usize> {
    let n = weights.len();
    if n == 0 {
        return Vec::new();
    }

    let kept = presolve_constraints(n, constraints);
    if kept.is_empty() {
        return (0..n).collect();
    }

    // Identify degree-0 variables (free to select immediately) and build connected components.
    let mut degree = vec![0usize; n];
    let mut uf = UnionFind::new(n);
    for c in &kept {
        let first = c.vars[0];
        degree[first] += 1;
        for &v in &c.vars[1..] {
            degree[v] += 1;
            uf.union(first, v);
        }
    }

    let mut selected = Vec::new();
    let mut root_to_comp = vec![usize::MAX; n];
    let mut comp_vars: Vec<Vec<usize>> = Vec::new();

    for (v, &deg) in degree.iter().enumerate() {
        if deg == 0 {
            selected.push(v);
            continue;
        }
        let root = uf.find(v);
        let cid = if root_to_comp[root] == usize::MAX {
            let id = comp_vars.len();
            root_to_comp[root] = id;
            comp_vars.push(Vec::new());
            id
        } else {
            root_to_comp[root]
        };
        comp_vars[cid].push(v);
    }

    let mut comp_constraints: Vec<Vec<BipConstraint>> = vec![Vec::new(); comp_vars.len()];
    let mut var_to_local = vec![0usize; n];
    for vars in &comp_vars {
        for (local_idx, &v) in vars.iter().enumerate() {
            var_to_local[v] = local_idx;
        }
    }
    for c in kept {
        let cid = root_to_comp[uf.find(c.vars[0])];
        let local_vars: Vec<usize> = c.vars.iter().map(|&v| var_to_local[v]).collect();
        comp_constraints[cid].push(BipConstraint {
            vars: local_vars,
            cap: c.cap,
        });
    }

    let component_inputs: Vec<(Vec<usize>, Vec<u64>, Vec<BipConstraint>)> = comp_vars
        .into_iter()
        .zip(comp_constraints)
        .map(|(vars, cons)| {
            let w: Vec<u64> = vars.iter().map(|&v| weights[v]).collect();
            (vars, w, cons)
        })
        .collect();

    let total_comp_vars: usize = component_inputs.iter().map(|(vars, _, _)| vars.len()).sum();
    let comp_solutions: Vec<Vec<usize>> = if component_inputs.len() > 1 && total_comp_vars >= 32 {
        component_inputs
            .par_iter()
            .map(|(vars, w, cons)| {
                let local_sel = solve_connected_component(w, cons);
                local_sel.into_iter().map(|lj| vars[lj]).collect()
            })
            .collect()
    } else {
        component_inputs
            .iter()
            .map(|(vars, w, cons)| {
                let local_sel = solve_connected_component(w, cons);
                local_sel.into_iter().map(|lj| vars[lj]).collect()
            })
            .collect()
    };

    for comp_sel in comp_solutions {
        selected.extend(comp_sel);
    }
    selected.sort_unstable();
    selected
}

/// Compares two binary selection masks of length `n` by deterministic tie-breaking:
/// prefers selecting lower-indexed variables first (lexicographically largest bitvector).
fn is_lex_better(cand: &[bool], best: &[bool]) -> bool {
    for (&a, &b) in cand.iter().zip(best.iter()) {
        if a != b {
            return a;
        }
    }
    false
}

struct ComponentContext<'a> {
    weights: &'a [u64],
    constraints: &'a [BipConstraint],
    var_to_cons: Vec<Vec<usize>>,
    best_obj: u64,
    best_mask: Vec<bool>,
}

impl<'a> ComponentContext<'a> {
    fn new(weights: &'a [u64], constraints: &'a [BipConstraint]) -> Self {
        let n = weights.len();
        let mut var_to_cons = vec![Vec::new(); n];
        for (ci, c) in constraints.iter().enumerate() {
            for &v in &c.vars {
                var_to_cons[v].push(ci);
            }
        }
        Self {
            weights,
            constraints,
            var_to_cons,
            best_obj: 0,
            best_mask: vec![false; n],
        }
    }

    fn try_update_incumbent(&mut self, cand_mask: &[bool]) {
        let obj: u64 = cand_mask
            .iter()
            .enumerate()
            .filter_map(|(j, &sel)| if sel { Some(self.weights[j]) } else { None })
            .sum();
        if obj > self.best_obj
            || (obj == self.best_obj && is_lex_better(cand_mask, &self.best_mask))
        {
            // Verify feasibility explicitly as a soundness invariant.
            for c in self.constraints {
                let used: usize = c.vars.iter().filter(|&&v| cand_mask[v]).count();
                if used > c.cap as usize {
                    return;
                }
            }
            self.best_obj = obj;
            self.best_mask.copy_from_slice(cand_mask);
        }
    }

    fn seed_greedy_incumbents(&mut self) {
        let n = self.weights.len();
        let mut order: Vec<usize> = (0..n).collect();

        // Strategy 1: weight descending, tie-break lowest index.
        order.sort_by(|&a, &b| {
            self.weights[b]
                .cmp(&self.weights[a])
                .then_with(|| a.cmp(&b))
        });
        self.run_greedy_and_local_search(&order);

        // Strategy 2: weight / degree descending.
        order.sort_by(|&a, &b| {
            let da = self.var_to_cons[a].len().max(1) as f64;
            let db = self.var_to_cons[b].len().max(1) as f64;
            let sa = (self.weights[a] as f64) / da;
            let sb = (self.weights[b] as f64) / db;
            sb.total_cmp(&sa)
                .then_with(|| self.weights[b].cmp(&self.weights[a]))
                .then_with(|| a.cmp(&b))
        });
        self.run_greedy_and_local_search(&order);

        // Strategy 3: scarcity-weighted density `w_j / sum_{i ni j} (1 / cap_i)`.
        let scarcity: Vec<f64> = (0..n)
            .map(|v| {
                let s: f64 = self.var_to_cons[v]
                    .iter()
                    .map(|&ci| 1.0 / (self.constraints[ci].cap as f64))
                    .sum();
                if s > 0.0 {
                    (self.weights[v] as f64) / s
                } else {
                    self.weights[v] as f64
                }
            })
            .collect();
        order.sort_by(|&a, &b| {
            scarcity[b]
                .total_cmp(&scarcity[a])
                .then_with(|| self.weights[b].cmp(&self.weights[a]))
                .then_with(|| a.cmp(&b))
        });
        self.run_greedy_and_local_search(&order);
    }

    fn run_greedy_and_local_search(&mut self, order: &[usize]) {
        let n = self.weights.len();
        let mut rem_cap: Vec<u32> = self.constraints.iter().map(|c| c.cap).collect();
        let mut mask = vec![false; n];

        for &v in order {
            if self.var_to_cons[v].iter().all(|&ci| rem_cap[ci] >= 1) {
                mask[v] = true;
                for &ci in &self.var_to_cons[v] {
                    rem_cap[ci] -= 1;
                }
            }
        }

        // Single-pass 1-for-k deterministic local improvement.
        for _ in 0..2 {
            let mut improved = false;
            for &v in order {
                if mask[v] {
                    continue;
                }
                // Find tight constraints (`rem_cap == 0`) blocking `v`.
                let mut to_drop: Vec<usize> = Vec::new();
                let mut drop_weight = 0u64;
                let mut possible = true;
                for &ci in &self.var_to_cons[v] {
                    if rem_cap[ci] == 0 {
                        // Already covered if one of `to_drop` is in `ci`?
                        let already_freed = to_drop
                            .iter()
                            .any(|&d| self.constraints[ci].vars.binary_search(&d).is_ok());
                        if already_freed {
                            continue;
                        }
                        // Pick the lowest-weight currently selected variable in constraint `ci`.
                        let victim = self.constraints[ci]
                            .vars
                            .iter()
                            .copied()
                            .filter(|&u| mask[u])
                            .min_by(|&a, &b| {
                                self.weights[a]
                                    .cmp(&self.weights[b])
                                    .then_with(|| b.cmp(&a))
                            });
                        if let Some(u) = victim {
                            drop_weight = drop_weight.saturating_add(self.weights[u]);
                            to_drop.push(u);
                            if drop_weight >= self.weights[v] {
                                possible = false;
                                break;
                            }
                        } else {
                            possible = false;
                            break;
                        }
                    }
                }
                if possible && self.weights[v] > drop_weight {
                    for u in to_drop {
                        mask[u] = false;
                        for &ci in &self.var_to_cons[u] {
                            rem_cap[ci] += 1;
                        }
                    }
                    mask[v] = true;
                    for &ci in &self.var_to_cons[v] {
                        rem_cap[ci] -= 1;
                    }
                    improved = true;
                }
            }
            if !improved {
                break;
            }
        }

        self.try_update_incumbent(&mask);
    }
}

fn solve_connected_component(weights: &[u64], constraints: &[BipConstraint]) -> Vec<usize> {
    let n = weights.len();
    let mut ctx = ComponentContext::new(weights, constraints);
    ctx.seed_greedy_incumbents();

    // State per variable: None = undecided, Some(true) = fixed 1, Some(false) = fixed 0.
    let fixed = vec![None; n];
    let rem_cap: Vec<u32> = constraints.iter().map(|c| c.cap).collect();
    branch_and_bound(&mut ctx, fixed, rem_cap, 0);

    ctx.best_mask
        .into_iter()
        .enumerate()
        .filter_map(|(j, sel)| if sel { Some(j) } else { None })
        .collect()
}

fn branch_and_bound(
    ctx: &mut ComponentContext<'_>,
    mut fixed: Vec<Option<bool>>,
    mut rem_cap: Vec<u32>,
    mut fixed_obj: u64,
) {
    // Iterative constraint propagation:
    // 1. Any constraint with rem_cap == 0 forces all its undecided vars to 0.
    // 2. Any undecided variable belonging only to already-satisfied constraints (`undecided <= rem_cap`) is forced to 1.
    loop {
        let mut changed = false;

        for (ci, c) in ctx.constraints.iter().enumerate() {
            if rem_cap[ci] == 0 {
                for &v in &c.vars {
                    if fixed[v].is_none() {
                        fixed[v] = Some(false);
                        changed = true;
                    }
                }
            }
        }

        // Count undecided variables per constraint to detect redundant constraints.
        let mut active_constraint = vec![false; ctx.constraints.len()];
        for (ci, c) in ctx.constraints.iter().enumerate() {
            if rem_cap[ci] == 0 {
                continue;
            }
            let undec_count = c.vars.iter().filter(|&&v| fixed[v].is_none()).count();
            if undec_count > rem_cap[ci] as usize {
                active_constraint[ci] = true;
            }
        }

        // Force degree-0 undecided variables to 1.
        for v in 0..ctx.weights.len() {
            if fixed[v].is_some() {
                continue;
            }
            let in_any_active = ctx.var_to_cons[v].iter().any(|&ci| active_constraint[ci]);
            if !in_any_active {
                fixed[v] = Some(true);
                fixed_obj = fixed_obj.saturating_add(ctx.weights[v]);
                for &ci in &ctx.var_to_cons[v] {
                    debug_assert!(rem_cap[ci] >= 1);
                    rem_cap[ci] -= 1;
                }
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    // Collect remaining undecided variables and active constraints.
    let undecided_vars: Vec<usize> = (0..ctx.weights.len())
        .filter(|&v| fixed[v].is_none())
        .collect();

    if undecided_vars.is_empty() {
        let mask: Vec<bool> = fixed.into_iter().map(|s| s.unwrap_or(false)).collect();
        ctx.try_update_incumbent(&mask);
        return;
    }

    // Quick trivial sum upper bound before allocating LP structures.
    let undecided_weight_sum: u64 = undecided_vars.iter().map(|&v| ctx.weights[v]).sum();
    if fixed_obj.saturating_add(undecided_weight_sum) <= ctx.best_obj {
        return;
    }

    // Build compact subproblem for the remaining undecided variables.
    let p = undecided_vars.len();
    let mut global_to_sub = vec![usize::MAX; ctx.weights.len()];
    for (sub_j, &v) in undecided_vars.iter().enumerate() {
        global_to_sub[v] = sub_j;
    }
    let sub_weights: Vec<u64> = undecided_vars.iter().map(|&v| ctx.weights[v]).collect();
    let mut sub_constraints: Vec<BipConstraint> = Vec::new();
    for (ci, c) in ctx.constraints.iter().enumerate() {
        if rem_cap[ci] == 0 {
            continue;
        }
        let vars: Vec<usize> = c
            .vars
            .iter()
            .filter_map(|&v| {
                let s = global_to_sub[v];
                if s == usize::MAX { None } else { Some(s) }
            })
            .collect();
        if vars.len() > rem_cap[ci] as usize {
            sub_constraints.push(BipConstraint {
                vars,
                cap: rem_cap[ci],
            });
        }
    }
    let sub_constraints = presolve_constraints(p, &sub_constraints);

    // If the remaining subproblem disconnected into multiple components, solve them independently!
    if p >= 8 && sub_constraints.len() >= 2 {
        let mut uf = UnionFind::new(p);
        for c in &sub_constraints {
            let first = c.vars[0];
            for &v in &c.vars[1..] {
                uf.union(first, v);
            }
        }
        let first_root = uf.find(0);
        let disconnected = (1..p).any(|v| uf.find(v) != first_root);
        if disconnected {
            let sub_sel = solve_reduced(&sub_weights, &sub_constraints);
            let mut mask: Vec<bool> = fixed.iter().map(|s| s.unwrap_or(false)).collect();
            for sj in sub_sel {
                mask[undecided_vars[sj]] = true;
            }
            ctx.try_update_incumbent(&mask);
            return;
        }
    }

    // Solve LP relaxation via bounded-variable primal simplex and compute sound Weak Duality bound.
    let lp = solve_lp_relaxation(&sub_weights, &sub_constraints);
    let dual_upper = if lp.dual_bound.is_finite() && lp.dual_bound < (u64::MAX as f64) {
        fixed_obj.saturating_add((lp.dual_bound + 1e-7).floor().max(0.0) as u64)
    } else {
        u64::MAX
    };
    if dual_upper <= ctx.best_obj {
        return;
    }

    // Try LP-guided rounding heuristic (and fast-path exactness check when LP solution is integral).
    let lp_is_integral =
        lp.x.iter()
            .all(|&val| val <= 1e-6 || (1.0 - val).abs() <= 1e-6);

    if lp_is_integral {
        let mut cand_mask: Vec<bool> = fixed.iter().map(|s| s.unwrap_or(false)).collect();
        let mut feasible = true;
        for c in &sub_constraints {
            let used = c.vars.iter().filter(|&&sj| lp.x[sj] >= 0.5).count();
            if used > c.cap as usize {
                feasible = false;
                break;
            }
        }
        if feasible {
            let mut sub_obj = 0u64;
            for (sj, &val) in lp.x.iter().enumerate() {
                if val >= 0.5 {
                    cand_mask[undecided_vars[sj]] = true;
                    sub_obj = sub_obj.saturating_add(sub_weights[sj]);
                }
            }
            ctx.try_update_incumbent(&cand_mask);
            if fixed_obj.saturating_add(sub_obj) >= dual_upper {
                return;
            }
        }
    } else {
        // Fractional LP solution: run fast greedy rounding guided by LP values to tighten incumbent.
        let mut round_order: Vec<usize> = (0..p).collect();
        round_order.sort_by(|&a, &b| {
            lp.x[b]
                .total_cmp(&lp.x[a])
                .then_with(|| sub_weights[b].cmp(&sub_weights[a]))
                .then_with(|| a.cmp(&b))
        });
        let mut cand_mask: Vec<bool> = fixed.iter().map(|s| s.unwrap_or(false)).collect();
        let mut tmp_cap = rem_cap.clone();
        for sj in round_order {
            let gv = undecided_vars[sj];
            if ctx.var_to_cons[gv].iter().all(|&ci| tmp_cap[ci] >= 1) {
                cand_mask[gv] = true;
                for &ci in &ctx.var_to_cons[gv] {
                    tmp_cap[ci] -= 1;
                }
            }
        }
        ctx.try_update_incumbent(&cand_mask);
        if dual_upper <= ctx.best_obj {
            return;
        }
    }

    // Choose branching variable: prefer most fractional (`|x - 0.5|` minimal), tie-break by weight desc,
    // degree desc, lowest variable index.
    let mut sub_deg = vec![0usize; p];
    for c in &sub_constraints {
        for &sj in &c.vars {
            sub_deg[sj] += 1;
        }
    }
    let branch_sub = (0..p)
        .min_by(|&a, &b| {
            let fa = lp.x[a] > 1e-4 && lp.x[a] < 1.0 - 1e-4;
            let fb = lp.x[b] > 1e-4 && lp.x[b] < 1.0 - 1e-4;
            fb.cmp(&fa)
                .then_with(|| {
                    if fa && fb {
                        (lp.x[a] - 0.5).abs().total_cmp(&(lp.x[b] - 0.5).abs())
                    } else {
                        Ordering::Equal
                    }
                })
                .then_with(|| sub_weights[b].cmp(&sub_weights[a]))
                .then_with(|| sub_deg[b].cmp(&sub_deg[a]))
                .then_with(|| a.cmp(&b))
        })
        .expect("undecided_vars is non-empty");
    let branch_var = undecided_vars[branch_sub];

    // Branch 1: `x[branch_var] = 1` first (prefers lower-index blocks on tied optima & tighter propagation).
    if ctx.var_to_cons[branch_var]
        .iter()
        .all(|&ci| rem_cap[ci] >= 1)
    {
        let mut fixed_one = fixed.clone();
        let mut cap_one = rem_cap.clone();
        fixed_one[branch_var] = Some(true);
        for &ci in &ctx.var_to_cons[branch_var] {
            cap_one[ci] -= 1;
        }
        branch_and_bound(
            ctx,
            fixed_one,
            cap_one,
            fixed_obj.saturating_add(ctx.weights[branch_var]),
        );
    }

    // Re-check dual bound before exploring the 0-branch.
    if dual_upper <= ctx.best_obj {
        return;
    }

    // Branch 2: `x[branch_var] = 0`.
    fixed[branch_var] = Some(false);
    branch_and_bound(ctx, fixed, rem_cap, fixed_obj);
}

struct LpRelaxation {
    x: Vec<f64>,
    dual_bound: f64,
}

/// Bounded-variable primal simplex solver for packing LPs:
/// `max sum w_j x_j` s.t. `sum_{j in C_i} x_j <= cap_i`, `0 <= x_j <= 1`.
///
/// Since `cap_i >= 1`, the all-slack basis (`x = 0`) is immediately primal feasible (no Phase I).
/// Returns primal vector `x` and a mathematically sound weak-duality upper bound `dual_bound`.
fn solve_lp_relaxation(weights: &[u64], constraints: &[BipConstraint]) -> LpRelaxation {
    const OPT_EPS: f64 = 1e-9;
    const PIVOT_EPS: f64 = 1e-10;
    const RATIO_EPS: f64 = 1e-11;
    const ZERO_EPS: f64 = 1e-14;

    let p = weights.len();
    let q = constraints.len();
    if q == 0 {
        let sum: f64 = weights.iter().map(|&w| w as f64).sum();
        return LpRelaxation {
            x: vec![1.0; p],
            dual_bound: sum,
        };
    }

    let ncols = p + q;
    let mut tab = vec![0.0f64; q * ncols];
    let mut rhs = vec![0.0f64; q];
    let mut basis = vec![0usize; q];
    let mut rc = vec![0.0f64; ncols];
    let mut at_upper = vec![false; ncols];
    let mut is_basic = vec![false; ncols];

    for (j, &w) in weights.iter().enumerate() {
        rc[j] = w as f64;
    }
    for (i, c) in constraints.iter().enumerate() {
        let row = i * ncols;
        for &v in &c.vars {
            tab[row + v] = 1.0;
        }
        tab[row + p + i] = 1.0;
        rhs[i] = c.cap as f64;
        basis[i] = p + i;
        is_basic[p + i] = true;
    }

    let max_iters = (p + q).max(64).saturating_mul(30);
    let mut degenerate_streak = 0usize;
    let mut nz_cols: Vec<usize> = Vec::with_capacity(ncols);

    for _iter in 0..max_iters {
        let use_bland = degenerate_streak > 20;

        // Pricing: choose entering non-basic column.
        let mut enter: Option<(usize, f64)> = None;
        let mut best_gain = OPT_EPS;
        for col in 0..ncols {
            if is_basic[col] {
                continue;
            }
            if !at_upper[col] {
                if rc[col] > OPT_EPS {
                    if use_bland {
                        enter = Some((col, 1.0));
                        break;
                    }
                    if rc[col] > best_gain {
                        best_gain = rc[col];
                        enter = Some((col, 1.0));
                    }
                }
            } else if rc[col] < -OPT_EPS {
                let gain = -rc[col];
                if use_bland {
                    enter = Some((col, -1.0));
                    break;
                }
                if gain > best_gain {
                    best_gain = gain;
                    enter = Some((col, -1.0));
                }
            }
        }

        let Some((k, dir)) = enter else {
            break;
        };

        // Ratio test over all rows and entering variable's own bound `[0, 1]`.
        let mut best_theta = if k < p { 1.0 } else { f64::INFINITY };
        let mut leave_row: Option<usize> = None;
        let mut leave_at_upper = false;
        let mut leave_var = usize::MAX;

        for i in 0..q {
            let d = dir * tab[i * ncols + k];
            if d > PIVOT_EPS {
                let theta = rhs[i].max(0.0) / d;
                let better = if leave_row.is_none() && k < p {
                    // Prefer bound flip when ratio ties 1.0.
                    theta < 1.0 - 1e-12
                } else {
                    theta < best_theta - RATIO_EPS
                        || ((theta - best_theta).abs() <= RATIO_EPS && basis[i] < leave_var)
                };
                if better {
                    best_theta = theta;
                    leave_row = Some(i);
                    leave_at_upper = false;
                    leave_var = basis[i];
                }
            } else if d < -PIVOT_EPS && basis[i] < p {
                let theta = (1.0 - rhs[i]).max(0.0) / (-d);
                let better = if leave_row.is_none() && k < p {
                    theta < 1.0 - 1e-12
                } else {
                    theta < best_theta - RATIO_EPS
                        || ((theta - best_theta).abs() <= RATIO_EPS && basis[i] < leave_var)
                };
                if better {
                    best_theta = theta;
                    leave_row = Some(i);
                    leave_at_upper = true;
                    leave_var = basis[i];
                }
            }
        }

        if !best_theta.is_finite() {
            break;
        }

        if best_theta <= 1e-11 {
            degenerate_streak += 1;
        } else {
            degenerate_streak = 0;
        }

        // Update primal basic values along step `best_theta`.
        for (i, rhs_val) in rhs.iter_mut().enumerate() {
            let d = dir * tab[i * ncols + k];
            if d.abs() > ZERO_EPS {
                *rhs_val -= d * best_theta;
                if *rhs_val < 0.0 && *rhs_val > -1e-9 {
                    *rhs_val = 0.0;
                } else if basis[i] < p && *rhs_val > 1.0 && *rhs_val < 1.0 + 1e-9 {
                    *rhs_val = 1.0;
                }
            }
        }

        let Some(r) = leave_row else {
            // Bound flip on structural variable `k < p`: tableau and `rc` remain unchanged!
            at_upper[k] = !at_upper[k];
            continue;
        };

        // Gauss-Jordan basis pivot on `(r, k)`.
        let new_k_val = if dir > 0.0 {
            best_theta
        } else {
            (1.0 - best_theta).max(0.0)
        };
        let row_r = r * ncols;
        let piv = tab[row_r + k];
        let inv_piv = 1.0 / piv;

        nz_cols.clear();
        for col in 0..ncols {
            let val = tab[row_r + col] * inv_piv;
            if val.abs() > ZERO_EPS {
                tab[row_r + col] = val;
                nz_cols.push(col);
            } else {
                tab[row_r + col] = 0.0;
            }
        }
        tab[row_r + k] = 1.0;
        rhs[r] = new_k_val;

        for i in 0..q {
            if i == r {
                continue;
            }
            let row_i = i * ncols;
            let factor = tab[row_i + k];
            if factor.abs() <= ZERO_EPS {
                continue;
            }
            for &col in &nz_cols {
                tab[row_i + col] -= factor * tab[row_r + col];
            }
            tab[row_i + k] = 0.0;
        }

        let rc_factor = rc[k];
        if rc_factor.abs() > ZERO_EPS {
            for &col in &nz_cols {
                rc[col] -= rc_factor * tab[row_r + col];
            }
        }
        rc[k] = 0.0;

        let old_b = basis[r];
        is_basic[old_b] = false;
        at_upper[old_b] = leave_at_upper;
        is_basic[k] = true;
        at_upper[k] = false;
        basis[r] = k;
    }

    // Reconstruct primal vector `x[0..p]`.
    let mut x = vec![0.0f64; p];
    for (j, x_val) in x.iter_mut().enumerate() {
        if !is_basic[j] && at_upper[j] {
            *x_val = 1.0;
        }
    }
    for (i, &b) in basis.iter().enumerate() {
        if b < p {
            x[b] = rhs[i].clamp(0.0, 1.0);
        }
    }

    // Compute mathematically sound Weak Duality upper bound from non-negative duals `y_i = max(0, -rc[p + i])`.
    let mut var_dual = vec![0.0f64; p];
    let mut dual_bound = 0.0f64;
    for (i, c) in constraints.iter().enumerate() {
        let yi = (-rc[p + i]).max(0.0);
        if yi > 0.0 {
            dual_bound += (c.cap as f64) * yi;
            for &v in &c.vars {
                var_dual[v] += yi;
            }
        }
    }
    for (j, &w) in weights.iter().enumerate() {
        let residual = (w as f64) - var_dual[j];
        if residual > 0.0 {
            dual_bound += residual;
        }
    }

    LpRelaxation { x, dual_bound }
}
