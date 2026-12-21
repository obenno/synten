//! Downstream reporting and screening utilities (`screen`, `simple`, `depth`, `summary`).

use std::collections::{BTreeMap, HashSet};
use std::fmt::{self, Write as FmtWrite};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::io::{
    BedIndex, CompressionCodec, GeneRank, IoError, SyntenyBlock, create_writer, open_reader,
    read_anchors, rebase_filename_to_dir, strip_compression_ext, write_anchors_to_path,
};
use crate::scan::DEFAULT_INTRABOUND;

/// Canonical header for `synteny simple` (column names match the emitted data order).
pub const CANONICAL_SIMPLE_HEADER: &str =
    "StartGeneA\tEndGeneA\tStartGeneB\tEndGeneB\tScore\tOrientation";
/// Legacy JCVI header for `synteny simple` (`Orientation` and `Score` swapped vs data columns).
pub const JCVI_SIMPLE_HEADER: &str =
    "StartGeneA\tEndGeneA\tStartGeneB\tEndGeneB\tOrientation\tScore";

/// Structured errors returned by reporting utilities.
#[derive(Debug, Error)]
pub enum ReportError {
    #[error(transparent)]
    Io(#[from] IoError),
    #[error("block {block_index}: {side} gene '{gene_id}' not found in BED index")]
    MissingGene {
        block_index: usize,
        side: &'static str,
        gene_id: String,
    },
    #[error("failed to parse block ID '{token}' in {path}")]
    InvalidBlockId { path: PathBuf, token: String },
    #[error("BED gene count ({bed_len}) does not match depth vector length ({depth_len})")]
    DepthLengthMismatch { bed_len: usize, depth_len: usize },
}

/// Relative collinearity orientation of a [`SyntenyBlock`] determined by OLS slope sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    Plus,
    Minus,
}

impl Orientation {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Minus => "-",
        }
    }
}

impl fmt::Display for Orientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One 6-column row of a `.simple` block summary table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleBlock {
    pub start_gene_a: String,
    pub end_gene_a: String,
    pub start_gene_b: String,
    pub end_gene_b: String,
    pub score: u64,
    pub orientation: Orientation,
}

/// Configuration for `synteny simple` output formatting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimpleConfig {
    /// Suppress the header line when `true`.
    pub noheader: bool,
    /// Emit JCVI's swapped `Orientation\tScore` header quirk when `true` and `!noheader`.
    pub jcvi_compat: bool,
}

#[derive(Debug, Clone)]
struct BlockGeometry<'a> {
    qseqid: &'a str,
    sseqid: &'a str,
    min_qi: GeneRank,
    max_qi: GeneRank,
    min_si: GeneRank,
    max_si: GeneRank,
    pairs: Vec<(u32, u32)>,
}

impl BlockGeometry<'_> {
    #[inline]
    fn aspan(&self) -> usize {
        (self.max_qi.as_u32() - self.min_qi.as_u32()) as usize + 1
    }

    #[inline]
    fn bspan(&self) -> usize {
        (self.max_si.as_u32() - self.min_si.as_u32()) as usize + 1
    }

    fn orientation(&self) -> Orientation {
        let n = self.pairs.len();
        if n < 2 {
            return Orientation::Plus;
        }
        let n_f = n as f64;
        let mean_x = self.pairs.iter().map(|&(x, _)| f64::from(x)).sum::<f64>() / n_f;
        let mean_y = self.pairs.iter().map(|&(_, y)| f64::from(y)).sum::<f64>() / n_f;
        let mut s_xx = 0.0f64;
        let mut s_xy = 0.0f64;
        for &(x, y) in &self.pairs {
            let dx = f64::from(x) - mean_x;
            let dy = f64::from(y) - mean_y;
            s_xx += dx * dx;
            s_xy += dx * dy;
        }
        if s_xx == 0.0 {
            return Orientation::Plus;
        }
        let slope = s_xy / s_xx;
        if slope < 0.0 {
            Orientation::Minus
        } else {
            Orientation::Plus
        }
    }
}

