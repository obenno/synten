//! BED gene-rank indexing, streaming `BlastTab` parsing, transparent compression,
//! and `.anchors` / `.simple` / `.blocks` I/O.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use flate2::Compression as GzipCompression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use thiserror::Error;
use zstd::stream::read::Decoder as ZstdDecoder;
use zstd::stream::write::Encoder as ZstdEncoder;

const IO_BUF_CAPACITY: usize = 64 * 1024;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const GZIP_MAGIC: [u8; 2] = [0x1F, 0x8B];
const ZSTD_DEFAULT_LEVEL: i32 = 3;
const MAX_TEMP_CREATE_ATTEMPTS: usize = 1024;

static STAGED_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Structured I/O and parsing errors with source path and 1-based line context.
#[derive(Debug, Error)]
pub enum IoError {
    #[error("failed to read {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to write {path}: {source}")]
    WriteFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("I/O error in {source_name}: {source}")]
    Stream {
        source_name: String,
        #[source]
        source: io::Error,
    },
    #[error("{source_name}:{line}: malformed BED row: {message}")]
    MalformedBed {
        source_name: String,
        line: usize,
        message: String,
    },
    #[error(
        "{source_name}:{line}: duplicate gene_id '{gene_id}' (first seen at line {first_line}); pass --jcvi-compat for last-wins behavior"
    )]
    DuplicateGeneId {
        source_name: String,
        line: usize,
        gene_id: String,
        first_line: usize,
    },
    #[error("{source_name}:{line}: malformed BlastTab row: {message}")]
    MalformedBlastTab {
        source_name: String,
        line: usize,
        message: String,
    },
    #[error("{source_name}:{line}: malformed anchor row: {message}")]
    MalformedAnchor {
        source_name: String,
        line: usize,
        message: String,
    },
}

/// Concrete compression codec detected on input or selected for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompressionCodec {
    None,
    Zstd,
    Gzip,
}

impl CompressionCodec {
    /// Returns the conventional file extension (without leading dot), if compressed.
    #[inline]
    pub const fn extension(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Zstd => Some("zst"),
            Self::Gzip => Some("gz"),
        }
    }
}

/// Output compression policy matching `--compress <auto|zst|gz|none>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum CompressMode {
    /// Use fast streaming `zstd` for bulky alignment tables and plain text for small synteny outputs.
    #[default]
    Auto,
    /// Use `zstd` for bulky alignment tables and plain text for small synteny outputs.
    Zst,
    /// Use `gzip` for bulky alignment tables and plain text for small synteny outputs.
    Gz,
    /// Emit plain text everywhere.
    None,
}

impl CompressMode {
    /// Default compression mode for canonical (`Auto`) vs `--jcvi-compat` (`None`).
    #[inline]
    pub const fn default_for(jcvi_compat: bool) -> Self {
        if jcvi_compat { Self::None } else { Self::Auto }
    }

    /// Resolves the concrete codec for a given artifact class.
    #[inline]
    pub const fn resolve_for(self, kind: ArtifactKind) -> CompressionCodec {
        match kind {
            ArtifactKind::SmallSynteny => CompressionCodec::None,
            ArtifactKind::BulkyAlignment => match self {
                Self::Auto | Self::Zst => CompressionCodec::Zstd,
                Self::Gz => CompressionCodec::Gzip,
                Self::None => CompressionCodec::None,
            },
        }
    }
}

/// Classification of generated pipeline outputs for `--compress` resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtifactKind {
    /// Bulky tabular alignment streams (`.last`, `.last.filtered`).
    BulkyAlignment,
    /// Small synteny outputs (`.anchors`, `.lifted.anchors`, `.simple`, `.blocks`, `.ortholog`, `.rbh`, `.<qa>x<qb>`).
    SmallSynteny,
}

/// Detects `.zst` (`28 B5 2F FD`) or `.gz` (`1F 8B`) compression from leading magic bytes.
#[inline]
pub fn detect_compression(prefix: &[u8]) -> CompressionCodec {
    if prefix.len() >= ZSTD_MAGIC.len() && prefix[..ZSTD_MAGIC.len()] == ZSTD_MAGIC {
        CompressionCodec::Zstd
    } else if prefix.len() >= GZIP_MAGIC.len() && prefix[..GZIP_MAGIC.len()] == GZIP_MAGIC {
        CompressionCodec::Gzip
    } else {
        CompressionCodec::None
    }
}

/// Appends the codec's extension (`.zst` or `.gz`) to `base_path` if not already present,
/// preserving multi-dot bioinformatics filenames such as `A.B.last.filtered`.
pub fn resolve_output_path(base_path: impl AsRef<Path>, codec: CompressionCodec) -> PathBuf {
    let base = base_path.as_ref();
    let Some(ext) = codec.extension() else {
        return base.to_path_buf();
    };
    if base.extension().and_then(|e| e.to_str()) == Some(ext) {
        return base.to_path_buf();
    }
    let mut os: OsString = base.as_os_str().to_os_string();
    os.push(".");
    os.push(ext);
    PathBuf::from(os)
}

