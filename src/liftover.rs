//! Manhattan (L1) nearest-anchor hit rescue and anchor-block score synchronization (`synteny.liftover`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;

use rayon::prelude::*;
use thiserror::Error;

use crate::filter::{DEFAULT_SELF_REMOVE, normalize_gene_id, self_prefilter_drops_hit};
use crate::io::{
    Anchor, AnchorScore, BedIndex, BlastTabReader, GeneRank, IoError, SyntenyBlock, read_anchors,
    write_anchors_to_path,
};
use crate::scan::SELF_SAME_CHR_MIN_DIAG_DIST;

/// Default strict Manhattan ($L_1$) distance cutoff (`0 < d_L1 < dist`) for standalone / `scan` liftover.
pub const DEFAULT_DIST: u32 = 10;
/// Default strict Manhattan ($L_1$) distance cutoff used in `--full` mode.
pub const FULL_DEFAULT_DIST: u32 = 20;

/// Configuration for `synteny liftover` spatial rescue and score synchronization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiftoverConfig {
    /// Strict Manhattan ($L_1$) rank distance cutoff (`0 < d_L1 < dist`).
    pub dist: u32,
    /// Whether this liftover is a Self Comparison (same genome vs itself).
    pub is_self: bool,
    /// Percent-identity threshold for inline Self Comparison pre-filtering (`pctid >= self_remove && evalue <= 0.01`).
    pub self_remove: f64,
    /// Preserve raw gene IDs verbatim without `|` truncation or 1-char `.x` suffix stripping.
    pub no_strip_names: bool,
}

impl Default for LiftoverConfig {
    fn default() -> Self {
        Self {
            dist: DEFAULT_DIST,
            is_self: false,
            self_remove: DEFAULT_SELF_REMOVE,
            no_strip_names: false,
        }
    }
}

/// Errors returned by `synteny liftover`.
#[derive(Debug, Error)]
pub enum LiftoverError {
    #[error(transparent)]
    Io(#[from] IoError),
}

/// Summary counters collected during `synteny liftover`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiftoverStats {
    pub total_hits_read: usize,
    pub self_identical_dropped: usize,
    pub self_prefilter_dropped: usize,
    pub unmatched_hits_dropped: usize,
    pub unmatched_examples: Vec<(String, String)>,
    pub self_same_gene_dropped: usize,
    pub self_near_diag_dropped: usize,
    pub non_anchor_chr_pair_dropped: usize,
    pub duplicate_pairs_dropped: usize,
    pub candidate_hits: usize,
    pub input_block_count: usize,
    pub input_anchor_count: usize,
    pub rescued_anchor_count: usize,
    pub existing_anchors_dropped: usize,
    pub scores_updated: usize,
    pub empty_blocks_dropped: usize,
    pub output_block_count: usize,
    pub output_anchor_count: usize,
}

