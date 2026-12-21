//! Iterative 1D weighted interval DP track projection (`mcscan`), strict RBH extraction (`cscore`),
//! and Recruited Ortholog assembly (`make_ortholog`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::filter::{DEFAULT_SELF_REMOVE, normalize_gene_id, self_prefilter_drops_hit};
use crate::io::{
    BedIndex, BlastTabReader, CompressionCodec, IoError, StagedTempFile, SyntenyBlock,
    create_writer, open_reader, paths_match, read_anchors, rebase_filename_to_dir,
    strip_anchors_ext, strip_compression_ext, wrap_writer,
};

/// Default maximum number of projected non-overlapping tracks (`--iter`).
pub const DEFAULT_ITER: usize = 100;

/// Default tip-clipping rank span parameter (`--Nm`).
///
/// When a block's pivot rank span satisfies `qmax - qmin >= 2 * nm`, each end of its 1D DP
/// interval is clipped inward by `nm / 2`.
pub const DEFAULT_NM: u32 = 10;

/// Default strict C-score cutoff for reciprocal best hit extraction (`cscore > 0.9999`).
pub const DEFAULT_RBH_CUTOFF: f64 = 0.9999;

/// Errors returned by track projection (`mcscan`), strict RBH (`cscore`), or ortholog recruitment.
#[derive(Debug, Error)]
pub enum ProjectError {
    #[error(transparent)]
    Io(#[from] IoError),
    #[error("invalid --iter value '{0}': expected >= 1")]
    InvalidIter(usize),
    #[error("invalid --cutoff value '{0}': expected a finite number in [0.0, 1.0]")]
    InvalidCutoff(f64),
    #[error("invalid --self_remove value '{0}': expected a finite number in [0.0, 100.0]")]
    InvalidSelfRemove(f64),
}

/// Configuration for `synteny mcscan` iterative 1D track projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McscanConfig {
    /// Maximum number of non-overlapping tracks to project (`--iter`, default `100`).
    pub iter: usize,
    /// Tip-clipping threshold (`--Nm`, default `10`).
    pub nm: u32,
}

impl Default for McscanConfig {
    fn default() -> Self {
        Self {
            iter: DEFAULT_ITER,
            nm: DEFAULT_NM,
        }
    }
}

impl McscanConfig {
    /// Validates semantic configuration invariants.
    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.iter == 0 {
            return Err(ProjectError::InvalidIter(self.iter));
        }
        Ok(())
    }
}

/// Summary counters collected during `synteny mcscan` track projection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McscanStats {
    pub input_block_count: usize,
    pub candidate_range_count: usize,
    pub track_count: usize,
    pub pivot_gene_count: usize,
    pub assigned_slots: usize,
}

/// Result of `synteny mcscan` projection onto a pivot reference genome.
///
/// Each element of `tracks` has length `bed.len()` (one **Projection Slot** per pivot **Gene**
/// in natural-sorted BED order), containing `Some(partner_gene_id)` or `None` (emitted as `.`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McscanResult {
    pub tracks: Vec<Vec<Option<String>>>,
    pub stats: McscanStats,
}

/// One 1D interval candidate derived from a [`SyntenyBlock`] projected onto the pivot BED.
struct CandidateRange {
    start: u32,
    end: u32,
    score: u64,
    /// Best partner per pivot gene rank `(rank, partner_gene_id)` sorted by rank.
    pairs: Vec<(usize, String)>,
}