fn project_block<'a>(
    block_index: usize,
    block: &SyntenyBlock,
    qbed: &'a BedIndex,
    sbed: &'a BedIndex,
) -> Result<Option<BlockGeometry<'a>>, ReportError> {
    if block.is_empty() {
        return Ok(None);
    }

    let mut min_qi = u32::MAX;
    let mut max_qi = 0u32;
    let mut min_si = u32::MAX;
    let mut max_si = 0u32;
    let mut pairs = Vec::with_capacity(block.len());

    for anchor in &block.anchors {
        let qgene = qbed
            .get(&anchor.query)
            .ok_or_else(|| ReportError::MissingGene {
                block_index,
                side: "query",
                gene_id: anchor.query.clone(),
            })?;
        let sgene = sbed
            .get(&anchor.subject)
            .ok_or_else(|| ReportError::MissingGene {
                block_index,
                side: "subject",
                gene_id: anchor.subject.clone(),
            })?;

        let qi = qgene.rank.as_u32();
        let si = sgene.rank.as_u32();
        min_qi = min_qi.min(qi);
        max_qi = max_qi.max(qi);
        min_si = min_si.min(si);
        max_si = max_si.max(si);
        pairs.push((qi, si));
    }

    let min_q_rank = GeneRank(min_qi);
    let min_s_rank = GeneRank(min_si);
    let qseqid = qbed
        .by_rank(min_q_rank)
        .expect("min_qi derived from qbed")
        .seqid
        .as_str();
    let sseqid = sbed
        .by_rank(min_s_rank)
        .expect("min_si derived from sbed")
        .seqid
        .as_str();

    Ok(Some(BlockGeometry {
        qseqid,
        sseqid,
        min_qi: min_q_rank,
        max_qi: GeneRank(max_qi),
        min_si: min_s_rank,
        max_si: GeneRank(max_si),
        pairs,
    }))
}

/// Derives the default `.simple` output path from an `.anchors` (or `.anchors.new`) input path
/// by stripping any `.zst`/`.gz` compression suffix and replacing the final file extension with
/// `.simple` (matching JCVI's `anchorfile.rsplit(".", 1)[0] + ".simple"` while preserving dots in
/// parent directories), optionally rebasing into `out_dir`.
///
/// Examples:
/// - `A.B.anchors` -> `A.B.simple`
/// - `A.B.anchors.zst` -> `A.B.simple`
/// - `A.B.anchors.new` -> `A.B.anchors.simple`
pub fn default_simple_path(anchors_path: impl AsRef<Path>, out_dir: Option<&Path>) -> PathBuf {
    let stripped = strip_compression_ext(anchors_path);
    let simple = stripped.with_extension("simple");
    rebase_filename_to_dir(simple, out_dir)
}

/// Converts [`SyntenyBlock`] records into 6-column [`SimpleBlock`] summaries.
pub fn build_simple_blocks(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
) -> Result<Vec<SimpleBlock>, ReportError> {
    let mut rows = Vec::with_capacity(blocks.len());
    for (idx, block) in blocks.iter().enumerate() {
        let Some(geom) = project_block(idx, block, qbed, sbed)? else {
            continue;
        };
        let start_gene_a = qbed
            .by_rank(geom.min_qi)
            .expect("min_qi derived from qbed")
            .gene_id
            .clone();
        let end_gene_a = qbed
            .by_rank(geom.max_qi)
            .expect("max_qi derived from qbed")
            .gene_id
            .clone();
        let start_gene_b = sbed
            .by_rank(geom.min_si)
            .expect("min_si derived from sbed")
            .gene_id
            .clone();
        let end_gene_b = sbed
            .by_rank(geom.max_si)
            .expect("max_si derived from sbed")
            .gene_id
            .clone();
        let score = ((geom.aspan() as f64) * (geom.bspan() as f64)).sqrt() as u64;
        let orientation = geom.orientation();
        rows.push(SimpleBlock {
            start_gene_a,
            end_gene_a,
            start_gene_b,
            end_gene_b,
            score,
            orientation,
        });
    }
    Ok(rows)
}

/// Writes `.simple` block rows (and optional header) to a writer.
pub fn write_simple<W: Write>(
    writer: &mut W,
    rows: &[SimpleBlock],
    config: &SimpleConfig,
) -> io::Result<()> {
    if !config.noheader {
        let header = if config.jcvi_compat {
            JCVI_SIMPLE_HEADER
        } else {
            CANONICAL_SIMPLE_HEADER
        };
        writeln!(writer, "{header}")?;
    }
    for row in rows {
        writeln!(
            writer,
            "{}\t{}\t{}\t{}\t{}\t{}",
            row.start_gene_a,
            row.end_gene_a,
            row.start_gene_b,
            row.end_gene_b,
            row.score,
            row.orientation
        )?;
    }
    Ok(())
}

