//! ID normalization, self-comparison pre-filter, 2-pass C-score filter, best-HSP deduplication, and tandem collapse.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::io::{
    ArtifactKind, BedIndex, BlastTabLine, BlastTabReader, CompressMode, GeneRank, IoError,
    create_writer, read_anchors, resolve_output_path, strip_compression_ext,
};

/// Default minimum C-score ratio (`score / max(best_q, best_s) > cscore`).
pub const DEFAULT_CSCORE: f64 = 0.7;

/// Default maximum same-chromosome rank distance for tandem collapse (`<= tandem_nmax`).
pub const DEFAULT_TANDEM_NMAX: usize = 10;

/// Strict E-value ceiling for hits that participate in tandem cluster discovery (`evalue < 1e-10`).
pub const TANDEM_MAX_EVALUE: f64 = 1e-10;

/// Default percent-identity ceiling for inline self-comparison pre-filtering (`pctid >= self_remove`).
pub const DEFAULT_SELF_REMOVE: f64 = 98.0;

/// Inclusive E-value ceiling for inline self-comparison pre-filtering (`evalue <= 0.01`).
pub const SELF_PREFILTER_MAX_EVALUE: f64 = 0.01;

const MAX_MISSING_ID_EXAMPLES: usize = 5;
const INVERSE_BUF_CAPACITY: usize = 64 * 1024;
const MAX_TEMP_CREATE_ATTEMPTS: usize = 1024;

static INVERSE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Configuration for the `blastfilter` stage.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterConfig {
    /// Strict minimum C-score ratio (`score / max(best_q, best_s) > cscore`). Default: `0.7`.
    pub cscore: f64,
    /// Maximum same-chromosome rank distance for tandem collapse (`<= tandem_nmax`).
    /// Setting `0` disables tandem collapse. Default: `10`.
    pub tandem_nmax: usize,
    /// Whether this is a **Self Comparison** (raw self-hit drop, inline self pre-filter,
    /// upper-triangle `qi <= si` folding, and merged query/subject tandem clusters).
    pub is_self: bool,
    /// Percent-identity threshold for inline self pre-filtering (`pctid >= self_remove && evalue <= 0.01`).
    /// Default: `98.0`.
    pub self_remove: f64,
    /// Preserve raw gene IDs without stripping `|...` or single-character `.N` suffixes.
    pub no_strip_names: bool,
    /// Compression policy for the emitted `.filtered` table (`auto` defaults to `zstd`).
    pub compress: CompressMode,
    /// Emit `<blast>.P{int(self_remove)}L0.inverse` during **Self Comparison** for JCVI parity.
    pub jcvi_compat: bool,
    /// Optional `.anchors` file whose gene pairs are excluded symmetrically before Pass 1 maxima.
    pub exclude_anchors: Option<PathBuf>,
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            cscore: DEFAULT_CSCORE,
            tandem_nmax: DEFAULT_TANDEM_NMAX,
            is_self: false,
            self_remove: DEFAULT_SELF_REMOVE,
            no_strip_names: false,
            compress: CompressMode::Auto,
            jcvi_compat: false,
            exclude_anchors: None,
        }
    }
}

/// Summary counters and diagnostics returned by [`filter_blast_replay`] and [`filter_blast_file`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterStats {
    pub raw_hits: usize,
    pub self_prefiltered_hits: usize,
    pub missing_bed_hits: usize,
    pub missing_id_examples: Vec<String>,
    pub excluded_hits: usize,
    pub cscore_passed_hits: usize,
    pub deduped_hits: usize,
    pub tandem_clusters_q: usize,
    pub tandem_clusters_s: usize,
    pub filtered_hits: usize,
}

/// Concrete paths and statistics emitted by [`filter_blast_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterOutput {
    pub filtered_path: PathBuf,
    pub inverse_path: Option<PathBuf>,
    pub stats: FilterStats,
}