/// Builds a [`CandidateRange`] from one orientation (`pivot -> partner`) of a block.
///
/// Implements JCVI's `get_best_pair` (highest `anchor.score.value` per pivot gene, first wins
/// on exact score ties) and tip clipping (`qmax - qmin >= 2 * nm` clips `nm / 2` off each end).
fn build_candidate_range<'a, I>(
    bed: &BedIndex,
    nm: u32,
    directed_pairs: I,
) -> Option<CandidateRange>
where
    I: Iterator<Item = (&'a str, &'a str, i64)>,
{
    let mut best_by_rank: HashMap<u32, (String, i64)> = HashMap::new();
    for (pivot, partner, score) in directed_pairs {
        let Some(rank) = bed.rank_of(pivot) else {
            continue;
        };
        let rank_u32 = rank.as_u32();
        match best_by_rank.get_mut(&rank_u32) {
            Some((cur_partner, cur_score)) => {
                if score > *cur_score {
                    cur_partner.clear();
                    cur_partner.push_str(partner);
                    *cur_score = score;
                }
            }
            None => {
                best_by_rank.insert(rank_u32, (partner.to_string(), score));
            }
        }
    }

    if best_by_rank.is_empty() {
        return None;
    }

    let mut qmin = u32::MAX;
    let mut qmax = 0u32;
    let mut pairs: Vec<(usize, String)> = Vec::with_capacity(best_by_rank.len());
    for (rank, (partner, _)) in best_by_rank {
        qmin = qmin.min(rank);
        qmax = qmax.max(rank);
        pairs.push((rank as usize, partner));
    }
    pairs.sort_unstable_by_key(|&(rank, _)| rank);

    let span = u64::from(qmax - qmin);
    let threshold = u64::from(nm).saturating_mul(2);
    let (start, end) = if span >= threshold {
        let half = nm / 2;
        (qmin + half, qmax - half)
    } else {
        (qmin, qmax)
    };

    Some(CandidateRange {
        start,
        end,
        score: pairs.len() as u64,
        pairs,
    })
}

/// Exact 1D maximum-weight non-overlapping interval DP enforcing strict `end_A < start_B`.
///
/// Because `LEFT (0) < RIGHT (1)`, at any shared coordinate `p` all `LEFT` events precede all
/// `RIGHT` events; thus an interval starting at `p` cannot chain after one ending at `p`.
fn range_chain(ranges: &[&CandidateRange]) -> Vec<usize> {
    let m = ranges.len();
    if m == 0 {
        return Vec::new();
    }

    // Event tuple: `(pos, kind, range_idx)` with `LEFT = 0`, `RIGHT = 1`.
    let mut events: Vec<(u32, u8, usize)> = Vec::with_capacity(m * 2);
    for (idx, r) in ranges.iter().enumerate() {
        events.push((r.start, 0u8, idx));
        events.push((r.end, 1u8, idx));
    }
    events.sort_unstable();

    let n_events = events.len();
    let mut left_event_idx = vec![0usize; m];
    let mut dp_score = vec![0u64; n_events];
    let mut choice: Vec<Option<usize>> = vec![None; n_events];

    for (k, &(_pos, kind, r_idx)) in events.iter().enumerate() {
        let prev_score = if k == 0 { 0 } else { dp_score[k - 1] };
        if kind == 0 {
            left_event_idx[r_idx] = k;
            dp_score[k] = prev_score;
        } else {
            let cand = dp_score[left_event_idx[r_idx]].saturating_add(ranges[r_idx].score);
            if cand > prev_score {
                dp_score[k] = cand;
                choice[k] = Some(r_idx);
            } else {
                dp_score[k] = prev_score;
            }
        }
    }

    let mut selected = Vec::new();
    let mut k = n_events;
    while k > 0 {
        k -= 1;
        if let Some(r_idx) = choice[k] {
            selected.push(r_idx);
            k = left_event_idx[r_idx];
        }
    }
    selected.reverse();
    selected
}