/// Writes `.simple` block rows to a plain-text file.
pub fn write_simple_to_path(
    path: impl AsRef<Path>,
    rows: &[SimpleBlock],
    config: &SimpleConfig,
) -> Result<(), IoError> {
    let path = path.as_ref();
    let mut writer = create_writer(path, CompressionCodec::None)?;
    write_simple(&mut writer, rows, config).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Reads an `.anchors` file, computes `.simple` rows, and writes them to `output_path`.
pub fn simple_to_file(
    anchors_path: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &SimpleConfig,
) -> Result<Vec<SimpleBlock>, ReportError> {
    let blocks = read_anchors(anchors_path)?;
    let rows = build_simple_blocks(&blocks, qbed, sbed)?;
    write_simple_to_path(output_path, &rows, config)?;
    Ok(rows)
}

/// Configuration for `synteny screen` block filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenConfig {
    /// Optional set of allowed 0-based block indices (e.g., from `quota` output).
    pub ids: Option<HashSet<usize>>,
    /// Optional set of allowed chromosome/seqid names (both query and subject must be in set).
    pub seqids: Option<HashSet<String>>,
    /// Optional set of allowed `(qseqid, sseqid)` pairs (matched symmetrically on Self Comparison).
    pub seqpairs: Option<HashSet<(String, String)>>,
    /// Minimum number of anchor rows per block (`block.len() >= minsize`).
    pub minsize: usize,
    /// Minimum rank span on both query and subject axes (`aspan >= minspan && bspan >= minspan`).
    pub minspan: usize,
    /// Minimum same-chromosome range distance on Self Comparison (`0` disables filtering).
    pub intrabound: u32,
    /// Whether this screening operates on a Self Comparison.
    pub is_self: bool,
    /// Also emit `<out_no_ext>.simple` with `--noheader` semantics.
    pub emit_simple: bool,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        Self {
            ids: None,
            seqids: None,
            seqpairs: None,
            minsize: 0,
            minspan: 0,
            intrabound: DEFAULT_INTRABOUND,
            is_self: false,
            emit_simple: false,
        }
    }
}

/// Output of `synteny screen`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenResult {
    pub blocks: Vec<SyntenyBlock>,
    pub input_block_count: usize,
    pub retained_block_count: usize,
}

/// Parses a file containing comma- and/or whitespace-separated 0-based block IDs.
pub fn parse_ids_file(path: impl AsRef<Path>) -> Result<HashSet<usize>, ReportError> {
    let path = path.as_ref();
    let mut reader = open_reader(path)?;
    let mut content = String::new();
    reader
        .read_to_string(&mut content)
        .map_err(|source| IoError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;

    let mut ids = HashSet::new();
    for token in content.split(|c: char| c == ',' || c.is_whitespace()) {
        if token.is_empty() {
            continue;
        }
        let id = token
            .parse::<usize>()
            .map_err(|_| ReportError::InvalidBlockId {
                path: path.to_path_buf(),
                token: token.to_string(),
            })?;
        ids.insert(id);
    }
    Ok(ids)
}

/// True 1D interval distance (edge-to-edge gap): `0` when `[a_min, a_max]` and `[b_min, b_max]`
/// overlap or touch, and `right_min - left_max` when disjoint (ordering `left_min <= right_min`).
#[inline]
fn range_distance(a_min: u32, a_max: u32, b_min: u32, b_max: u32) -> u32 {
    let (left_max, right_min) = if a_min <= b_min {
        (a_max, b_min)
    } else {
        (b_max, a_min)
    };
    right_min.saturating_sub(left_max)
}

/// Filters [`SyntenyBlock`] records according to [`ScreenConfig`], preserving block order.
pub fn screen_blocks(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScreenConfig,
) -> Result<ScreenResult, ReportError> {
    let sbed = if config.is_self { qbed } else { sbed };
    let seqpairs_lookup: Option<HashSet<(&str, &str)>> = config.seqpairs.as_ref().map(|pairs| {
        let mut set = HashSet::with_capacity(if config.is_self {
            pairs.len() * 2
        } else {
            pairs.len()
        });
        for (a, b) in pairs {
            set.insert((a.as_str(), b.as_str()));
            if config.is_self {
                set.insert((b.as_str(), a.as_str()));
            }
        }
        set
    });
    let mut retained = Vec::new();

    for (idx, block) in blocks.iter().enumerate() {
        if let Some(ids) = &config.ids {
            if !ids.contains(&idx) {
                continue;
            }
        }
        if block.len() < config.minsize {
            continue;
        }
        let Some(geom) = project_block(idx, block, qbed, sbed)? else {
            continue;
        };

        if let Some(seqids) = &config.seqids {
            if !seqids.contains(geom.qseqid) || !seqids.contains(geom.sseqid) {
                continue;
            }
        }

        if let Some(seqpairs) = &seqpairs_lookup {
            if !seqpairs.contains(&(geom.qseqid, geom.sseqid)) {
                continue;
            }
        }

        if config.minspan > 0 && (geom.aspan() < config.minspan || geom.bspan() < config.minspan) {
            continue;
        }

        if config.is_self && config.intrabound > 0 && geom.qseqid == geom.sseqid {
            let dist = range_distance(
                geom.min_qi.as_u32(),
                geom.max_qi.as_u32(),
                geom.min_si.as_u32(),
                geom.max_si.as_u32(),
            );
            if dist < config.intrabound {
                continue;
            }
        }

        retained.push(block.clone());
    }

    let retained_block_count = retained.len();
    Ok(ScreenResult {
        blocks: retained,
        input_block_count: blocks.len(),
        retained_block_count,
    })
}

/// Reads an `.anchors` file, screens blocks, writes `output_path`, and optionally writes `<output_no_ext>.simple`.
pub fn screen_to_file(
    anchors_path: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    config: &ScreenConfig,
) -> Result<ScreenResult, ReportError> {
    let output_path = output_path.as_ref();
    let sbed = if config.is_self { qbed } else { sbed };
    let blocks = read_anchors(anchors_path)?;
    let res = screen_blocks(&blocks, qbed, sbed, config)?;
    write_anchors_to_path(output_path, &res.blocks)?;

    if config.emit_simple {
        let simple_rows = build_simple_blocks(&res.blocks, qbed, sbed)?;
        let simple_path = default_simple_path(output_path, None);
        write_simple_to_path(
            &simple_path,
            &simple_rows,
            &SimpleConfig {
                noheader: true,
                jcvi_compat: false,
            },
        )?;
    }

    Ok(res)
}

/// Sweep-line syntenic depth distribution across a single genome (`[0, total_genes)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeDepth {
    pub total_genes: usize,
    pub depth_counts: BTreeMap<usize, usize>,
    pub peak_depth: usize,
    pub per_gene_depths: Vec<usize>,
}