/// Normalizes a raw `BlastTab` gene identifier following JCVI's `gene_name()` rules.
///
/// When `strip_names` is `false` (`--no_strip_names`), returns `raw` verbatim.
/// Otherwise:
/// 1. Truncates at the first `|`.
/// 2. Unless the truncated ID starts with `"ev"`, splits on the last `.` and strips the
///    suffix if and only if its length is 1 character (`.1` stripped, `.10` preserved).
#[inline]
pub fn normalize_gene_id(raw: &str, strip_names: bool) -> &str {
    if !strip_names {
        return raw;
    }
    let trimmed = raw.split('|').next().unwrap_or(raw);
    if trimmed.starts_with("ev") {
        return trimmed;
    }
    if let Some((prefix, suffix)) = trimmed.rsplit_once('.') {
        if suffix.chars().count() == 1 {
            return prefix;
        }
    }
    trimmed
}

fn paths_match(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Detects whether a comparison is a **Self Comparison** from an explicit `--self` flag or
/// matching canonicalized BED paths.
pub fn is_self_comparison(qbed_path: &Path, sbed_path: &Path, explicit_self: bool) -> bool {
    explicit_self || paths_match(qbed_path, sbed_path)
}

/// Returns `true` if a raw hit must be dropped by the inline **Self Comparison** pre-filter
/// (equivalent to JCVI `blast filter --hitlen=0 --pctid=<self_remove> --inverse --noself`).
///
/// Checked *before* ID normalization:
/// - Drops identical raw identifiers (`line.query == line.subject`).
/// - Drops hits with `pctid >= self_remove && evalue <= 0.01 && score >= 0.0`.
#[inline]
pub fn self_prefilter_drops_hit(line: &BlastTabLine<'_>, self_remove: f64) -> bool {
    line.query == line.subject
        || (line.pctid >= self_remove
            && line.evalue <= SELF_PREFILTER_MAX_EVALUE
            && line.score >= 0.0)
}

fn rebase_to_out_dir(blast_path: impl AsRef<Path>, out_dir: Option<&Path>) -> PathBuf {
    let stripped = strip_compression_ext(blast_path);
    match out_dir {
        Some(dir) => match stripped.file_name() {
            Some(name) => dir.join(name),
            None => stripped,
        },
        None => stripped,
    }
}

/// Builds the `--jcvi-compat` self pre-filter output path (`<blast>.P{int(self_remove)}L0.inverse`).
///
/// Idempotent: if the compression-stripped base filename already ends with
/// `.P{int(self_remove)}L0.inverse`, returns that path unchanged.
pub fn inverse_output_path(
    blast_path: impl AsRef<Path>,
    out_dir: Option<&Path>,
    self_remove: f64,
) -> PathBuf {
    let base = rebase_to_out_dir(blast_path, out_dir);
    let suffix = format!(".P{}L0.inverse", self_remove as i64);
    if base
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().ends_with(suffix.as_bytes()))
    {
        return base;
    }
    let mut os: OsString = base.into_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Builds the default uncompressed base path (`<blast>.filtered`) for `blastfilter`.
pub fn default_filtered_path(blast_path: impl AsRef<Path>, out_dir: Option<&Path>) -> PathBuf {
    let base = rebase_to_out_dir(blast_path, out_dir);
    let mut os: OsString = base.into_os_string();
    os.push(".filtered");
    PathBuf::from(os)
}

/// Loads an optional `--exclude` `.anchors` file into a symmetric set of `(GeneRank, GeneRank)` pairs
/// ready for O(1) lookup prior to Pass 1 C-score maxima.
pub fn load_excluded_pairs(
    path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
) -> Result<HashSet<(GeneRank, GeneRank)>, IoError> {
    let blocks = read_anchors(path)?;
    let mut excluded = HashSet::new();
    for block in blocks {
        for anchor in block.anchors {
            if let (Some(qi), Some(si)) =
                (qbed.rank_of(&anchor.query), sbed.rank_of(&anchor.subject))
            {
                excluded.insert((qi, si));
            }
            if let (Some(qi), Some(si)) =
                (qbed.rank_of(&anchor.subject), sbed.rank_of(&anchor.query))
            {
                excluded.insert((qi, si));
            }
        }
    }
    Ok(excluded)
}

#[derive(Debug, Clone)]
struct CandidateHit {
    qi: GeneRank,
    si: GeneRank,
    evalue: f64,
    score: f64,
    raw_tail: String,
}

struct UnionFind {
    parent: Vec<u32>,
}

impl UnionFind {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len as u32).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] as usize != x {
            let p = self.parent[x] as usize;
            self.parent[x] = self.parent[p];
            x = p;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            if ra < rb {
                self.parent[rb] = ra as u32;
            } else {
                self.parent[ra] = rb as u32;
            }
        }
    }
}