/// Projects synteny blocks onto a pivot reference genome BED via iterative 1D weighted interval DP.
pub fn project_tracks(
    bed: &BedIndex,
    blocks: &[SyntenyBlock],
    config: &McscanConfig,
) -> Result<McscanResult, ProjectError> {
    config.validate()?;

    let mut candidates: Vec<CandidateRange> = Vec::with_capacity(blocks.len());
    for block in blocks {
        if block.anchors.is_empty() {
            continue;
        }
        let q_in = block.anchors.iter().any(|a| bed.contains(&a.query));
        let s_in = block.anchors.iter().any(|a| bed.contains(&a.subject));

        if q_in {
            let iter = block
                .anchors
                .iter()
                .map(|a| (a.query.as_str(), a.subject.as_str(), a.score.value));
            if let Some(range) = build_candidate_range(bed, config.nm, iter) {
                candidates.push(range);
            }
        }
        if s_in {
            let iter = block
                .anchors
                .iter()
                .map(|a| (a.subject.as_str(), a.query.as_str(), a.score.value));
            if let Some(range) = build_candidate_range(bed, config.nm, iter) {
                candidates.push(range);
            }
        }
    }

    let candidate_range_count = candidates.len();
    let mut active_indices: Vec<usize> = (0..candidates.len()).collect();
    let mut tracks: Vec<Vec<Option<String>>> = Vec::new();
    let mut assigned_slots = 0usize;

    while !active_indices.is_empty() && tracks.len() < config.iter {
        let active_refs: Vec<&CandidateRange> =
            active_indices.iter().map(|&idx| &candidates[idx]).collect();
        let picked_local = range_chain(&active_refs);
        if picked_local.is_empty() {
            break;
        }

        let mut track_slots: Vec<Option<String>> = vec![None; bed.len()];
        let mut used_candidates: HashSet<usize> = HashSet::with_capacity(picked_local.len());

        for local_idx in picked_local {
            let cand_idx = active_indices[local_idx];
            used_candidates.insert(cand_idx);
            let range = &candidates[cand_idx];
            for (rank, partner) in &range.pairs {
                if track_slots[*rank].is_none() {
                    track_slots[*rank] = Some(partner.clone());
                    assigned_slots += 1;
                }
            }
        }

        tracks.push(track_slots);
        active_indices.retain(|idx| !used_candidates.contains(idx));
    }

    let stats = McscanStats {
        input_block_count: blocks.len(),
        candidate_range_count,
        track_count: tracks.len(),
        pivot_gene_count: bed.len(),
        assigned_slots,
    };

    Ok(McscanResult { tracks, stats })
}

/// Emits a `1 + K` column `.blocks` table in natural-sorted pivot BED gene order (`.` for gaps).
pub fn write_blocks<W: Write>(
    writer: &mut W,
    bed: &BedIndex,
    tracks: &[Vec<Option<String>>],
) -> io::Result<()> {
    for (rank, gene) in bed.genes().iter().enumerate() {
        writer.write_all(gene.gene_id.as_bytes())?;
        for track in tracks {
            writer.write_all(b"\t")?;
            match track.get(rank).and_then(|slot| slot.as_deref()) {
                Some(partner) => writer.write_all(partner.as_bytes())?,
                None => writer.write_all(b".")?,
            }
        }
        writer.write_all(b"\n")?;
    }
    Ok(())
}

/// Computes the default `<anchors_prefix>.blocks` output path for `synteny mcscan`.
pub fn default_blocks_path(anchors_path: &Path, out_dir: Option<&Path>) -> PathBuf {
    let mut base = strip_anchors_ext(anchors_path).into_os_string();
    base.push(".blocks");
    rebase_filename_to_dir(PathBuf::from(base), out_dir)
}

/// Runs `synteny mcscan` from an `.anchors` file and writes the resulting `.blocks` table.
pub fn mcscan_to_file(
    bed: &BedIndex,
    anchors_path: &Path,
    output_path: &Path,
    config: &McscanConfig,
) -> Result<McscanResult, ProjectError> {
    config.validate()?;
    let blocks = read_anchors(anchors_path)?;
    let result = project_tracks(bed, &blocks, config)?;
    let mut writer = create_writer(output_path, CompressionCodec::None)?;
    write_blocks(&mut writer, bed, &result.tracks).map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;
    Ok(result)
}