/// Strips a single trailing `.zst` or `.gz` extension if present.
pub fn strip_compression_ext(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    match path.extension().and_then(|e| e.to_str()) {
        Some("zst" | "gz") => path.with_extension(""),
        _ => path.to_path_buf(),
    }
}

/// Strips an optional trailing compression extension (`.zst`/`.gz`) and then an optional
/// `.anchors` extension, returning the prefix path.
pub fn strip_anchors_ext(path: impl AsRef<Path>) -> PathBuf {
    let stripped = strip_compression_ext(path);
    if stripped.extension().and_then(|e| e.to_str()) == Some("anchors") {
        stripped.with_extension("")
    } else {
        stripped
    }
}

/// Rebases `path`'s filename into `out_dir` when `out_dir` is `Some(dir)`, otherwise returns `path`.
pub fn rebase_filename_to_dir(path: impl AsRef<Path>, out_dir: Option<&Path>) -> PathBuf {
    let path = path.as_ref();
    match out_dir {
        Some(dir) => match path.file_name() {
            Some(name) => dir.join(name),
            None => path.to_path_buf(),
        },
        None => path.to_path_buf(),
    }
}

/// Returns `true` if `a` and `b` resolve to the same canonical filesystem path (falling back to
/// lexical equality if either path does not yet exist on disk).
pub fn paths_match(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// RAII handle for an atomic sibling temporary file created via `create_new(true)`.
///
/// The temporary file is unlinked automatically on drop unless committed via [`Self::commit`].
pub struct StagedTempFile {
    temp_path: PathBuf,
    target_path: PathBuf,
    armed: bool,
}

impl StagedTempFile {
    /// Creates a unique sibling temporary file next to `target_path` using `O_CREAT | O_EXCL`
    /// (`create_new(true)`), returning the RAII guard alongside the open [`File`] handle.
    pub fn create_sibling(target_path: impl AsRef<Path>, label: &str) -> io::Result<(Self, File)> {
        let target_path = target_path.as_ref();
        let parent = match target_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let pid = std::process::id();
        for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
            let seq = STAGED_TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let candidate = parent.join(format!(".synten-{label}-{pid}-{seq}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    return Ok((
                        Self {
                            temp_path: candidate,
                            target_path: target_path.to_path_buf(),
                            armed: true,
                        },
                        file,
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "exhausted unique staging filenames for {label} alongside {}",
                target_path.display()
            ),
        ))
    }

    /// Returns the path of the staged temporary file.
    #[inline]
    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }

    /// Returns the final destination path this staged file will commit to.
    #[inline]
    pub fn target_path(&self) -> &Path {
        &self.target_path
    }

    /// Atomically renames the staged temporary file to `target_path` and disarms cleanup.
    ///
    /// Callers must flush and close the associated file handle before calling `commit`.
    pub fn commit(mut self) -> io::Result<PathBuf> {
        std::fs::rename(&self.temp_path, &self.target_path)?;
        self.armed = false;
        Ok(self.target_path.clone())
    }
}

impl Drop for StagedTempFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.temp_path);
        }
    }
}

/// Resolves an existing input artifact by checking `base_path`, `<base_path>.zst`, then `<base_path>.gz`.
pub fn resolve_existing_input_path(base_path: impl AsRef<Path>) -> Option<PathBuf> {
    let base = base_path.as_ref();
    let candidates = [
        base.to_path_buf(),
        resolve_output_path(base, CompressionCodec::Zstd),
        resolve_output_path(base, CompressionCodec::Gzip),
    ];
    candidates.into_iter().find(|candidate| candidate.is_file())
}

fn read_magic_prefix<R: Read>(mut reader: R) -> io::Result<([u8; 4], usize, R)> {
    let mut buf = [0u8; 4];
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok((buf, filled, reader))
}

/// Wraps any [`Read`] stream in a transparently decompressing buffered reader based on magic bytes.
pub fn wrap_reader<R: Read + 'static>(
    reader: R,
    source_name: impl Into<String>,
) -> Result<Box<dyn BufRead>, IoError> {
    let source_name = source_name.into();
    let (prefix, len, inner) = read_magic_prefix(reader).map_err(|source| IoError::Stream {
        source_name: source_name.clone(),
        source,
    })?;
    let codec = detect_compression(&prefix[..len]);
    let chained = Cursor::new(prefix[..len].to_vec()).chain(inner);

    match codec {
        CompressionCodec::None => Ok(Box::new(BufReader::with_capacity(IO_BUF_CAPACITY, chained))),
        CompressionCodec::Gzip => Ok(Box::new(BufReader::with_capacity(
            IO_BUF_CAPACITY,
            MultiGzDecoder::new(chained),
        ))),
        CompressionCodec::Zstd => {
            let decoder = ZstdDecoder::new(chained).map_err(|source| IoError::Stream {
                source_name,
                source,
            })?;
            Ok(Box::new(BufReader::with_capacity(IO_BUF_CAPACITY, decoder)))
        }
    }
}