fn group_tandem_side(
    mut partner_gene_pairs: Vec<(GeneRank, GeneRank)>,
    bed: &BedIndex,
    tandem_nmax: usize,
    uf: &mut UnionFind,
) {
    partner_gene_pairs.sort_unstable();
    for pair in partner_gene_pairs.windows(2) {
        let (p0, g0) = pair[0];
        let (p1, g1) = pair[1];
        if p0 != p1 {
            continue;
        }
        if (g1.as_u32() - g0.as_u32()) as usize > tandem_nmax {
            continue;
        }
        let seq0 = &bed.by_rank(g0).expect("valid rank").seqid;
        let seq1 = &bed.by_rank(g1).expect("valid rank").seqid;
        if seq0 == seq1 {
            uf.union(g0.as_usize(), g1.as_usize());
        }
    }
}

fn elect_representatives(uf: &mut UnionFind, bed: &BedIndex) -> (Vec<GeneRank>, usize) {
    let n = bed.len();
    let mut best_for_root: Vec<GeneRank> = (0..n as u32).map(GeneRank).collect();
    let mut cluster_size = vec![0usize; n];

    for i in 0..n {
        let root = uf.find(i);
        cluster_size[root] += 1;
        let current_best = best_for_root[root];
        let cand_rank = GeneRank(i as u32);
        if current_best == cand_rank {
            continue;
        }
        let cur_gene = bed.by_rank(current_best).expect("valid rank");
        let cand_gene = bed.by_rank(cand_rank).expect("valid rank");
        if cand_gene.span() > cur_gene.span()
            || (cand_gene.span() == cur_gene.span() && cand_gene.gene_id < cur_gene.gene_id)
        {
            best_for_root[root] = cand_rank;
        }
    }

    let mut rep = Vec::with_capacity(n);
    for i in 0..n {
        let root = uf.find(i);
        rep.push(best_for_root[root]);
    }
    let multi_clusters = cluster_size.iter().filter(|&&sz| sz >= 2).count();
    (rep, multi_clusters)
}