/// Output of `synteny depth` (`subject` is `None` on Self Comparison).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthResult {
    pub query: GenomeDepth,
    pub subject: Option<GenomeDepth>,
}

fn find_cumulative_peak_90(depth_counts: &BTreeMap<usize, usize>, total_genes: usize) -> usize {
    if total_genes == 0 {
        return 0;
    }
    let threshold = (total_genes as u128) * 9;
    let mut cum: u128 = 0;
    let mut last_depth = 0usize;
    for (&depth, &count) in depth_counts {
        cum += count as u128;
        last_depth = depth;
        if cum * 10 >= threshold {
            return depth;
        }
    }
    last_depth
}

fn sweep_genome_depth(ranges: &[(u32, u32)], total_genes: usize) -> GenomeDepth {
    if total_genes == 0 {
        return GenomeDepth {
            total_genes: 0,
            depth_counts: BTreeMap::new(),
            peak_depth: 0,
            per_gene_depths: Vec::new(),
        };
    }

    // JCVI `range_depth` overlays half-open `[min_rank, max_rank)` block intervals over
    // `[0, total_genes)`, so each block increments at `min_rank` and decrements at `max_rank`.
    let mut events: Vec<(usize, isize)> = Vec::with_capacity(ranges.len() * 2);
    for &(start, end) in ranges {
        let s = (start as usize).min(total_genes);
        let e = (end as usize).min(total_genes);
        if s < e {
            events.push((s, 1));
            events.push((e, -1));
        }
    }
    events.sort_unstable_by_key(|&(pos, _)| pos);

    let mut depth_counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut per_gene_depths = vec![0usize; total_genes];
    let mut cursor = 0usize;
    let mut current_depth: isize = 0;

    let mut idx = 0usize;
    while idx < events.len() {
        let pos = events[idx].0;
        if pos > cursor {
            let depth = current_depth as usize;
            *depth_counts.entry(depth).or_insert(0) += pos - cursor;
            for slot in &mut per_gene_depths[cursor..pos] {
                *slot = depth;
            }
            cursor = pos;
        }
        while idx < events.len() && events[idx].0 == pos {
            current_depth += events[idx].1;
            idx += 1;
        }
    }

    if cursor < total_genes {
        let depth = current_depth as usize;
        *depth_counts.entry(depth).or_insert(0) += total_genes - cursor;
        for slot in &mut per_gene_depths[cursor..total_genes] {
            *slot = depth;
        }
    }

    let peak_depth = find_cumulative_peak_90(&depth_counts, total_genes);
    GenomeDepth {
        total_genes,
        depth_counts,
        peak_depth,
        per_gene_depths,
    }
}