/// Configuration for `cscore` strict reciprocal-best-hit (RBH) extraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CscoreConfig {
    /// Strict minimum C-score ratio (`score / max(best_q, best_s) > cutoff`, default `0.9999`).
    pub cutoff: f64,
    /// Preserve raw gene IDs without stripping `|...` or single-character `.N` suffixes.
    pub no_strip_names: bool,
    /// Whether this extraction is part of a Self Comparison (same genome vs itself).
    pub is_self: bool,
    /// Percent-identity threshold for inline Self Comparison pre-filtering
    /// (`pctid >= self_remove && evalue <= 0.01`). Default: `98.0`.
    pub self_remove: f64,
}

impl Default for CscoreConfig {
    fn default() -> Self {
        Self {
            cutoff: DEFAULT_RBH_CUTOFF,
            no_strip_names: false,
            is_self: false,
            self_remove: DEFAULT_SELF_REMOVE,
        }
    }
}

impl CscoreConfig {
    /// Validates semantic configuration invariants (`cutoff` in `[0.0, 1.0]`, and `self_remove`
    /// in `[0.0, 100.0]` when `is_self` is enabled).
    pub fn validate(&self) -> Result<(), ProjectError> {
        if !self.cutoff.is_finite() || !(0.0..=1.0).contains(&self.cutoff) {
            return Err(ProjectError::InvalidCutoff(self.cutoff));
        }
        if self.is_self
            && (!self.self_remove.is_finite() || !(0.0..=100.0).contains(&self.self_remove))
        {
            return Err(ProjectError::InvalidSelfRemove(self.self_remove));
        }
        Ok(())
    }
}

/// One strict reciprocal-best-hit pair emitted by `cscore`.
#[derive(Debug, Clone, PartialEq)]
pub struct RbhPair {
    pub query: String,
    pub subject: String,
    pub cscore: f64,
}

/// Summary counters collected during 2-pass streaming `cscore` extraction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CscoreStats {
    pub raw_hits: usize,
    pub self_hits_dropped: usize,
    pub self_prefilter_dropped: usize,
    pub passed_pairs: usize,
}

/// Output of `cscore` extraction: ASCII-sorted `(query, subject)` pairs and stats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CscoreResult {
    pub pairs: Vec<RbhPair>,
    pub stats: CscoreStats,
}

fn update_max_score(map: &mut HashMap<String, f64>, gene_id: &str, score: f64) {
    if let Some(cur) = map.get_mut(gene_id) {
        if score > *cur {
            *cur = score;
        }
    } else {
        map.insert(gene_id.to_string(), score);
    }
}