/// Opens a file and transparently decompresses `.zst` or `.gz` streams by magic bytes.
pub fn open_reader(path: impl AsRef<Path>) -> Result<Box<dyn BufRead>, IoError> {
    let path = path.as_ref();
    let file = File::open(path).map_err(|source| IoError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    wrap_reader(file, path.display().to_string()).map_err(|err| match err {
        IoError::Stream { source, .. } => IoError::ReadFile {
            path: path.to_path_buf(),
            source,
        },
        other => other,
    })
}

enum WriterInner<W: Write> {
    Plain(BufWriter<W>),
    Zstd(BufWriter<ZstdEncoder<'static, W>>),
    Gzip(BufWriter<GzEncoder<W>>),
}

/// Buffered writer supporting plain text, streaming `zstd`, and streaming `gzip`.
///
/// Call [`CompressedWriter::finish`] to flush and finalize the stream and surface any I/O error.
pub struct CompressedWriter<W: Write = File> {
    inner: Option<WriterInner<W>>,
    codec: CompressionCodec,
}

impl<W: Write> CompressedWriter<W> {
    /// Returns the codec configured for this writer.
    #[inline]
    pub const fn codec(&self) -> CompressionCodec {
        self.codec
    }

    /// Flushes buffered data and finalizes the compression frame, returning the underlying writer.
    pub fn finish(mut self) -> io::Result<W> {
        let inner = self
            .inner
            .take()
            .expect("CompressedWriter already finished");
        Self::finish_inner(inner)
    }

    fn finish_inner(inner: WriterInner<W>) -> io::Result<W> {
        match inner {
            WriterInner::Plain(buf) => buf.into_inner().map_err(|e| e.into_error()),
            WriterInner::Zstd(buf) => {
                let encoder = buf.into_inner().map_err(|e| e.into_error())?;
                encoder.finish()
            }
            WriterInner::Gzip(buf) => {
                let encoder = buf.into_inner().map_err(|e| e.into_error())?;
                encoder.finish()
            }
        }
    }
}

impl<W: Write> Write for CompressedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.inner.as_mut().expect("CompressedWriter finished") {
            WriterInner::Plain(w) => w.write(buf),
            WriterInner::Zstd(w) => w.write(buf),
            WriterInner::Gzip(w) => w.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.inner.as_mut().expect("CompressedWriter finished") {
            WriterInner::Plain(w) => w.flush(),
            WriterInner::Zstd(w) => w.flush(),
            WriterInner::Gzip(w) => w.flush(),
        }
    }
}

impl<W: Write> Drop for CompressedWriter<W> {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let _ = Self::finish_inner(inner);
        }
    }
}

/// Wraps any [`Write`] sink in a buffered [`CompressedWriter`] using the requested codec.
pub fn wrap_writer<W: Write>(
    writer: W,
    codec: CompressionCodec,
) -> io::Result<CompressedWriter<W>> {
    let inner = match codec {
        CompressionCodec::None => {
            WriterInner::Plain(BufWriter::with_capacity(IO_BUF_CAPACITY, writer))
        }
        CompressionCodec::Zstd => {
            let encoder = ZstdEncoder::new(writer, ZSTD_DEFAULT_LEVEL)?;
            WriterInner::Zstd(BufWriter::with_capacity(IO_BUF_CAPACITY, encoder))
        }
        CompressionCodec::Gzip => {
            let encoder = GzEncoder::new(writer, GzipCompression::default());
            WriterInner::Gzip(BufWriter::with_capacity(IO_BUF_CAPACITY, encoder))
        }
    };
    Ok(CompressedWriter {
        inner: Some(inner),
        codec,
    })
}

/// Creates a buffered file writer configured with the given [`CompressionCodec`].
pub fn create_writer(
    path: impl AsRef<Path>,
    codec: CompressionCodec,
) -> Result<CompressedWriter<File>, IoError> {
    let path = path.as_ref();
    let file = File::create(path).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    wrap_writer(file, codec).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })
}

/// Resolves the output path for `(base_path, kind, mode)` and opens the matching [`CompressedWriter`].
pub fn create_writer_for_mode(
    base_path: impl AsRef<Path>,
    kind: ArtifactKind,
    mode: CompressMode,
) -> Result<(PathBuf, CompressedWriter<File>), IoError> {
    let codec = mode.resolve_for(kind);
    let path = resolve_output_path(base_path, codec);
    let writer = create_writer(&path, codec)?;
    Ok((path, writer))
}

fn strip_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_non_zero = digits
        .iter()
        .position(|&b| b != b'0')
        .unwrap_or(digits.len());
    &digits[first_non_zero..]
}