/// Output of `synteny liftover`, preserving block and anchor ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftoverResult {
    pub blocks: Vec<SyntenyBlock>,
    pub stats: LiftoverStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IndexedAnchor {
    qi: u32,
    si: u32,
    block_index: usize,
    anchor_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CandidateHit {
    qi: u32,
    si: u32,
    score: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueryOutcome {
    Existing {
        qi: u32,
        si: u32,
        score: i64,
    },
    Rescued {
        qi: u32,
        si: u32,
        score: i64,
        block_index: usize,
    },
}

/// Runs Manhattan ($L_1$) nearest-anchor rescue and score synchronization over a streaming
/// raw `BlastTab` reader and in-memory [`SyntenyBlock`] list.
pub fn liftover_reader<R: BufRead>(
    mut reader: BlastTabReader<R>,
    anchors: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &LiftoverConfig,
) -> Result<LiftoverResult, LiftoverError> {
    let mut stats = LiftoverStats {
        input_block_count: anchors.len(),
        input_anchor_count: anchors.iter().map(SyntenyBlock::len).sum(),
        ..LiftoverStats::default()
    };

    // Index existing anchors by lexicographically sorted `(qseqid, sseqid)` pairs.
    let mut anchors_by_chr_pair: BTreeMap<(&str, &str), Vec<IndexedAnchor>> = BTreeMap::new();
    for (block_index, block) in anchors.iter().enumerate() {
        for (anchor_index, anchor) in block.anchors.iter().enumerate() {
            let (Some(qgene), Some(sgene)) = (qbed.get(&anchor.query), sbed.get(&anchor.subject))
            else {
                continue;
            };
            anchors_by_chr_pair
                .entry((qgene.seqid.as_str(), sgene.seqid.as_str()))
                .or_default()
                .push(IndexedAnchor {
                    qi: qgene.rank.as_u32(),
                    si: sgene.rank.as_u32(),
                    block_index,
                    anchor_index,
                });
        }
    }

    if anchors_by_chr_pair.is_empty() {
        stats.existing_anchors_dropped = stats.input_anchor_count;
        stats.empty_blocks_dropped = stats.input_block_count;
        return Ok(LiftoverResult {
            blocks: Vec::new(),
            stats,
        });
    }

    // Assign dense pair IDs in lexicographical `(qseqid, sseqid)` order so the streaming
    // loop performs zero String allocations per raw hit while preserving exact pair ordering.
    let pair_count = anchors_by_chr_pair.len();
    let mut pair_id_map: HashMap<(&str, &str), usize> = HashMap::with_capacity(pair_count);
    let mut indexed_by_pair: Vec<Vec<IndexedAnchor>> = Vec::with_capacity(pair_count);
    for (pair_id, (chr_pair, mut pair_anchors)) in anchors_by_chr_pair.into_iter().enumerate() {
        // Sort each chromosome pair's anchors by `(qi, si, block_index, anchor_index)` for
        // fast binary-searched exact Manhattan (L1) window queries.
        pair_anchors.sort_unstable_by_key(|a| (a.qi, a.si, a.block_index, a.anchor_index));
        pair_id_map.insert(chr_pair, pair_id);
        indexed_by_pair.push(pair_anchors);
    }

    // Stream raw BlastTab hits, keeping the FIRST hit per `(qi, si)` in raw input file order
    // for chromosome pairs that already contain anchors.
    let mut seen_pairs: HashSet<(u32, u32)> = HashSet::new();
    let mut candidates_by_pair: Vec<Vec<CandidateHit>> = vec![Vec::new(); pair_count];

    while let Some(line) = reader.next_line()? {
        stats.total_hits_read += 1;

        if config.is_self
            && self_prefilter_drops_hit(
                line.query,
                line.subject,
                line.pctid,
                line.evalue,
                line.score,
                config.self_remove,
            )
        {
            if line.query == line.subject {
                stats.self_identical_dropped += 1;
            } else {
                stats.self_prefilter_dropped += 1;
            }
            continue;
        }

        let strip_names = !config.no_strip_names;
        let norm_q = normalize_gene_id(line.query, strip_names);
        let norm_s = normalize_gene_id(line.subject, strip_names);

        let (Some(qgene), Some(sgene)) = (qbed.get(norm_q), sbed.get(norm_s)) else {
            stats.unmatched_hits_dropped += 1;
            if stats.unmatched_examples.len() < 5 {
                stats
                    .unmatched_examples
                    .push((norm_q.to_string(), norm_s.to_string()));
            }
            continue;
        };

        let mut qi = qgene.rank.as_u32();
        let mut si = sgene.rank.as_u32();
        let mut qseqid = qgene.seqid.as_str();
        let mut sseqid = sgene.seqid.as_str();

        if config.is_self {
            if qi == si {
                stats.self_same_gene_dropped += 1;
                continue;
            }
            if qi > si {
                std::mem::swap(&mut qi, &mut si);
                std::mem::swap(&mut qseqid, &mut sseqid);
            }
            if qseqid == sseqid && si - qi < SELF_SAME_CHR_MIN_DIAG_DIST {
                stats.self_near_diag_dropped += 1;
                continue;
            }
        }

        let Some(&pair_id) = pair_id_map.get(&(qseqid, sseqid)) else {
            stats.non_anchor_chr_pair_dropped += 1;
            continue;
        };

        if !seen_pairs.insert((qi, si)) {
            stats.duplicate_pairs_dropped += 1;
            continue;
        }

        stats.candidate_hits += 1;
        candidates_by_pair[pair_id].push(CandidateHit {
            qi,
            si,
            score: line.score_int(),
        });
    }

    if stats.unmatched_hits_dropped > 0 {
        let examples: Vec<String> = stats
            .unmatched_examples
            .iter()
            .map(|(q, s)| format!("({q}, {s})"))
            .collect();
        eprintln!(
            "warning: liftover dropped {} hit(s) with IDs absent from BED (examples: {})",
            stats.unmatched_hits_dropped,
            examples.join(", ")
        );
    }

    // Evaluate nearest-anchor L1 queries per chromosome pair in parallel while preserving
    // deterministic lexicographical `(qseqid, sseqid)` order and raw input candidate order.
    let outcomes_by_pair: Vec<Vec<QueryOutcome>> = indexed_by_pair
        .par_iter()
        .zip(candidates_by_pair.par_iter())
        .map(|(indexed, candidates)| query_chr_pair(indexed, candidates, config.dist))
        .collect();

    let mut working_blocks: Vec<Vec<Anchor>> = anchors.iter().map(|b| b.anchors.clone()).collect();
    let mut accepted: HashMap<(u32, u32), i64> = HashMap::new();

    for pair_outcomes in outcomes_by_pair {
        for outcome in pair_outcomes {
            match outcome {
                QueryOutcome::Existing { qi, si, score } => {
                    accepted.insert((qi, si), score);
                }
                QueryOutcome::Rescued {
                    qi,
                    si,
                    score,
                    block_index,
                } => {
                    accepted.insert((qi, si), score);
                    let query = qbed
                        .by_rank(GeneRank(qi))
                        .expect("validated query rank")
                        .gene_id
                        .clone();
                    let subject = sbed
                        .by_rank(GeneRank(si))
                        .expect("validated subject rank")
                        .gene_id
                        .clone();
                    working_blocks[block_index].push(Anchor {
                        query,
                        subject,
                        score: AnchorScore::lifted(score),
                    });
                    stats.rescued_anchor_count += 1;
                }
            }
        }
    }

    // Synchronize anchor scores against accepted raw hits, drop anchors missing from raw hits,
    // and prune empty blocks (matching JCVI `AnchorFile.filter_blocks`).
    let mut output_blocks = Vec::with_capacity(working_blocks.len());
    for block_anchors in working_blocks {
        let mut filtered = Vec::with_capacity(block_anchors.len());
        for mut anchor in block_anchors {
            let Some((qrank, srank)) = qbed
                .rank_of(&anchor.query)
                .zip(sbed.rank_of(&anchor.subject))
            else {
                stats.existing_anchors_dropped += 1;
                continue;
            };
            let Some(&raw_score) = accepted.get(&(qrank.as_u32(), srank.as_u32())) else {
                stats.existing_anchors_dropped += 1;
                continue;
            };
            // Preserve `<score>` or `<score>L` verbatim when numeric value matches;
            // overwrite to plain `<raw_score>` (without `L`) when mismatching.
            if anchor.score.value != raw_score {
                anchor.score = AnchorScore::scanned(raw_score);
                stats.scores_updated += 1;
            }
            filtered.push(anchor);
        }

        if filtered.is_empty() {
            stats.empty_blocks_dropped += 1;
        } else {
            output_blocks.push(SyntenyBlock::new(filtered));
        }
    }

    stats.output_block_count = output_blocks.len();
    stats.output_anchor_count = output_blocks.iter().map(SyntenyBlock::len).sum();

    Ok(LiftoverResult {
        blocks: output_blocks,
        stats,
    })
}

/// Runs `synteny liftover` from a raw `BlastTab` file and `.anchors` file (plain, `.zst`, or `.gz`).
pub fn liftover(
    blast_path: impl AsRef<Path>,
    anchors_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &LiftoverConfig,
) -> Result<LiftoverResult, LiftoverError> {
    let anchors = read_anchors(anchors_path)?;
    let reader = BlastTabReader::from_path(blast_path)?;
    liftover_reader(reader, &anchors, qbed, sbed, config)
}

/// Runs `synteny liftover` from disk and writes plain-text `###`-delimited `.lifted.anchors`.
pub fn liftover_to_file(
    blast_path: impl AsRef<Path>,
    anchors_path: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &LiftoverConfig,
) -> Result<LiftoverResult, LiftoverError> {
    let result = liftover(blast_path, anchors_path, qbed, sbed, config)?;
    write_anchors_to_path(output_path, &result.blocks)?;
    Ok(result)
}

fn query_chr_pair(
    sorted_anchors: &[IndexedAnchor],
    candidates: &[CandidateHit],
    dist: u32,
) -> Vec<QueryOutcome> {
    let dist_u64 = u64::from(dist);
    let max_offset = dist.saturating_sub(1);
    let mut outcomes = Vec::new();

    for &cand in candidates {
        let lo_q = cand.qi.saturating_sub(max_offset);
        let hi_q = cand.qi.saturating_add(max_offset);
        let start = sorted_anchors.partition_point(|a| a.qi < lo_q);

        let mut best_dist = u64::MAX;
        let mut best_key = (usize::MAX, usize::MAX);

        for anchor in &sorted_anchors[start..] {
            if anchor.qi > hi_q {
                break;
            }
            let d = u64::from(cand.qi.abs_diff(anchor.qi)) + u64::from(cand.si.abs_diff(anchor.si));
            if d == 0 {
                best_dist = 0;
                break;
            }
            if d < dist_u64 {
                let key = (anchor.block_index, anchor.anchor_index);
                if d < best_dist || (d == best_dist && key < best_key) {
                    best_dist = d;
                    best_key = key;
                }
            }
        }

        if best_dist == 0 {
            outcomes.push(QueryOutcome::Existing {
                qi: cand.qi,
                si: cand.si,
                score: cand.score,
            });
        } else if best_dist < dist_u64 {
            outcomes.push(QueryOutcome::Rescued {
                qi: cand.qi,
                si: cand.si,
                score: cand.score,
                block_index: best_key.0,
            });
        }
    }

    outcomes
}
