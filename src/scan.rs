//! Per-chromosome-pair 2D single-linkage union-find synteny block clustering (`synteny.scan`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;

use rayon::prelude::*;
use thiserror::Error;

use crate::io::{
    Anchor, AnchorScore, BedIndex, BlastTabReader, Gene, GeneRank, IoError, SyntenyBlock,
    write_anchors_to_path,
};

/// Default maximum rank spacing along query or subject axes (`--dist`).
pub const DEFAULT_DIST: u32 = 20;
/// Default minimum number of distinct query and subject genes per [`SyntenyBlock`] (`-n` / `--min_size`).
pub const DEFAULT_MIN_SIZE: usize = 4;
/// Default minimum rank distance from the diagonal during Self Comparison union (`--intrabound`).
pub const DEFAULT_INTRABOUND: u32 = 300;
/// Minimum same-chromosome diagonal separation (`si - qi`) retained on Self Comparison.
pub const SELF_SAME_CHR_MIN_DIAG_DIST: u32 = 40;

/// Configuration for `synteny scan` 2D single-linkage synteny clustering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanConfig {
    /// Maximum 2D Chebyshev rank gap (`del_x <= dist && |del_y| <= dist`).
    pub dist: u32,
    /// Minimum distinct genes on both query and subject sides (`min(|{qi}|, |{si}|) >= min_size`).
    pub min_size: usize,
    /// Minimum diagonal distance `min(|qi - si|, |qj - sj|)` required to union hits on Self Comparison.
    pub intrabound: u32,
    /// Whether this scan is a Self Comparison (same genome vs itself).
    pub is_self: bool,
    /// Opt-in JCVI quirk compatibility (`ZeroAnchors` error unless `ignore_zero_anchor` is set).
    pub jcvi_compat: bool,
    /// Allow zero anchors without failing under `--jcvi-compat`.
    pub ignore_zero_anchor: bool,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            dist: DEFAULT_DIST,
            min_size: DEFAULT_MIN_SIZE,
            intrabound: DEFAULT_INTRABOUND,
            is_self: false,
            jcvi_compat: false,
            ignore_zero_anchor: false,
        }
    }
}

/// Errors returned by `synteny scan`.
#[derive(Debug, Error)]
pub enum ScanError {
    #[error(transparent)]
    Io(#[from] IoError),
    #[error(
        "no synteny anchors found (0 blocks); omit --jcvi-compat or pass --ignore_zero_anchor to allow empty anchors"
    )]
    ZeroAnchors,
}

/// Summary counters collected while scanning a `.filtered` alignment stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub total_hits_read: usize,
    pub unmatched_hits_dropped: usize,
    pub unmatched_examples: Vec<(String, String)>,
    pub self_same_gene_dropped: usize,
    pub self_near_diag_dropped: usize,
    pub duplicate_pairs_dropped: usize,
    pub retained_hits: usize,
    pub block_count: usize,
    pub anchor_count: usize,
}

/// Output of `synteny scan`, including deterministic [`SyntenyBlock`] ordering and counters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanResult {
    pub blocks: Vec<SyntenyBlock>,
    pub stats: ScanStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScanPoint {
    qi: GeneRank,
    si: GeneRank,
    score: i64,
}

pub(crate) enum SelfFilterOutcome<'a> {
    Keep {
        qi: GeneRank,
        si: GeneRank,
        qseqid: &'a str,
        sseqid: &'a str,
    },
    SameGene,
    NearDiag,
}

pub(crate) fn fold_and_filter_self<'a>(
    qgene: &'a Gene,
    sgene: &'a Gene,
    is_self: bool,
) -> SelfFilterOutcome<'a> {
    let mut qi = qgene.rank;
    let mut si = sgene.rank;
    let mut qseqid = qgene.seqid.as_str();
    let mut sseqid = sgene.seqid.as_str();

    if is_self {
        if qi == si {
            return SelfFilterOutcome::SameGene;
        }
        if qi > si {
            std::mem::swap(&mut qi, &mut si);
            std::mem::swap(&mut qseqid, &mut sseqid);
        }
        if qseqid == sseqid && si.as_u32() - qi.as_u32() < SELF_SAME_CHR_MIN_DIAG_DIST {
            return SelfFilterOutcome::NearDiag;
        }
    }

    SelfFilterOutcome::Keep {
        qi,
        si,
        qseqid,
        sseqid,
    }
}