fn collapse_tandems(
    candidates: &mut Vec<CandidateHit>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    tandem_nmax: usize,
    is_self: bool,
) -> (usize, usize) {
    let mut by_subject: Vec<(GeneRank, GeneRank)> = Vec::new();
    let mut by_query: Vec<(GeneRank, GeneRank)> = Vec::new();

    for hit in candidates.iter() {
        if hit.evalue < TANDEM_MAX_EVALUE {
            by_subject.push((hit.si, hit.qi));
            by_query.push((hit.qi, hit.si));
        }
    }

    let (q_rep, s_rep, clusters_q, clusters_s) = if is_self {
        debug_assert_eq!(qbed.len(), sbed.len());
        let mut uf = UnionFind::new(qbed.len());
        group_tandem_side(by_subject, qbed, tandem_nmax, &mut uf);
        group_tandem_side(by_query, sbed, tandem_nmax, &mut uf);
        let (rep, n_clusters) = elect_representatives(&mut uf, qbed);
        (rep.clone(), rep, n_clusters, n_clusters)
    } else {
        let mut q_uf = UnionFind::new(qbed.len());
        let mut s_uf = UnionFind::new(sbed.len());
        group_tandem_side(by_subject, qbed, tandem_nmax, &mut q_uf);
        group_tandem_side(by_query, sbed, tandem_nmax, &mut s_uf);
        let (q_rep, nq) = elect_representatives(&mut q_uf, qbed);
        let (s_rep, ns) = elect_representatives(&mut s_uf, sbed);
        (q_rep, s_rep, nq, ns)
    };

    candidates.retain_mut(|hit| {
        hit.qi = q_rep[hit.qi.as_usize()];
        hit.si = s_rep[hit.si.as_usize()];
        let q_id = &qbed.by_rank(hit.qi).expect("valid q rank").gene_id;
        let s_id = &sbed.by_rank(hit.si).expect("valid s rank").gene_id;
        q_id != s_id
    });

    dedup_best_hsp(candidates);

    (clusters_q, clusters_s)
}

fn dedup_best_hsp(candidates: &mut Vec<CandidateHit>) {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut seen_pairs: HashSet<(GeneRank, GeneRank)> = HashSet::with_capacity(candidates.len());
    candidates.retain(|hit| seen_pairs.insert((hit.qi, hit.si)));
}

enum PreparedHit<'a> {
    Accepted {
        qi: GeneRank,
        si: GeneRank,
    },
    SelfPrefiltered,
    RawSelfIdentical,
    MissingBed {
        missing_q: Option<&'a str>,
        missing_s: Option<&'a str>,
    },
    Excluded,
}

fn prepare_hit<'a>(
    line: &BlastTabLine<'a>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    excluded_pairs: &HashSet<(GeneRank, GeneRank)>,
    config: &FilterConfig,
) -> PreparedHit<'a> {
    if config.is_self {
        if self_prefilter_drops_hit(line, config.self_remove) {
            return PreparedHit::SelfPrefiltered;
        }
    } else if line.query == line.subject {
        return PreparedHit::RawSelfIdentical;
    }

    let strip_names = !config.no_strip_names;
    let norm_q = normalize_gene_id(line.query, strip_names);
    let norm_s = normalize_gene_id(line.subject, strip_names);

    let q_rank = qbed.rank_of(norm_q);
    let s_rank = sbed.rank_of(norm_s);
    let (Some(mut qi), Some(mut si)) = (q_rank, s_rank) else {
        return PreparedHit::MissingBed {
            missing_q: q_rank.is_none().then_some(norm_q),
            missing_s: s_rank.is_none().then_some(norm_s),
        };
    };

    if config.is_self && qi > si {
        std::mem::swap(&mut qi, &mut si);
    }

    if excluded_pairs.contains(&(qi, si)) {
        return PreparedHit::Excluded;
    }

    PreparedHit::Accepted { qi, si }
}

fn record_missing_example(examples: &mut Vec<String>, gene_id: &str) {
    if examples.len() < MAX_MISSING_ID_EXAMPLES && !examples.iter().any(|seen| seen == gene_id) {
        examples.push(gene_id.to_string());
    }
}

fn sibling_temp_path(target_path: &Path, pid: u32, seq: u64) -> PathBuf {
    let mut name = OsString::from(".");
    match target_path.file_name() {
        Some(file_name) => name.push(file_name),
        None => name.push("synten"),
    }
    name.push(format!(".tmp.{pid}.{seq}"));
    match target_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

fn create_sibling_temp_file(target_path: &Path) -> io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = INVERSE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = sibling_temp_path(target_path, pid, seq);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary file alongside {}",
            target_path.display()
        ),
    ))
}