/// Performs 2-pass streaming strict RBH (`cscore`) extraction over a replayable `BlastTab` stream.
///
/// Pass 1 accumulates per-gene maximum bit scores (`O(#genes)` memory). Pass 2 replays the stream,
/// retaining pairs satisfying strict `score / max(best[q], best[s]) > config.cutoff`, deduplicated
/// by maximum score per `(q, s)` and sorted lexicographically (ASCII) by `(q, s)`.
pub fn extract_cscore_replay<R, F>(
    mut open_pass: F,
    config: &CscoreConfig,
) -> Result<CscoreResult, ProjectError>
where
    R: BufRead,
    F: FnMut() -> Result<BlastTabReader<R>, IoError>,
{
    config.validate()?;
    let strip_names = !config.no_strip_names;

    // Pass 1: compute per-gene maximum bit score across all non-self hits.
    let mut best_score: HashMap<String, f64> = HashMap::new();
    let mut stats = CscoreStats::default();
    {
        let mut reader = open_pass()?;
        while let Some(line) = reader.next_line()? {
            stats.raw_hits += 1;
            if config.is_self && self_prefilter_drops_hit(&line, config.self_remove) {
                if line.query == line.subject {
                    stats.self_hits_dropped += 1;
                } else {
                    stats.self_prefilter_dropped += 1;
                }
                continue;
            }
            let q = normalize_gene_id(line.query, strip_names);
            let s = normalize_gene_id(line.subject, strip_names);
            if q == s {
                stats.self_hits_dropped += 1;
                continue;
            }
            update_max_score(&mut best_score, q, line.score);
            update_max_score(&mut best_score, s, line.score);
        }
    }

    // Pass 2: replay and collect pairs strictly exceeding `config.cutoff`.
    let mut passed: BTreeMap<(String, String), f64> = BTreeMap::new();
    if !best_score.is_empty() {
        let mut reader = open_pass()?;
        while let Some(line) = reader.next_line()? {
            if config.is_self && self_prefilter_drops_hit(&line, config.self_remove) {
                continue;
            }
            let q = normalize_gene_id(line.query, strip_names);
            let s = normalize_gene_id(line.subject, strip_names);
            if q == s {
                continue;
            }
            let (Some(&bq), Some(&bs)) = (best_score.get(q), best_score.get(s)) else {
                continue;
            };
            let denom = bq.max(bs);
            if denom <= 0.0 {
                continue;
            }
            let ratio = line.score / denom;
            if ratio > config.cutoff {
                let key = (q.to_string(), s.to_string());
                match passed.get_mut(&key) {
                    Some(cur) => {
                        if ratio > *cur {
                            *cur = ratio;
                        }
                    }
                    None => {
                        passed.insert(key, ratio);
                    }
                }
            }
        }
    }

    let pairs: Vec<RbhPair> = passed
        .into_iter()
        .map(|((query, subject), cscore)| RbhPair {
            query,
            subject,
            cscore,
        })
        .collect();
    stats.passed_pairs = pairs.len();

    Ok(CscoreResult { pairs, stats })
}

/// Emits ASCII-sorted `cscore` pairs formatted as `"{query}\t{subject}\t{cscore:.2}\n"`.
pub fn write_cscore<W: Write>(writer: &mut W, pairs: &[RbhPair]) -> io::Result<()> {
    for pair in pairs {
        writeln!(
            writer,
            "{}\t{}\t{:.2}",
            pair.query, pair.subject, pair.cscore
        )?;
    }
    Ok(())
}

/// Computes the default `<blast_no_compress_ext>.cscore` output path for `synten cscore`.
pub fn default_cscore_path(blast_path: &Path, out_dir: Option<&Path>) -> PathBuf {
    let mut os = strip_compression_ext(blast_path).into_os_string();
    os.push(".cscore");
    rebase_filename_to_dir(PathBuf::from(os), out_dir)
}

/// Runs 2-pass streaming `cscore` extraction on a `BlastTab` file (plain, `.zst`, or `.gz`)
/// and writes the ASCII-sorted RBH table to `output_path`.
pub fn cscore_file(
    blast_path: &Path,
    output_path: &Path,
    config: &CscoreConfig,
) -> Result<CscoreResult, ProjectError> {
    config.validate()?;
    let result = extract_cscore_replay(|| BlastTabReader::from_path(blast_path), config)?;
    let mut writer = create_writer(output_path, CompressionCodec::None)?;
    write_cscore(&mut writer, &result.pairs).map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;
    Ok(result)
}

/// Summary counters collected during `make_ortholog` Recruited Ortholog assembly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrthologStats {
    pub total_rows: usize,
    pub syntenic_rows: usize,
    pub recruited_rows: usize,
    pub gap_rows: usize,
}

enum StreamIoError {
    Read(io::Error),
    Write(io::Error),
}

fn load_rbh_map<RR: BufRead>(rbh_reader: RR) -> io::Result<HashMap<String, String>> {
    let mut rbh: HashMap<String, String> = HashMap::new();
    for line_res in rbh_reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let (Some(q), Some(s)) = (cols.next(), cols.next()) else {
            continue;
        };
        if !q.is_empty() && !s.is_empty() {
            rbh.insert(q.to_string(), s.to_string());
            rbh.insert(s.to_string(), q.to_string());
        }
    }
    Ok(rbh)
}