/// Natural-sort comparator matching JCVI's `natsort_key(seqid)` ordering
/// (e.g., `Chr2` < `Chr10`), with overflow-free arbitrary-length integer runs
/// and deterministic lexicographic tie-breaking.
pub fn natsort_cmp(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ai = 0;
    let mut bi = 0;

    loop {
        let a_text_start = ai;
        while ai < ab.len() && !ab[ai].is_ascii_digit() {
            ai += 1;
        }
        let b_text_start = bi;
        while bi < bb.len() && !bb[bi].is_ascii_digit() {
            bi += 1;
        }
        match ab[a_text_start..ai].cmp(&bb[b_text_start..bi]) {
            Ordering::Equal => {}
            non_eq => return non_eq,
        }

        match (ai < ab.len(), bi < bb.len()) {
            (false, false) => return a.cmp(b),
            (false, true) => return Ordering::Less,
            (true, false) => return Ordering::Greater,
            (true, true) => {}
        }

        let a_num_start = ai;
        while ai < ab.len() && ab[ai].is_ascii_digit() {
            ai += 1;
        }
        let b_num_start = bi;
        while bi < bb.len() && bb[bi].is_ascii_digit() {
            bi += 1;
        }
        let a_digits = strip_leading_zeros(&ab[a_num_start..ai]);
        let b_digits = strip_leading_zeros(&bb[b_num_start..bi]);
        match a_digits
            .len()
            .cmp(&b_digits.len())
            .then_with(|| a_digits.cmp(b_digits))
        {
            Ordering::Equal => {}
            non_eq => return non_eq,
        }
    }
}

/// 0-based genome-wide ordinal position of a [`Gene`] when ordered by
/// `(natsort_key(seqid), start, gene_id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeneRank(pub u32);

impl GeneRank {
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn abs_diff(self, other: Self) -> u32 {
        self.0.abs_diff(other.0)
    }

    #[inline]
    pub const fn saturating_sub(self, delta: u32) -> Self {
        Self(self.0.saturating_sub(delta))
    }

    #[inline]
    pub const fn saturating_add(self, delta: u32) -> Self {
        Self(self.0.saturating_add(delta))
    }
}

/// An annotated genomic locus on a chromosome or scaffold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gene {
    pub seqid: String,
    /// 1-based inclusive start coordinate (`start0 + 1`).
    pub start: u64,
    /// 1-based inclusive end coordinate.
    pub end: u64,
    pub gene_id: String,
    pub score: Option<String>,
    pub strand: Option<String>,
    pub rank: GeneRank,
}

impl Gene {
    /// Genomic span used when electing a tandem cluster representative (`abs(end - start)`).
    #[inline]
    pub const fn span(&self) -> u64 {
        self.end.abs_diff(self.start)
    }
}

/// Options controlling BED parsing and duplicate-ID handling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BedParseOptions {
    /// When `true`, emulate JCVI's last-wins duplicate `gene_id` behavior instead of failing fast.
    pub jcvi_compat: bool,
}

/// Natural-sorted genome-wide index mapping `gene_id` and [`GeneRank`] to [`Gene`] records.
#[derive(Debug, Clone)]
pub struct BedIndex {
    genes: Vec<Gene>,
    by_id: HashMap<String, GeneRank>,
}

impl BedIndex {
    /// Loads a BED file (plain, `.zst`, or `.gz`) and builds its natural-sorted [`GeneRank`] index.
    pub fn from_path(path: impl AsRef<Path>, options: BedParseOptions) -> Result<Self, IoError> {
        let path = path.as_ref();
        let reader = open_reader(path)?;
        Self::from_reader(reader, path.display().to_string(), options)
    }