/// Streams `--jcvi-compat` `.P<N>L0.inverse` rows into a unique sibling temporary file and
/// atomically renames it into place only after filtering and `.filtered` emission succeed.
///
/// Opens the sibling temporary file lazily on first write (or on [`Self::commit`] for valid
/// zero-hit inputs) and cleans it up automatically on any error or early drop.
struct StagedInverseFile {
    target_path: PathBuf,
    temp_path: Option<PathBuf>,
    writer: Option<BufWriter<File>>,
}

impl StagedInverseFile {
    fn new(target_path: PathBuf) -> Self {
        Self {
            target_path,
            temp_path: None,
            writer: None,
        }
    }

    fn ensure_open(&mut self) -> io::Result<&mut BufWriter<File>> {
        if self.writer.is_none() {
            let (temp_path, file) = create_sibling_temp_file(&self.target_path)?;
            self.temp_path = Some(temp_path);
            self.writer = Some(BufWriter::with_capacity(INVERSE_BUF_CAPACITY, file));
        }
        Ok(self.writer.as_mut().expect("staged inverse writer opened"))
    }

    fn commit(mut self) -> Result<PathBuf, IoError> {
        let target_path = self.target_path.clone();
        if self.writer.is_none() {
            if let Err(source) = self.ensure_open() {
                return Err(IoError::WriteFile {
                    path: target_path,
                    source,
                });
            }
        }

        if let Some(writer) = self.writer.take() {
            let file = writer.into_inner().map_err(|err| IoError::WriteFile {
                path: target_path.clone(),
                source: err.into_error(),
            })?;
            drop(file);
        }

        let temp_path = self
            .temp_path
            .as_ref()
            .expect("staged inverse temp path initialized");
        std::fs::rename(temp_path, &target_path).map_err(|source| IoError::WriteFile {
            path: target_path.clone(),
            source,
        })?;

        self.temp_path = None;
        Ok(target_path)
    }
}

impl Write for StagedInverseFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.ensure_open()?.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.writer.as_mut() {
            Some(writer) => writer.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for StagedInverseFile {
    fn drop(&mut self) {
        self.writer.take();
        if let Some(temp_path) = self.temp_path.take() {
            let _ = std::fs::remove_file(temp_path);
        }
    }
}

/// Runs the 2-pass disk-spooled `blastfilter` algorithm over a file path on disk.
///
/// Re-opens `blast_path` (supporting plain, `.zst`, and `.gz` inputs transparently) for Pass 1
/// and Pass 2 without buffering all raw hits in RAM.
pub fn filter_blast_file(
    blast_path: impl AsRef<Path>,
    qbed: &BedIndex,
    sbed: &BedIndex,
    output_base_path: impl AsRef<Path>,
    config: &FilterConfig,
) -> Result<FilterOutput, IoError> {
    let blast_path = blast_path.as_ref();
    let output_base_path = output_base_path.as_ref();
    let effective_sbed = if config.is_self { qbed } else { sbed };

    let filtered_codec = config.compress.resolve_for(ArtifactKind::BulkyAlignment);
    let filtered_path = resolve_output_path(output_base_path, filtered_codec);

    if paths_match(blast_path, &filtered_path) {
        return Err(IoError::WriteFile {
            path: filtered_path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "filtered output path must not match the input BlastTab file",
            ),
        });
    }