pub(crate) fn warn_unmatched_bed_hits(stage: &str, dropped: usize, examples: &[(String, String)]) {
    if dropped == 0 {
        return;
    }
    let formatted: Vec<String> = examples
        .iter()
        .map(|(q, s)| format!("({q}, {s})"))
        .collect();
    eprintln!(
        "warning: {stage} dropped {dropped} hit(s) with IDs absent from BED (examples: {})",
        formatted.join(", ")
    );
}

/// Runs 2D single-linkage synteny clustering over a streaming `.filtered` `BlastTab` reader.
pub fn scan_reader<R: BufRead>(
    reader: BlastTabReader<R>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScanConfig,
) -> Result<ScanResult, ScanError> {
    let result = scan_reader_core(reader, qbed, sbed, config)?;
    finalize_scan(result, config)
}

/// Runs 2D single-linkage synteny clustering from a `.filtered` file (plain, `.zst`, or `.gz`).
pub fn scan_filtered(
    filtered_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScanConfig,
) -> Result<ScanResult, ScanError> {
    let reader = BlastTabReader::from_path(filtered_path)?;
    scan_reader(reader, qbed, sbed, config)
}

/// Scans a `.filtered` file (plain, `.zst`, or `.gz`), writes `###`-delimited `.anchors`
/// (plain text, 0 bytes if no blocks are found), and enforces canonical vs `--jcvi-compat`
/// zero-anchor handling.
pub fn scan_to_file(
    filtered_path: impl AsRef<Path>,
    anchors_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScanConfig,
) -> Result<ScanResult, ScanError> {
    let reader = BlastTabReader::from_path(filtered_path)?;
    let result = scan_reader_core(reader, qbed, sbed, config)?;
    write_anchors_to_path(anchors_path, &result.blocks)?;
    finalize_scan(result, config)
}

fn finalize_scan(result: ScanResult, config: &ScanConfig) -> Result<ScanResult, ScanError> {
    warn_unmatched_bed_hits(
        "scan",
        result.stats.unmatched_hits_dropped,
        &result.stats.unmatched_examples,
    );

    if result.blocks.is_empty() {
        if config.jcvi_compat && !config.ignore_zero_anchor {
            return Err(ScanError::ZeroAnchors);
        }
        eprintln!("warning: no synteny blocks found (0 anchors); empty anchors output generated");
    }

    Ok(result)
}

fn scan_reader_core<R: BufRead>(
    mut reader: BlastTabReader<R>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScanConfig,
) -> Result<ScanResult, ScanError> {
    let sbed = if config.is_self { qbed } else { sbed };
    let mut stats = ScanStats::default();
    let mut seen_pairs: HashSet<(GeneRank, GeneRank)> = HashSet::new();
    let mut by_chr_pair: BTreeMap<(String, String), Vec<ScanPoint>> = BTreeMap::new();

    while let Some(line) = reader.next_line()? {
        stats.total_hits_read += 1;

        let (Some(qgene), Some(sgene)) = (qbed.get(line.query), sbed.get(line.subject)) else {
            stats.unmatched_hits_dropped += 1;
            if stats.unmatched_examples.len() < 5 {
                stats
                    .unmatched_examples
                    .push((line.query.to_string(), line.subject.to_string()));
            }
            continue;
        };

        let (qi, si, qseqid, sseqid) = match fold_and_filter_self(qgene, sgene, config.is_self) {
            SelfFilterOutcome::Keep {
                qi,
                si,
                qseqid,
                sseqid,
            } => (qi, si, qseqid, sseqid),
            SelfFilterOutcome::SameGene => {
                stats.self_same_gene_dropped += 1;
                continue;
            }
            SelfFilterOutcome::NearDiag => {
                stats.self_near_diag_dropped += 1;
                continue;
            }
        };

        if !seen_pairs.insert((qi, si)) {
            stats.duplicate_pairs_dropped += 1;
            continue;
        }

        stats.retained_hits += 1;
        by_chr_pair
            .entry((qseqid.to_string(), sseqid.to_string()))
            .or_default()
            .push(ScanPoint {
                qi,
                si,
                score: line.score_int(),
            });
    }

    // Preserve exact lexicographical `(qseqid, sseqid)` order while scanning
    // independent chromosome pairs in parallel via Rayon's indexed collect.
    let ordered_pairs: Vec<Vec<ScanPoint>> = by_chr_pair.into_values().collect();
    let blocks_by_pair: Vec<Vec<Vec<ScanPoint>>> = ordered_pairs
        .into_par_iter()
        .map(|points| scan_chr_pair(points, config))
        .collect();

    let mut blocks = Vec::new();
    for pair_blocks in blocks_by_pair {
        for block_points in pair_blocks {
            let anchors = block_points
                .into_iter()
                .map(|pt| Anchor {
                    query: qbed
                        .by_rank(pt.qi)
                        .expect("validated query rank")
                        .gene_id
                        .clone(),
                    subject: sbed
                        .by_rank(pt.si)
                        .expect("validated subject rank")
                        .gene_id
                        .clone(),
                    score: AnchorScore::scanned(pt.score),
                })
                .collect();
            blocks.push(SyntenyBlock::new(anchors));
        }
    }

    stats.block_count = blocks.len();
    stats.anchor_count = blocks.iter().map(SyntenyBlock::len).sum();

    Ok(ScanResult { blocks, stats })
}