    /// Parses BED records from a buffered reader and builds a natural-sorted [`GeneRank`] index.
    pub fn from_reader<R: BufRead>(
        mut reader: R,
        source_name: impl Into<String>,
        options: BedParseOptions,
    ) -> Result<Self, IoError> {
        let source_name = source_name.into();
        let mut genes = Vec::new();
        let mut seen_lines: HashMap<String, usize> = HashMap::new();
        let mut line_buf = String::new();
        let mut line_number = 0usize;

        loop {
            line_buf.clear();
            let bytes = reader
                .read_line(&mut line_buf)
                .map_err(|source| IoError::Stream {
                    source_name: source_name.clone(),
                    source,
                })?;
            if bytes == 0 {
                break;
            }
            line_number += 1;

            let line = trim_line_end(&line_buf);
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            let mut cols = line.split('\t');
            let seqid = cols.next().unwrap_or_default();
            let start0_raw = cols.next();
            let end_raw = cols.next();
            let gene_id_raw = cols.next();

            let (Some(start0_str), Some(end_str), Some(gene_id)) =
                (start0_raw, end_raw, gene_id_raw)
            else {
                return Err(IoError::MalformedBed {
                    source_name,
                    line: line_number,
                    message: "expected at least 4 tab-delimited columns (fewer than 4 found)"
                        .to_string(),
                });
            };

            if seqid.is_empty() {
                return Err(IoError::MalformedBed {
                    source_name,
                    line: line_number,
                    message: "empty seqid in column 1".to_string(),
                });
            }
            if gene_id.is_empty() {
                return Err(IoError::MalformedBed {
                    source_name,
                    line: line_number,
                    message: "empty gene_id in column 4".to_string(),
                });
            }

            let start0: u64 = start0_str.parse().map_err(|_| IoError::MalformedBed {
                source_name: source_name.clone(),
                line: line_number,
                message: format!("invalid integer start coordinate '{start0_str}'"),
            })?;
            let end: u64 = end_str.parse().map_err(|_| IoError::MalformedBed {
                source_name: source_name.clone(),
                line: line_number,
                message: format!("invalid integer end coordinate '{end_str}'"),
            })?;
            if end < start0 {
                return Err(IoError::MalformedBed {
                    source_name,
                    line: line_number,
                    message: format!("end coordinate ({end}) is less than start0 ({start0})"),
                });
            }
            let start = start0.checked_add(1).ok_or_else(|| IoError::MalformedBed {
                source_name: source_name.clone(),
                line: line_number,
                message: format!("start coordinate overflow for '{start0_str}'"),
            })?;

            if !options.jcvi_compat {
                if let Some(&first_line) = seen_lines.get(gene_id) {
                    return Err(IoError::DuplicateGeneId {
                        source_name,
                        line: line_number,
                        gene_id: gene_id.to_string(),
                        first_line,
                    });
                }
                seen_lines.insert(gene_id.to_string(), line_number);
            }

            let score = cols.next().map(str::to_string);
            let strand = cols.next().map(str::to_string);

            genes.push(Gene {
                seqid: seqid.to_string(),
                start,
                end,
                gene_id: gene_id.to_string(),
                score,
                strand,
                rank: GeneRank(0),
            });
        }

        genes.sort_by(|a, b| {
            natsort_cmp(&a.seqid, &b.seqid)
                .then_with(|| a.start.cmp(&b.start))
                .then_with(|| a.gene_id.cmp(&b.gene_id))
        });

        let mut by_id = HashMap::with_capacity(genes.len());
        for (idx, gene) in genes.iter_mut().enumerate() {
            let rank = u32::try_from(idx).map_err(|_| IoError::MalformedBed {
                source_name: source_name.clone(),
                line: line_number,
                message: format!("BED record count exceeds u32::MAX ({idx})"),
            })?;
            let gene_rank = GeneRank(rank);
            gene.rank = gene_rank;
            by_id.insert(gene.gene_id.clone(), gene_rank);
        }

        Ok(Self { genes, by_id })
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.genes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.genes.is_empty()
    }

    #[inline]
    pub fn genes(&self) -> &[Gene] {
        &self.genes
    }

    #[inline]
    pub fn rank_of(&self, gene_id: &str) -> Option<GeneRank> {
        self.by_id.get(gene_id).copied()
    }

    #[inline]
    pub fn by_rank(&self, rank: GeneRank) -> Option<&Gene> {
        self.genes.get(rank.as_usize())
    }

    #[inline]
    pub fn get(&self, gene_id: &str) -> Option<&Gene> {
        self.rank_of(gene_id).and_then(|rank| self.by_rank(rank))
    }

    #[inline]
    pub fn contains(&self, gene_id: &str) -> bool {
        self.by_id.contains_key(gene_id)
    }
}

#[inline]
fn trim_line_end(s: &str) -> &str {
    s.trim_end_matches(['\r', '\n'])
}

/// An individual pairwise sequence alignment (12-column `BlastTab` row) before
/// identifier normalization or filtering.
#[derive(Debug, Clone, PartialEq)]
pub struct RawHit {
    pub query: String,
    pub subject: String,
    pub pctid: f64,
    pub hitlen: u64,
    pub nmismatch: u64,
    pub ngaps: u64,
    pub qstart: u64,
    pub qstop: u64,
    pub sstart: u64,
    pub sstop: u64,
    pub evalue: f64,
    pub score: f64,
    /// Verbatim tab-delimited columns 3..=12 (`pctid\thitlen\t...\tscore`) preserved for `.filtered` emission.
    pub raw_tail: String,
    /// 1-based line number in the input stream.
    pub line_number: usize,
}

#[inline]
fn write_blasttab_row<W: Write>(
    writer: &mut W,
    query: &str,
    subject: &str,
    raw_tail: &str,
) -> io::Result<()> {
    writeln!(writer, "{query}\t{subject}\t{raw_tail}")
}

impl RawHit {
    /// Truncates the bit score toward zero as an integer, matching JCVI's `int(score)`.
    #[inline]
    pub fn score_int(&self) -> i64 {
        self.score as i64
    }

    /// Writes this hit as a 12-column `BlastTab` line with the supplied query and subject IDs
    /// while preserving raw columns 3..=12 verbatim.
    pub fn write_with_ids<W: Write>(
        &self,
        writer: &mut W,
        query: &str,
        subject: &str,
    ) -> io::Result<()> {
        write_blasttab_row(writer, query, subject, &self.raw_tail)
    }