/// Computes exact sweep-line syntenic coverage depth over `[0, len(bed))` for query (and subject
/// when `!is_self`). On Self Comparison, subject block intervals are merged into query intervals.
pub fn compute_depth(
    blocks: &[SyntenyBlock],
    qbed: &BedIndex,
    sbed: &BedIndex,
    is_self: bool,
) -> Result<DepthResult, ReportError> {
    let sbed = if is_self { qbed } else { sbed };
    let mut qranges: Vec<(u32, u32)> = Vec::with_capacity(blocks.len());
    let mut sranges: Vec<(u32, u32)> = Vec::with_capacity(blocks.len());

    for (idx, block) in blocks.iter().enumerate() {
        let Some(geom) = project_block(idx, block, qbed, sbed)? else {
            continue;
        };
        qranges.push((geom.min_qi.as_u32(), geom.max_qi.as_u32()));
        sranges.push((geom.min_si.as_u32(), geom.max_si.as_u32()));
    }

    if is_self {
        qranges.extend(sranges);
        let query = sweep_genome_depth(&qranges, qbed.len());
        Ok(DepthResult {
            query,
            subject: None,
        })
    } else {
        let query = sweep_genome_depth(&qranges, qbed.len());
        let subject = sweep_genome_depth(&sranges, sbed.len());
        Ok(DepthResult {
            query,
            subject: Some(subject),
        })
    }
}