struct GrouperUf {
    parent: Vec<usize>,
    size: Vec<usize>,
    first_ts: Vec<usize>,
    min_ts: Vec<usize>,
    next_ts: usize,
}

impl GrouperUf {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            size: vec![1; len],
            first_ts: vec![usize::MAX; len],
            min_ts: vec![usize::MAX; len],
            next_ts: 0,
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn touch(&mut self, x: usize) {
        if self.first_ts[x] == usize::MAX {
            let ts = self.next_ts;
            self.next_ts += 1;
            self.first_ts[x] = ts;
            self.min_ts[x] = ts;
        }
    }

    fn join(&mut self, a: usize, b: usize) {
        self.touch(a);
        self.touch(b);
        let mut ra = self.find(a);
        let mut rb = self.find(b);
        if ra == rb {
            return;
        }
        if self.size[ra] < self.size[rb] {
            std::mem::swap(&mut ra, &mut rb);
        }
        self.parent[rb] = ra;
        self.size[ra] += self.size[rb];
        self.min_ts[ra] = self.min_ts[ra].min(self.min_ts[rb]);
    }
}

fn scan_chr_pair(mut points: Vec<ScanPoint>, config: &ScanConfig) -> Vec<Vec<ScanPoint>> {
    points.sort_unstable_by_key(|p| (p.qi, p.si, p.score));
    let len = points.len();
    let mut uf = GrouperUf::new(len);

    let check_intrabound = config.is_self && config.intrabound > 0;

    for i in 0..len {
        let p1 = points[i];
        let p1_diag = p1.qi.abs_diff(p1.si);
        if check_intrabound && p1_diag < config.intrabound {
            continue;
        }
        for j in (0..i).rev() {
            let p2 = points[j];
            let del_x = p1.qi.as_u32() - p2.qi.as_u32();
            if del_x > config.dist {
                break;
            }
            let del_y = p1.si.abs_diff(p2.si);
            if del_y > config.dist {
                continue;
            }
            if check_intrabound && p1_diag.min(p2.qi.abs_diff(p2.si)) < config.intrabound {
                continue;
            }
            uf.join(i, j);
        }
    }

    let mut grouped: HashMap<usize, Vec<ScanPoint>> = HashMap::new();
    for (idx, &pt) in points.iter().enumerate() {
        if uf.first_ts[idx] == usize::MAX {
            continue;
        }
        let root = uf.find(idx);
        grouped.entry(root).or_default().push(pt);
    }

    let mut ordered: Vec<(usize, Vec<ScanPoint>)> = grouped
        .into_iter()
        .map(|(root, pts)| (uf.min_ts[root], pts))
        .collect();
    ordered.sort_unstable_by_key(|(ts, _)| *ts);

    ordered
        .into_iter()
        .map(|(_, pts)| pts)
        .filter(|pts| component_min_unique_genes(pts) >= config.min_size)
        .collect()
}

fn component_min_unique_genes(points: &[ScanPoint]) -> usize {
    if points.is_empty() {
        return 0;
    }
    // `points` is already sorted by `qi` ascending.
    let mut unique_q = 1usize;
    let mut prev_q = points[0].qi;
    for pt in &points[1..] {
        if pt.qi != prev_q {
            unique_q += 1;
            prev_q = pt.qi;
        }
    }

    let mut s_ranks: Vec<GeneRank> = points.iter().map(|pt| pt.si).collect();
    s_ranks.sort_unstable();
    s_ranks.dedup();
    let unique_s = s_ranks.len();

    unique_q.min(unique_s)
}