    /// Writes this hit as a 12-column `BlastTab` line with its original query and subject IDs.
    pub fn write_raw<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        self.write_with_ids(writer, &self.query, &self.subject)
    }
}

/// Zero-allocation borrowed view of one parsed 12-column `BlastTab` row backed by
/// [`BlastTabReader`]'s internal line buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlastTabLine<'a> {
    pub query: &'a str,
    pub subject: &'a str,
    pub pctid: f64,
    pub hitlen: u64,
    pub nmismatch: u64,
    pub ngaps: u64,
    pub qstart: u64,
    pub qstop: u64,
    pub sstart: u64,
    pub sstop: u64,
    pub evalue: f64,
    pub score: f64,
    /// Verbatim tab-delimited columns 3..=12 (`pctid\thitlen\t...\tscore`).
    pub raw_tail: &'a str,
    /// 1-based line number in the input stream.
    pub line_number: usize,
}

impl BlastTabLine<'_> {
    /// Converts this borrowed row into an owned [`RawHit`].
    pub fn to_raw_hit(&self) -> RawHit {
        RawHit {
            query: self.query.to_string(),
            subject: self.subject.to_string(),
            pctid: self.pctid,
            hitlen: self.hitlen,
            nmismatch: self.nmismatch,
            ngaps: self.ngaps,
            qstart: self.qstart,
            qstop: self.qstop,
            sstart: self.sstart,
            sstop: self.sstop,
            evalue: self.evalue,
            score: self.score,
            raw_tail: self.raw_tail.to_string(),
            line_number: self.line_number,
        }
    }

    /// Truncates the bit score toward zero as an integer, matching JCVI's `int(score)`.
    #[inline]
    pub fn score_int(&self) -> i64 {
        self.score as i64
    }

    /// Writes this hit as a 12-column `BlastTab` line with the supplied query and subject IDs
    /// while preserving raw columns 3..=12 verbatim.
    pub fn write_with_ids<W: Write>(
        &self,
        writer: &mut W,
        query: &str,
        subject: &str,
    ) -> io::Result<()> {
        write_blasttab_row(writer, query, subject, self.raw_tail)
    }

    /// Writes this hit as a 12-column `BlastTab` line with its original query and subject IDs.
    pub fn write_raw<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        self.write_with_ids(writer, self.query, self.subject)
    }
}

/// Single streaming `BlastTab` parser shared across saved hit files (`.last`, `.last.zst`,
/// `.last.gz`, `.filtered`) and live `lastal` stdout.
///
/// Reuses a single internal line buffer so memory usage stays `O(max_line_len)` independent of
/// total file size.
pub struct BlastTabReader<R: BufRead> {
    reader: R,
    source_name: String,
    line_buf: String,
    line_number: usize,
}

impl BlastTabReader<Box<dyn BufRead>> {
    /// Opens a `BlastTab` file with transparent `.zst`/`.gz`/plain decompression.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, IoError> {
        let path = path.as_ref();
        let reader = open_reader(path)?;
        Ok(Self::new(reader, path.display().to_string()))
    }
}

impl<R: BufRead> BlastTabReader<R> {
    /// Creates a streaming parser over any buffered reader (saved file or `lastal` stdout).
    pub fn new(reader: R, source_name: impl Into<String>) -> Self {
        Self {
            reader,
            source_name: source_name.into(),
            line_buf: String::new(),
            line_number: 0,
        }
    }

    /// Returns the human-readable source name used in diagnostics.
    #[inline]
    pub fn source_name(&self) -> &str {
        &self.source_name
    }

    /// Returns the 1-based line number of the most recently read line (`0` before any reads).
    #[inline]
    pub fn line_number(&self) -> usize {
        self.line_number
    }

    /// Returns the current capacity (in bytes) of the reusable line buffer.
    #[inline]
    pub fn line_buffer_capacity(&self) -> usize {
        self.line_buf.capacity()
    }

    /// Reads and parses the next non-blank, non-comment `BlastTab` row without allocating
    /// per-row strings.
    pub fn next_line(&mut self) -> Result<Option<BlastTabLine<'_>>, IoError> {
        loop {
            self.line_buf.clear();
            let bytes = self
                .reader
                .read_line(&mut self.line_buf)
                .map_err(|source| IoError::Stream {
                    source_name: self.source_name.clone(),
                    source,
                })?;
            if bytes == 0 {
                return Ok(None);
            }
            self.line_number += 1;

            let trimmed = trim_line_end(&self.line_buf).trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                break;
            }
        }

        let line = trim_line_end(&self.line_buf);
        let parsed = parse_blasttab_line(line, &self.source_name, self.line_number)?;
        Ok(Some(parsed))
    }

    /// Reads and parses the next `BlastTab` row into an owned [`RawHit`].
    pub fn next_hit(&mut self) -> Result<Option<RawHit>, IoError> {
        Ok(self.next_line()?.map(|line| line.to_raw_hit()))
    }
}