    let inv_target_path = if config.is_self && config.jcvi_compat {
        let out_dir = output_base_path.parent();
        let inv_path = inverse_output_path(blast_path, out_dir, config.self_remove);
        if paths_match(&filtered_path, &inv_path) {
            return Err(IoError::WriteFile {
                path: filtered_path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "filtered output path must not match the --jcvi-compat inverse output path",
                ),
            });
        }
        (!paths_match(blast_path, &inv_path)).then_some(inv_path)
    } else {
        None
    };

    let excluded_pairs = match &config.exclude_anchors {
        Some(path) => load_excluded_pairs(path, qbed, effective_sbed)?,
        None => HashSet::new(),
    };

    let mut staged_inverse = inv_target_path.map(StagedInverseFile::new);

    let (candidates, stats) = {
        let inv_ref: Option<&mut dyn Write> = staged_inverse
            .as_mut()
            .map(|writer| writer as &mut dyn Write);
        filter_blast_candidates(
            || BlastTabReader::from_path(blast_path),
            qbed,
            effective_sbed,
            &excluded_pairs,
            config,
            inv_ref,
        )?
    };

    let mut filtered_writer = create_writer(&filtered_path, filtered_codec)?;
    write_filtered_candidates(&candidates, qbed, effective_sbed, &mut filtered_writer).map_err(
        |source| IoError::WriteFile {
            path: filtered_path.clone(),
            source,
        },
    )?;
    filtered_writer
        .finish()
        .map_err(|source| IoError::WriteFile {
            path: filtered_path.clone(),
            source,
        })?;

    let inverse_path = match staged_inverse {
        Some(staged) => Some(staged.commit()?),
        None => None,
    };

    Ok(FilterOutput {
        filtered_path,
        inverse_path,
        stats,
    })
}

/// Core 2-pass `blastfilter` implementation over any replayable [`BlastTabReader`] stream.
pub fn filter_blast_replay<R, F, W>(
    open_blast: F,
    qbed: &BedIndex,
    sbed: &BedIndex,
    excluded_pairs: &HashSet<(GeneRank, GeneRank)>,
    config: &FilterConfig,
    filtered_writer: &mut W,
    inverse_writer: Option<&mut dyn Write>,
) -> Result<FilterStats, IoError>
where
    R: BufRead,
    F: FnMut() -> Result<BlastTabReader<R>, IoError>,
    W: Write,
{
    let sbed = if config.is_self { qbed } else { sbed };
    let (candidates, stats) = filter_blast_candidates(
        open_blast,
        qbed,
        sbed,
        excluded_pairs,
        config,
        inverse_writer,
    )?;
    write_filtered_candidates(&candidates, qbed, sbed, filtered_writer).map_err(|source| {
        IoError::Stream {
            source_name: "filtered output".to_string(),
            source,
        }
    })?;
    Ok(stats)
}

fn write_filtered_candidates<W: Write>(
    candidates: &[CandidateHit],
    qbed: &BedIndex,
    sbed: &BedIndex,
    filtered_writer: &mut W,
) -> std::io::Result<()> {
    for hit in candidates {
        let q_id = &qbed.by_rank(hit.qi).expect("valid q rank").gene_id;
        let s_id = &sbed.by_rank(hit.si).expect("valid s rank").gene_id;
        writeln!(filtered_writer, "{q_id}\t{s_id}\t{}", hit.raw_tail)?;
    }
    Ok(())
}