fn recruit_blocks_stream<RB: BufRead, W: Write>(
    blocks_reader: RB,
    rbh: &HashMap<String, String>,
    writer: &mut W,
) -> Result<OrthologStats, StreamIoError> {
    let mut stats = OrthologStats::default();
    for line_res in blocks_reader.lines() {
        let line = line_res.map_err(StreamIoError::Read)?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            continue;
        }
        stats.total_rows += 1;

        let mut cols = trimmed.split('\t');
        let pivot = cols.next().unwrap_or("");
        let first_slot = cols.next().unwrap_or(".");

        if first_slot == "." {
            if let Some(partner) = rbh.get(pivot) {
                stats.recruited_rows += 1;
                write!(writer, "{pivot}\t{partner}'").map_err(StreamIoError::Write)?;
            } else {
                stats.gap_rows += 1;
                write!(writer, "{pivot}\t.").map_err(StreamIoError::Write)?;
            }
        } else {
            stats.syntenic_rows += 1;
            write!(writer, "{pivot}\t{first_slot}").map_err(StreamIoError::Write)?;
        }

        for extra in cols {
            write!(writer, "\t{extra}").map_err(StreamIoError::Write)?;
        }
        writeln!(writer).map_err(StreamIoError::Write)?;
    }

    Ok(stats)
}

/// Recruits strict RBH pairs into empty (`.`) **Projection Slots** of a `.blocks` stream,
/// tagging each **Recruited Ortholog** with a trailing `'` (`<gene>'`).
///
/// Existing non-gap syntenic partners are always preserved verbatim.
pub fn make_ortholog_streams<RB: BufRead, RR: BufRead, W: Write>(
    blocks_reader: RB,
    rbh_reader: RR,
    writer: &mut W,
) -> io::Result<OrthologStats> {
    let rbh = load_rbh_map(rbh_reader)?;
    recruit_blocks_stream(blocks_reader, &rbh, writer).map_err(|err| match err {
        StreamIoError::Read(e) | StreamIoError::Write(e) => e,
    })
}

/// Reads a `.blocks` file and a strict `.rbh` file (plain, `.zst`, or `.gz`), recruits RBH
/// partners into empty `.` slots as `<gene>'`, and atomically writes the `.ortholog` table to
/// `output_path`.
pub fn make_ortholog(
    blocks_path: &Path,
    rbh_path: &Path,
    output_path: &Path,
) -> Result<OrthologStats, ProjectError> {
    if paths_match(output_path, blocks_path) || paths_match(output_path, rbh_path) {
        return Err(IoError::WriteFile {
            path: output_path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "ortholog output path must not match input blocks or RBH path",
            ),
        }
        .into());
    }

    // Load RBH map completely before opening blocks or creating staged output.
    let rbh_reader = open_reader(rbh_path)?;
    let rbh = load_rbh_map(rbh_reader).map_err(|source| IoError::ReadFile {
        path: rbh_path.to_path_buf(),
        source,
    })?;

    let blocks_reader = open_reader(blocks_path)?;

    let (staged, file) =
        StagedTempFile::create_sibling(output_path, "ortholog").map_err(|source| {
            IoError::WriteFile {
                path: output_path.to_path_buf(),
                source,
            }
        })?;
    let mut writer =
        wrap_writer(file, CompressionCodec::None).map_err(|source| IoError::WriteFile {
            path: output_path.to_path_buf(),
            source,
        })?;

    let stats =
        recruit_blocks_stream(blocks_reader, &rbh, &mut writer).map_err(|err| match err {
            StreamIoError::Read(source) => IoError::ReadFile {
                path: blocks_path.to_path_buf(),
                source,
            },
            StreamIoError::Write(source) => IoError::WriteFile {
                path: output_path.to_path_buf(),
                source,
            },
        })?;

    let file = writer.finish().map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;
    drop(file);

    staged.commit().map_err(|source| IoError::WriteFile {
        path: output_path.to_path_buf(),
        source,
    })?;

    Ok(stats)
}