impl<R: BufRead> Iterator for BlastTabReader<R> {
    type Item = Result<RawHit, IoError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_hit().transpose()
    }
}

fn parse_blasttab_line<'a>(
    line: &'a str,
    source_name: &str,
    line_number: usize,
) -> Result<BlastTabLine<'a>, IoError> {
    let mut fields = [""; 12];
    let mut tail_start = 0usize;
    let mut tail_end = line.len();
    let mut offset = 0usize;
    let mut count = 0usize;

    for field in line.split('\t') {
        if count == 2 {
            tail_start = offset;
        }
        if count < 12 {
            fields[count] = field;
            if count == 11 {
                tail_end = offset + field.len();
            }
            count += 1;
        }
        offset += field.len() + 1;
        if count == 12 {
            break;
        }
    }

    if count < 12 {
        return Err(IoError::MalformedBlastTab {
            source_name: source_name.to_string(),
            line: line_number,
            message: format!(
                "expected at least 12 tab-delimited columns (fewer than 12 found: {count})"
            ),
        });
    }

    let query = fields[0];
    let subject = fields[1];
    if query.is_empty() {
        return Err(IoError::MalformedBlastTab {
            source_name: source_name.to_string(),
            line: line_number,
            message: "empty query ID in column 1".to_string(),
        });
    }
    if subject.is_empty() {
        return Err(IoError::MalformedBlastTab {
            source_name: source_name.to_string(),
            line: line_number,
            message: "empty subject ID in column 2".to_string(),
        });
    }

    let pctid = parse_finite_f64(fields[2], "pctid", source_name, line_number)?;
    let hitlen = parse_blast_u64(fields[3], "hitlen", source_name, line_number)?;
    let nmismatch = parse_blast_u64(fields[4], "nmismatch", source_name, line_number)?;
    let ngaps = parse_blast_u64(fields[5], "ngaps", source_name, line_number)?;
    let qstart = parse_blast_u64(fields[6], "qstart", source_name, line_number)?;
    let qstop = parse_blast_u64(fields[7], "qstop", source_name, line_number)?;
    let sstart = parse_blast_u64(fields[8], "sstart", source_name, line_number)?;
    let sstop = parse_blast_u64(fields[9], "sstop", source_name, line_number)?;
    let evalue = parse_finite_f64(fields[10], "evalue", source_name, line_number)?;
    let score = parse_finite_f64(fields[11], "score", source_name, line_number)?;

    Ok(BlastTabLine {
        query,
        subject,
        pctid,
        hitlen,
        nmismatch,
        ngaps,
        qstart,
        qstop,
        sstart,
        sstop,
        evalue,
        score,
        raw_tail: &line[tail_start..tail_end],
        line_number,
    })
}

fn parse_finite_f64(
    raw: &str,
    col_name: &str,
    source_name: &str,
    line: usize,
) -> Result<f64, IoError> {
    let val: f64 = raw.parse().map_err(|_| IoError::MalformedBlastTab {
        source_name: source_name.to_string(),
        line,
        message: format!("invalid {col_name} float '{raw}'"),
    })?;
    if !val.is_finite() {
        return Err(IoError::MalformedBlastTab {
            source_name: source_name.to_string(),
            line,
            message: format!("non-finite {col_name} value '{raw}'"),
        });
    }
    Ok(val)
}

fn parse_blast_u64(
    raw: &str,
    col_name: &str,
    source_name: &str,
    line: usize,
) -> Result<u64, IoError> {
    raw.parse().map_err(|_| IoError::MalformedBlastTab {
        source_name: source_name.to_string(),
        line,
        message: format!("invalid {col_name} integer '{raw}'"),
    })
}

/// Provenance of an [`Anchor`] within a [`SyntenyBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorProvenance {
    /// Discovered during initial `synteny scan` clustering (`<int(score)>`).
    Scanned,
    /// Rescued during `synteny liftover` (`<int(score)>L`).
    Lifted,
}

/// Integer anchor score preserving `Scanned` vs `Lifted` (`L`) provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnchorScore {
    pub value: i64,
    pub provenance: AnchorProvenance,
}

impl AnchorScore {
    #[inline]
    pub const fn scanned(value: i64) -> Self {
        Self {
            value,
            provenance: AnchorProvenance::Scanned,
        }
    }

    #[inline]
    pub const fn lifted(value: i64) -> Self {
        Self {
            value,
            provenance: AnchorProvenance::Lifted,
        }
    }

    #[inline]
    pub const fn is_lifted(self) -> bool {
        matches!(self.provenance, AnchorProvenance::Lifted)
    }

    /// Replaces the numeric score while preserving [`AnchorProvenance`].
    #[inline]
    pub const fn with_value(self, value: i64) -> Self {
        Self {
            value,
            provenance: self.provenance,
        }
    }
}