fn filter_blast_candidates<R, F>(
    mut open_blast: F,
    qbed: &BedIndex,
    sbed: &BedIndex,
    excluded_pairs: &HashSet<(GeneRank, GeneRank)>,
    config: &FilterConfig,
    mut inverse_writer: Option<&mut dyn Write>,
) -> Result<(Vec<CandidateHit>, FilterStats), IoError>
where
    R: BufRead,
    F: FnMut() -> Result<BlastTabReader<R>, IoError>,
{
    let sbed = if config.is_self { qbed } else { sbed };
    let mut stats = FilterStats::default();
    let mut best_q = vec![0.0_f64; qbed.len()];
    let mut best_s = vec![0.0_f64; sbed.len()];

    // Pass 1: inline self pre-filter (with optional --jcvi-compat inverse emission),
    // ID normalization, BED lookup, self-folding, --exclude, and shared best_score maxima.
    {
        let mut reader = open_blast()?;
        let source_name = reader.source_name().to_string();
        while let Some(line) = reader.next_line()? {
            stats.raw_hits += 1;

            let prepared = prepare_hit(&line, qbed, sbed, excluded_pairs, config);
            if config.is_self && !matches!(prepared, PreparedHit::SelfPrefiltered) {
                if let Some(mut inv) = inverse_writer.as_deref_mut() {
                    line.write_raw(&mut inv).map_err(|source| IoError::Stream {
                        source_name: source_name.clone(),
                        source,
                    })?;
                }
            }

            match prepared {
                PreparedHit::SelfPrefiltered => {
                    stats.self_prefiltered_hits += 1;
                }
                PreparedHit::RawSelfIdentical => {}
                PreparedHit::MissingBed {
                    missing_q,
                    missing_s,
                } => {
                    stats.missing_bed_hits += 1;
                    if let Some(q) = missing_q {
                        record_missing_example(&mut stats.missing_id_examples, q);
                    }
                    if let Some(s) = missing_s {
                        record_missing_example(&mut stats.missing_id_examples, s);
                    }
                }
                PreparedHit::Excluded => {
                    stats.excluded_hits += 1;
                }
                PreparedHit::Accepted { qi, si } => {
                    let q_idx = qi.as_usize();
                    let s_idx = si.as_usize();
                    if line.score > best_q[q_idx] {
                        best_q[q_idx] = line.score;
                    }
                    if line.score > best_s[s_idx] {
                        best_s[s_idx] = line.score;
                    }
                }
            }
        }
    }

    if stats.missing_bed_hits > 0 {
        eprintln!(
            "warning: dropped {} BlastTab hit(s) with gene IDs absent from BED (examples: {})",
            stats.missing_bed_hits,
            stats.missing_id_examples.join(", ")
        );
    }

    // Reconcile shared best_score[g] across query and subject namespaces (exact JCVI dict semantics).
    if config.is_self {
        for (q_best, s_best) in best_q.iter_mut().zip(best_s.iter_mut()) {
            let shared = q_best.max(*s_best);
            *q_best = shared;
            *s_best = shared;
        }
    } else {
        for gene in qbed.genes() {
            if let Some(s_rank) = sbed.rank_of(&gene.gene_id) {
                let q_idx = gene.rank.as_usize();
                let s_idx = s_rank.as_usize();
                let shared = best_q[q_idx].max(best_s[s_idx]);
                best_q[q_idx] = shared;
                best_s[s_idx] = shared;
            }
        }
    }

    // Pass 2: replay stream and retain hits with strict `score / max(best_q, best_s) > cscore`.
    let mut candidates: Vec<CandidateHit> = Vec::new();
    {
        let mut reader = open_blast()?;
        while let Some(line) = reader.next_line()? {
            let PreparedHit::Accepted { qi, si } =
                prepare_hit(&line, qbed, sbed, excluded_pairs, config)
            else {
                continue;
            };

            let denom = best_q[qi.as_usize()].max(best_s[si.as_usize()]);
            if denom > 0.0 && (line.score / denom) > config.cscore {
                candidates.push(CandidateHit {
                    qi,
                    si,
                    evalue: line.evalue,
                    score: line.score,
                    raw_tail: line.raw_tail.to_string(),
                });
            }
        }
    }
    stats.cscore_passed_hits = candidates.len();

    // Best-HSP deduplication: stable sort by score descending, retain first per (qi, si).
    dedup_best_hsp(&mut candidates);
    stats.deduped_hits = candidates.len();

    // Tandem collapse (skipped when tandem_nmax == 0, matching JCVI).
    if config.tandem_nmax > 0 {
        let (cq, cs) = collapse_tandems(
            &mut candidates,
            qbed,
            sbed,
            config.tandem_nmax,
            config.is_self,
        );
        stats.tandem_clusters_q = cq;
        stats.tandem_clusters_s = cs;
    }

    stats.filtered_hits = candidates.len();

    Ok((candidates, stats))
}