fn write_genome_depth_rows<W: Write>(
    writer: &mut W,
    path: &Path,
    bed: &BedIndex,
    depth: &GenomeDepth,
) -> Result<(), ReportError> {
    for (gene, &d) in bed.genes().iter().zip(depth.per_gene_depths.iter()) {
        writeln!(writer, "{}\t{d}", gene.gene_id).map_err(|source| IoError::WriteFile {
            path: path.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// Writes per-gene syntenic depth (`<gene_id>\t<depth>\n`) for a single genome in natural-sorted
/// BED order.
pub fn write_depth_file(
    path: impl AsRef<Path>,
    bed: &BedIndex,
    depth: &GenomeDepth,
) -> Result<(), ReportError> {
    if bed.len() != depth.per_gene_depths.len() {
        return Err(ReportError::DepthLengthMismatch {
            bed_len: bed.len(),
            depth_len: depth.per_gene_depths.len(),
        });
    }
    let path = path.as_ref();
    let mut writer = create_writer(path, CompressionCodec::None)?;
    write_genome_depth_rows(&mut writer, path, bed, depth)?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Writes per-gene syntenic depth (`<gene_id>\t<depth>\n`) for query — and subject when
/// `result.subject.is_some()` (cross-species) — matching JCVI `synteny depth --depthfile`.
pub fn write_depth_result(
    path: impl AsRef<Path>,
    result: &DepthResult,
    qbed: &BedIndex,
    sbed: &BedIndex,
) -> Result<(), ReportError> {
    if qbed.len() != result.query.per_gene_depths.len() {
        return Err(ReportError::DepthLengthMismatch {
            bed_len: qbed.len(),
            depth_len: result.query.per_gene_depths.len(),
        });
    }
    if let Some(subject) = &result.subject {
        if sbed.len() != subject.per_gene_depths.len() {
            return Err(ReportError::DepthLengthMismatch {
                bed_len: sbed.len(),
                depth_len: subject.per_gene_depths.len(),
            });
        }
    }
    let path = path.as_ref();
    let mut writer = create_writer(path, CompressionCodec::None)?;
    write_genome_depth_rows(&mut writer, path, qbed, &result.query)?;
    if let Some(subject) = &result.subject {
        write_genome_depth_rows(&mut writer, path, sbed, subject)?;
    }
    writer.finish().map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

fn format_one_genome_depth(out: &mut String, label: &str, depth: &GenomeDepth) {
    let _ = writeln!(out, "Genome {label} ({} genes):", depth.total_genes);
    if depth.total_genes == 0 {
        let _ = writeln!(out, "Estimated syntenic depth (0.9 cumulative): 0");
        return;
    }
    let total_f = depth.total_genes as f64;
    for (&d, &count) in &depth.depth_counts {
        let pct = (count as f64) * 100.0 / total_f;
        let _ = writeln!(out, "Depth {d}: {pct:.2}% ({count})");
    }
    let _ = writeln!(
        out,
        "Estimated syntenic depth (0.9 cumulative): {}",
        depth.peak_depth
    );
}

/// Formats a human-readable percentage histogram and 0.9 cumulative peak report.
pub fn format_depth_report(
    result: &DepthResult,
    query_label: &str,
    subject_label: Option<&str>,
) -> String {
    let mut out = String::new();
    format_one_genome_depth(&mut out, query_label, &result.query);
    if let Some(subject) = &result.subject {
        let label = subject_label.unwrap_or("subject");
        format_one_genome_depth(&mut out, label, subject);
    }
    out
}

/// Descriptive statistics over a collection of block sizes.
#[derive(Debug, Clone, PartialEq)]
pub struct SizeStats {
    pub count: usize,
    pub sum: usize,
    pub min: usize,
    pub max: usize,
    pub mean: f64,
    pub sd: f64,
    pub median: f64,
}

impl Default for SizeStats {
    fn default() -> Self {
        Self {
            count: 0,
            sum: 0,
            min: 0,
            max: 0,
            mean: 0.0,
            sd: 0.0,
            median: 0.0,
        }
    }
}

fn compute_size_stats(values: &[usize]) -> SizeStats {
    let count = values.len();
    if count == 0 {
        return SizeStats::default();
    }

    let mut sorted = values.to_vec();
    sorted.sort_unstable();

    let sum: usize = sorted.iter().sum();
    let min = sorted[0];
    let max = sorted[count - 1];
    let mean = (sum as f64) / (count as f64);
    let variance = sorted
        .iter()
        .map(|&v| {
            let diff = (v as f64) - mean;
            diff * diff
        })
        .sum::<f64>()
        / (count as f64);
    let sd = variance.sqrt();
    let median = if count % 2 == 1 {
        sorted[count / 2] as f64
    } else {
        ((sorted[count / 2 - 1] + sorted[count / 2]) as f64) / 2.0
    };

    SizeStats {
        count,
        sum,
        min,
        max,
        mean,
        sd,
        median,
    }
}

/// Anchor and block summary report produced by `synteny summary`.
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryReport {
    pub block_count: usize,
    pub anchor_count: usize,
    pub raw_sizes: SizeStats,
    pub nr_sizes: SizeStats,
}

/// Computes raw and non-redundant (`min(|{q}|, |{s}|)`) block size summary statistics.
pub fn summarize_blocks(blocks: &[SyntenyBlock]) -> SummaryReport {
    let mut raw: Vec<usize> = Vec::with_capacity(blocks.len());
    let mut nr: Vec<usize> = Vec::with_capacity(blocks.len());

    for block in blocks {
        if block.is_empty() {
            continue;
        }
        raw.push(block.len());
        let unique_q: HashSet<&str> = block.anchors.iter().map(|a| a.query.as_str()).collect();
        let unique_s: HashSet<&str> = block.anchors.iter().map(|a| a.subject.as_str()).collect();
        nr.push(unique_q.len().min(unique_s.len()));
    }

    let raw_sizes = compute_size_stats(&raw);
    let nr_sizes = compute_size_stats(&nr);

    SummaryReport {
        block_count: raw_sizes.count,
        anchor_count: raw_sizes.sum,
        raw_sizes,
        nr_sizes,
    }
}

/// Reads an `.anchors` file (plain, `.zst`, or `.gz`) and computes its [`SummaryReport`].
pub fn summarize_anchors_file(path: impl AsRef<Path>) -> Result<SummaryReport, ReportError> {
    let blocks = read_anchors(path)?;
    Ok(summarize_blocks(&blocks))
}

fn format_size_stats(stats: &SizeStats) -> String {
    format!(
        "Min={} Max={} N={} Mean={:.2} SD={:.2} Median={:.2} Sum={}",
        stats.min, stats.max, stats.count, stats.mean, stats.sd, stats.median, stats.sum
    )
}

/// Formats a [`SummaryReport`] for stdout printing.
pub fn format_summary_report(report: &SummaryReport) -> String {
    format!(
        "A total of {} anchors in {} blocks.\nRaw block sizes: {}\nNR block sizes:  {}\n",
        report.anchor_count,
        report.block_count,
        format_size_stats(&report.raw_sizes),
        format_size_stats(&report.nr_sizes),
    )
}