impl fmt::Display for AnchorScore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.provenance {
            AnchorProvenance::Scanned => write!(f, "{}", self.value),
            AnchorProvenance::Lifted => write!(f, "{}L", self.value),
        }
    }
}

/// Error returned when parsing an [`AnchorScore`] string fails.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid anchor score '{0}'")]
pub struct ParseAnchorScoreError(pub String);

impl FromStr for AnchorScore {
    type Err = ParseAnchorScoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (digits, provenance) = match s.strip_suffix('L') {
            Some(prefix) => (prefix, AnchorProvenance::Lifted),
            None => (s, AnchorProvenance::Scanned),
        };
        let value: i64 = digits
            .parse()
            .map_err(|_| ParseAnchorScoreError(s.to_string()))?;
        Ok(Self { value, provenance })
    }
}

/// A homologous gene pair assigned to a [`SyntenyBlock`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Anchor {
    pub query: String,
    pub subject: String,
    pub score: AnchorScore,
}

/// A collinear cluster of [`Anchor`] records linking a query segment to a subject segment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyntenyBlock {
    pub anchors: Vec<Anchor>,
}

impl SyntenyBlock {
    pub fn new(anchors: Vec<Anchor>) -> Self {
        Self { anchors }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }
}

/// Reads `###`-delimited `.anchors` / `.lifted.anchors` from a file (plain, `.zst`, or `.gz`).
pub fn read_anchors(path: impl AsRef<Path>) -> Result<Vec<SyntenyBlock>, IoError> {
    let path = path.as_ref();
    let reader = open_reader(path)?;
    read_anchors_from_reader(reader, path.display().to_string())
}

/// Reads `###`-delimited `.anchors` / `.lifted.anchors` from a buffered reader.
pub fn read_anchors_from_reader<R: BufRead>(
    mut reader: R,
    source_name: impl Into<String>,
) -> Result<Vec<SyntenyBlock>, IoError> {
    let source_name = source_name.into();
    let mut blocks = Vec::new();
    let mut current: Vec<Anchor> = Vec::new();
    let mut line_buf = String::new();
    let mut line_number = 0usize;

    loop {
        line_buf.clear();
        let bytes = reader
            .read_line(&mut line_buf)
            .map_err(|source| IoError::Stream {
                source_name: source_name.clone(),
                source,
            })?;
        if bytes == 0 {
            break;
        }
        line_number += 1;

        let line = trim_line_end(&line_buf);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("###") {
            if !current.is_empty() {
                blocks.push(SyntenyBlock::new(std::mem::take(&mut current)));
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }

        let mut cols = line.split('\t');
        let query = cols.next();
        let subject = cols.next();
        let score_raw = cols.next();
        let extra = cols.next();

        let (Some(query), Some(subject), Some(score_raw), None) =
            (query, subject, score_raw, extra)
        else {
            return Err(IoError::MalformedAnchor {
                source_name,
                line: line_number,
                message: "expected exactly 3 tab-delimited columns (query, subject, score)"
                    .to_string(),
            });
        };

        if query.is_empty() {
            return Err(IoError::MalformedAnchor {
                source_name,
                line: line_number,
                message: "empty query gene ID in column 1".to_string(),
            });
        }
        if subject.is_empty() {
            return Err(IoError::MalformedAnchor {
                source_name,
                line: line_number,
                message: "empty subject gene ID in column 2".to_string(),
            });
        }

        let score = AnchorScore::from_str(score_raw).map_err(|_| IoError::MalformedAnchor {
            source_name: source_name.clone(),
            line: line_number,
            message: format!("invalid anchor score '{score_raw}'"),
        })?;

        current.push(Anchor {
            query: query.to_string(),
            subject: subject.to_string(),
            score,
        });
    }

    if !current.is_empty() {
        blocks.push(SyntenyBlock::new(current));
    }

    Ok(blocks)
}

/// Writes `###`-delimited [`SyntenyBlock`] records preserving block order, row order, and
/// `<int(score)>` / `<int(score)>L` provenance.
pub fn write_anchors<W: Write>(writer: &mut W, blocks: &[SyntenyBlock]) -> io::Result<()> {
    for block in blocks {
        if block.is_empty() {
            continue;
        }
        writeln!(writer, "###")?;
        for anchor in &block.anchors {
            writeln!(
                writer,
                "{}\t{}\t{}",
                anchor.query, anchor.subject, anchor.score
            )?;
        }
    }
    Ok(())
}

/// Writes `###`-delimited `.anchors` / `.lifted.anchors` to a plain-text file.
pub fn write_anchors_to_path(
    path: impl AsRef<Path>,
    blocks: &[SyntenyBlock],
) -> Result<(), IoError> {
    let path = path.as_ref();
    let mut writer = create_writer(path, CompressionCodec::None)?;
    write_anchors(&mut writer, blocks).map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    writer.finish().map_err(|source| IoError::WriteFile {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}
