//! CLI entry point, JCVI MCscan subcommand mimicry, flat aliases, and exit status handling.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use thiserror::Error;

use crate::align::{
    AlignConfig, AlignError, MoleculeMode, append_fasta_ext, default_cpus, run_last_align,
};
use crate::filter::{
    DEFAULT_CSCORE, DEFAULT_SELF_REMOVE, DEFAULT_TANDEM_NMAX, FilterConfig, default_filtered_path,
    filter_blast_file, is_self_comparison,
};
use crate::io::{
    BedIndex, BedParseOptions, CompressMode, CompressionCodec, IoError, paths_match, read_anchors,
    rebase_filename_to_dir, resolve_existing_input_path, resolve_output_path, strip_anchors_ext,
    strip_compression_ext,
};
use crate::liftover::{DEFAULT_DIST as LIFTOVER_DEFAULT_DIST, LiftoverConfig, liftover_to_file};
use crate::project::{
    CscoreConfig, DEFAULT_ITER as PROJECT_DEFAULT_ITER, DEFAULT_NM as PROJECT_DEFAULT_NM,
    DEFAULT_RBH_CUTOFF, McscanConfig, ProjectError, cscore_file, default_blocks_path,
    default_cscore_path, make_ortholog, mcscan_to_file,
};
use crate::quota::{
    DEFAULT_NM as QUOTA_DEFAULT_NM, QuotaConfig, QuotaError, QuotaRatio, quota_anchors_file,
};
use crate::report::{
    ReportError, ScreenConfig, SimpleConfig, compute_depth, default_simple_path,
    format_depth_report, format_summary_report, parse_ids_file, screen_to_file, simple_to_file,
    summarize_anchors_file, write_depth_file,
};
use crate::scan::{
    DEFAULT_DIST as SCAN_DEFAULT_DIST, DEFAULT_INTRABOUND, DEFAULT_MIN_SIZE, ScanConfig, ScanError,
    scan_to_file,
};

#[derive(Debug, Error)]
enum CliError {
    /// Invalid CLI arguments or semantic flag validation failure (exit code 2).
    #[error("{0}")]
    Usage(String),
    /// Runtime, I/O, or stage execution error (exit code 1).
    #[error("{0}")]
    Runtime(String),
}

impl CliError {
    fn exit_code(&self) -> ExitCode {
        match self {
            Self::Usage(_) => ExitCode::from(2),
            Self::Runtime(_) => ExitCode::from(1),
        }
    }
}

impl From<IoError> for CliError {
    fn from(err: IoError) -> Self {
        Self::Runtime(err.to_string())
    }
}

impl From<ScanError> for CliError {
    fn from(err: ScanError) -> Self {
        Self::Runtime(err.to_string())
    }
}

impl From<AlignError> for CliError {
    fn from(err: AlignError) -> Self {
        match err {
            AlignError::InvalidCpus(_) => Self::Usage(err.to_string()),
            other => Self::Runtime(other.to_string()),
        }
    }
}

impl From<QuotaError> for CliError {
    fn from(err: QuotaError) -> Self {
        match err {
            QuotaError::InvalidQuotaRatio { .. } | QuotaError::AsymmetricSelfQuota { .. } => {
                Self::Usage(err.to_string())
            }
            other => Self::Runtime(other.to_string()),
        }
    }
}

impl From<ReportError> for CliError {
    fn from(err: ReportError) -> Self {
        Self::Runtime(err.to_string())
    }
}

impl From<ProjectError> for CliError {
    fn from(err: ProjectError) -> Self {
        match err {
            ProjectError::InvalidIter(_)
            | ProjectError::InvalidCutoff(_)
            | ProjectError::InvalidSelfRemove(_) => Self::Usage(err.to_string()),
            other => Self::Runtime(other.to_string()),
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "synten",
    version,
    about = "Native Rust synteny engine (JCVI MCscan parity + upstream LAST)"
)]
struct Cli {
    #[command(flatten)]
    global: GlobalOpts,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Clone, Args)]
struct GlobalOpts {
    /// Output directory for generated artifacts (defaults to current directory or input directory).
    #[arg(long = "out-dir", alias = "out_dir", global = true, value_name = "DIR")]
    out_dir: Option<PathBuf>,

    /// Output compression policy (`auto` uses zstd for bulky alignment tables; `none` under `--jcvi-compat`).
    #[arg(long, value_enum, global = true)]
    compress: Option<CompressMode>,

    /// Explicitly mark a Self Comparison (also auto-detected from matching BED paths or A == B).
    #[arg(long = "self", global = true)]
    is_self: bool,

    /// Opt-in bug-for-bug JCVI quirk emulation (plain text default, `.P<N>L0.inverse`, last-wins BED, zero-anchor error).
    #[arg(long = "jcvi-compat", alias = "jcvi_compat", global = true)]
    jcvi_compat: bool,
}

impl GlobalOpts {
    fn effective_compress(&self) -> CompressMode {
        self.compress
            .unwrap_or_else(|| CompressMode::default_for(self.jcvi_compat))
    }

    fn bed_options(&self) -> BedParseOptions {
        BedParseOptions {
            jcvi_compat: self.jcvi_compat,
        }
    }

    fn ensure_out_dir(&self) -> Result<(), CliError> {
        if let Some(dir) = &self.out_dir {
            fs::create_dir_all(dir).map_err(|e| {
                CliError::Runtime(format!(
                    "failed to create output directory {}: {e}",
                    dir.display()
                ))
            })?;
        }
        Ok(())
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// JCVI `catalog` subcommand namespace (`ortholog`).
    Catalog(CatalogCommand),

    /// Flat alias for `catalog ortholog`: run pairwise LAST/filter -> scan -> liftover (plus optional `--quota` or `--full`) pipeline.
    Ortholog(OrthologArgs),

    /// Filter raw BlastTab alignments (ID normalization, self pre-filter, C-score, tandem collapse).
    Blastfilter(BlastfilterArgs),

    /// JCVI `synteny` subcommand namespace (`scan`, `liftover`, `mcscan`, `screen`, `simple`, `depth`, `summary`).
    Synteny(SyntenyCommand),

    /// Flat alias for `synteny scan`: cluster filtered hits into synteny anchor blocks.
    Scan(ScanArgs),

    /// Flat alias for `synteny liftover`: rescue nearby raw hits and synchronize anchor scores.
    Liftover(LiftoverArgs),

    /// Screen synteny blocks under a `QUOTA-ALIGN` depth ratio (`--quota=qa:qb`).
    Quota(QuotaArgs),

    /// Flat alias for `synteny mcscan`: project synteny blocks onto pivot genome tracks.
    Mcscan(McscanArgs),

    /// Extract strict reciprocal-best-hit (RBH) pairs from raw BlastTab alignments.
    Cscore(CscoreArgs),

    /// Flat alias for `synteny screen`: filter synteny anchor blocks and optionally emit `.simple`.
    Screen(ScreenArgs),

    /// Flat alias for `synteny simple`: emit 6-column simplified synteny block table.
    Simple(SimpleArgs),

    /// Flat alias for `synteny depth`: compute sweep-line genome coverage depth and 0.9 peak.
    Depth(DepthArgs),

    /// Flat alias for `synteny summary`: print block and anchor summary statistics.
    Summary(SummaryArgs),
}

#[derive(Debug, Args)]
struct CatalogCommand {
    #[command(subcommand)]
    subcommand: CatalogSubcommand,
}

#[derive(Debug, Subcommand)]
enum CatalogSubcommand {
    /// Run pairwise synteny pipeline (live LAST or saved `.last[.zst|.gz]` -> `filter` -> `scan` -> `liftover`, with optional `--quota` or `--full`).
    Ortholog(OrthologArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DbType {
    /// Protein sequences (`.pep`).
    Prot,
    /// Nucleotide / CDS sequences (`.cds`).
    Nucl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum AlignMode {
    /// Protein mode (alias for `--dbtype prot`).
    Protein,
    /// CDS / nucleotide mode (alias for `--dbtype nucl`).
    Cds,
}

#[derive(Debug, Args)]
struct BedArgs {
    /// Query BED file (inferred from `<q>.<s>.*` filename if omitted).
    #[arg(long)]
    qbed: Option<PathBuf>,

    /// Subject BED file (inferred from `<q>.<s>.*` filename if omitted).
    #[arg(long)]
    sbed: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct RawHitOpts {
    /// Percent-identity threshold for inline Self Comparison pre-filtering (`pctid >= self_remove && evalue <= 0.01`).
    #[arg(
        long = "self_remove",
        alias = "self-remove",
        default_value_t = DEFAULT_SELF_REMOVE
    )]
    self_remove: f64,

    /// Preserve raw gene IDs without stripping `|...` or single-character `.N` suffixes.
    #[arg(long = "no_strip_names", alias = "no-strip-names")]
    no_strip_names: bool,
}

#[derive(Debug, Args)]
struct FilterOpts {
    /// Strict minimum C-score ratio (`score / max(best_q, best_s) > cscore`).
    #[arg(long, default_value_t = DEFAULT_CSCORE)]
    cscore: f64,

    /// Maximum same-chromosome rank distance for tandem collapse (`0` disables tandem collapse).
    #[arg(
        long = "tandem_Nmax",
        alias = "tandem-nmax",
        alias = "tandem_nmax",
        default_value_t = DEFAULT_TANDEM_NMAX
    )]
    tandem_nmax: usize,

    /// Optional `.anchors` file whose gene pairs are excluded symmetrically before C-score maxima.
    #[arg(long, value_name = "ANCHORS")]
    exclude: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ScanOpts {
    /// Maximum 2D Chebyshev rank gap (`del_x <= dist && |del_y| <= dist`).
    #[arg(long, default_value_t = SCAN_DEFAULT_DIST)]
    dist: u32,

    /// Minimum distinct genes on both query and subject sides per synteny block.
    #[arg(
        short = 'n',
        long = "min_size",
        alias = "min-size",
        default_value_t = DEFAULT_MIN_SIZE
    )]
    min_size: usize,

    /// Minimum diagonal distance `min(|qi - si|, |qj - sj|)` required to union hits on Self Comparison.
    #[arg(long, default_value_t = DEFAULT_INTRABOUND)]
    intrabound: u32,

    /// Allow zero anchors without failing under `--jcvi-compat`.
    #[arg(long = "ignore_zero_anchor", alias = "ignore-zero-anchor")]
    ignore_zero_anchor: bool,
}

#[derive(Debug, Args)]
struct OrthologArgs {
    /// Query species name or path prefix (resolves `<A>.bed`).
    a: PathBuf,

    /// Subject species name or path prefix (resolves `<B>.bed`).
    b: PathBuf,

    /// Sequence molecule type for live LAST alignment (`prot` or `nucl`; optional when reusing saved `.last`).
    #[arg(long, value_enum)]
    dbtype: Option<DbType>,

    /// Molecule mode alias for `--dbtype` (`protein` or `cds`; optional when reusing saved `.last`).
    #[arg(long, value_enum)]
    mode: Option<AlignMode>,

    #[command(flatten)]
    filter: FilterOpts,

    #[command(flatten)]
    scan: ScanOpts,

    /// Strict Manhattan (L1) distance cutoff for liftover rescue (defaults to `dist / 2`).
    #[arg(long = "liftover_dist", alias = "liftover-dist")]
    liftover_dist: Option<u32>,

    #[command(flatten)]
    raw: RawHitOpts,

    /// Accepted as a silent no-op for drop-in JCVI script compatibility (plotting is out of scope).
    #[arg(long = "no_dotplot", alias = "no-dotplot")]
    no_dotplot: bool,

    /// Number of threads passed to `lastal -P` during live alignment (defaults to available CPUs).
    #[arg(long, value_name = "N")]
    cpus: Option<usize>,

    /// Explicit directory containing upstream `lastdb` and `lastal` executables (skips `PATH`).
    #[arg(long = "last-dir", alias = "last_dir", value_name = "DIR")]
    last_dir: Option<PathBuf>,

    /// Override directory for the content-addressed LAST index cache.
    #[arg(long = "cache-dir", alias = "cache_dir", value_name = "DIR")]
    cache_dir: Option<PathBuf>,

    /// Optional output path to emit a JSON provenance sidecar when running live LAST.
    #[arg(long, value_name = "PATH")]
    provenance: Option<PathBuf>,

    /// Regenerate `<A>.<B>.last` via live LAST even when a saved alignment already exists.
    #[arg(long = "force-align", alias = "force_align")]
    force_align: bool,

    /// Optional `QUOTA-ALIGN` ratio (`qa:qb`) applied post-liftover with `--screen` enabled.
    #[arg(long, value_name = "QA:QB")]
    quota: Option<String>,

    /// Run full bidirectional 1:1 ortholog projection and strict RBH recruitment (`A.B.ortholog`, `B.A.ortholog`).
    #[arg(long)]
    full: bool,
}

#[derive(Debug, Args)]
struct SyntenyCommand {
    #[command(subcommand)]
    subcommand: SyntenySubcommand,
}

#[derive(Debug, Subcommand)]
enum SyntenySubcommand {
    /// Cluster filtered BlastTab hits into 2D single-linkage synteny blocks.
    Scan(ScanArgs),

    /// Rescue nearby raw BlastTab hits under Manhattan (L1) distance and synchronize anchor scores.
    Liftover(LiftoverArgs),

    /// Project synteny blocks onto a pivot reference BED via iterative 1D weighted interval DP.
    Mcscan(McscanArgs),

    /// Filter synteny anchor blocks by IDs, chromosomes, size, span, or self-diagonal distance.
    Screen(ScreenArgs),

    /// Emit 6-column simplified synteny block table with span score and OLS orientation.
    Simple(SimpleArgs),

    /// Compute sweep-line genome syntenic coverage depth, histogram, and 0.9 cumulative peak.
    Depth(DepthArgs),

    /// Summarize block counts, anchor counts, and raw/non-redundant block size distributions.
    Summary(SummaryArgs),
}

#[derive(Debug, Args)]
struct ScanArgs {
    /// Input `.filtered` BlastTab file (plain, `.zst`, or `.gz`).
    filtered: PathBuf,

    /// Output `.anchors` file path.
    anchors: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    #[command(flatten)]
    scan: ScanOpts,

    /// Optional raw BlastTab file to run Manhattan (L1) liftover rescue immediately after scanning.
    #[arg(long, value_name = "BLAST")]
    liftover: Option<PathBuf>,

    /// Strict Manhattan (L1) distance cutoff for `--liftover` (defaults to `dist / 2`).
    #[arg(long = "liftover_dist", alias = "liftover-dist")]
    liftover_dist: Option<u32>,

    #[command(flatten)]
    raw: RawHitOpts,
}

#[derive(Debug, Args)]
struct LiftoverArgs {
    /// Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`).
    blast: PathBuf,

    /// Input `.anchors` file to rescue hits into.
    anchors: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// Strict Manhattan (L1) rank distance cutoff (`0 < d_L1 < dist`).
    #[arg(long, default_value_t = LIFTOVER_DEFAULT_DIST)]
    dist: u32,

    /// Output `.lifted.anchors` path (defaults to `<anchors_stem>.lifted.anchors`).
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    output: Option<PathBuf>,

    #[command(flatten)]
    raw: RawHitOpts,
}

#[derive(Debug, Args)]
struct BlastfilterArgs {
    /// Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`).
    blast: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// Output filtered file base path (defaults to `<blast>.filtered`).
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    output: Option<PathBuf>,

    #[command(flatten)]
    filter: FilterOpts,

    #[command(flatten)]
    raw: RawHitOpts,
}

/// Execute the `synten` CLI with the given argv iterator.
pub fn run<I>(args: I) -> ExitCode
where
    I: IntoIterator<Item = OsString>,
{
    match Cli::try_parse_from(args) {
        Ok(cli) => match dispatch(cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                err.exit_code()
            }
        },
        Err(err) => {
            let _ = err.print();
            if err.exit_code() == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            }
        }
    }
}

fn dispatch(cli: Cli) -> Result<(), CliError> {
    let Some(command) = cli.command else {
        let mut cmd = Cli::command();
        let _ = cmd.print_help();
        println!();
        return Ok(());
    };

    match command {
        Command::Catalog(cmd) => match cmd.subcommand {
            CatalogSubcommand::Ortholog(args) => run_ortholog(&cli.global, &args),
        },
        Command::Ortholog(args) => run_ortholog(&cli.global, &args),
        Command::Blastfilter(args) => run_blastfilter(&cli.global, &args),
        Command::Synteny(cmd) => match cmd.subcommand {
            SyntenySubcommand::Scan(args) => run_scan(&cli.global, &args),
            SyntenySubcommand::Liftover(args) => run_liftover(&cli.global, &args),
            SyntenySubcommand::Mcscan(args) => run_mcscan(&cli.global, &args),
            SyntenySubcommand::Screen(args) => run_screen(&cli.global, &args),
            SyntenySubcommand::Simple(args) => run_simple(&cli.global, &args),
            SyntenySubcommand::Depth(args) => run_depth(&cli.global, &args),
            SyntenySubcommand::Summary(args) => run_summary(&args),
        },
        Command::Scan(args) => run_scan(&cli.global, &args),
        Command::Liftover(args) => run_liftover(&cli.global, &args),
        Command::Quota(args) => run_quota(&cli.global, &args),
        Command::Mcscan(args) => run_mcscan(&cli.global, &args),
        Command::Cscore(args) => run_cscore(&cli.global, &args),
        Command::Screen(args) => run_screen(&cli.global, &args),
        Command::Simple(args) => run_simple(&cli.global, &args),
        Command::Depth(args) => run_depth(&cli.global, &args),
        Command::Summary(args) => run_summary(&args),
    }
}

fn validate_cscore(cscore: f64) -> Result<(), CliError> {
    if !cscore.is_finite() || !(0.0..=1.0).contains(&cscore) {
        return Err(CliError::Usage(format!(
            "invalid --cscore value '{cscore}': expected a finite number in [0.0, 1.0]"
        )));
    }
    Ok(())
}

fn validate_self_remove(self_remove: f64) -> Result<(), CliError> {
    if !self_remove.is_finite() || !(0.0..=100.0).contains(&self_remove) {
        return Err(CliError::Usage(format!(
            "invalid --self_remove value '{self_remove}': expected a finite number in [0.0, 100.0]"
        )));
    }
    Ok(())
}

fn validate_dbtype_mode(dbtype: Option<DbType>, mode: Option<AlignMode>) -> Result<(), CliError> {
    if let (Some(dt), Some(m)) = (dbtype, mode) {
        let matches = matches!(
            (dt, m),
            (DbType::Prot, AlignMode::Protein) | (DbType::Nucl, AlignMode::Cds)
        );
        if !matches {
            return Err(CliError::Usage(
                "conflicting --dbtype and --mode flags (use prot/protein or nucl/cds)".to_string(),
            ));
        }
    }
    Ok(())
}

fn resolve_cpus(cpus: Option<usize>) -> Result<usize, CliError> {
    match cpus {
        Some(0) => Err(CliError::Usage(
            "invalid --cpus value '0': expected >= 1".to_string(),
        )),
        Some(n) => Ok(n),
        None => Ok(default_cpus()),
    }
}

fn resolve_live_molecule_mode(
    dbtype: Option<DbType>,
    mode: Option<AlignMode>,
    jcvi_compat: bool,
    last_filename: &Path,
) -> Result<MoleculeMode, CliError> {
    match (dbtype, mode) {
        (Some(DbType::Prot), _) | (_, Some(AlignMode::Protein)) => Ok(MoleculeMode::Protein),
        (Some(DbType::Nucl), _) | (_, Some(AlignMode::Cds)) => Ok(MoleculeMode::Cds),
        (None, None) if jcvi_compat => Ok(MoleculeMode::Cds),
        (None, None) => Err(CliError::Usage(format!(
            "live LAST alignment for '{}' requires an explicit molecule mode (--dbtype prot / --mode protein or --dbtype nucl / --mode cds); pass --jcvi-compat to restore JCVI's default 'nucl' mode, or provide an existing saved alignment file",
            last_filename.display()
        ))),
    }
}

fn append_bed_ext(prefix: &Path) -> PathBuf {
    let mut os = prefix.as_os_str().to_os_string();
    os.push(".bed");
    PathBuf::from(os)
}

fn join_pair_filename(a_name: &std::ffi::OsStr, b_name: &std::ffi::OsStr, suffix: &str) -> PathBuf {
    let mut os = a_name.to_os_string();
    os.push(".");
    os.push(b_name);
    os.push(suffix);
    PathBuf::from(os)
}

fn find_saved_last(
    a_prefix: &Path,
    out_dir: Option<&Path>,
    last_filename: &Path,
) -> Option<PathBuf> {
    if let Some(dir) = out_dir {
        if let Some(found) = resolve_existing_input_path(dir.join(last_filename)) {
            return Some(found);
        }
    }
    if let Some(parent) = a_prefix.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Some(found) = resolve_existing_input_path(parent.join(last_filename)) {
            return Some(found);
        }
    }
    resolve_existing_input_path(last_filename)
}

fn remove_stale_last_siblings(output_base: &Path, active_last: &Path) -> Result<(), CliError> {
    for codec in [
        CompressionCodec::None,
        CompressionCodec::Zstd,
        CompressionCodec::Gzip,
    ] {
        let sibling = resolve_output_path(output_base, codec);
        if sibling != active_last && !paths_match(&sibling, active_last) && sibling.is_file() {
            fs::remove_file(&sibling).map_err(|e| {
                CliError::Runtime(format!(
                    "failed to remove stale alignment {}: {e}",
                    sibling.display()
                ))
            })?;
        }
    }
    Ok(())
}

fn run_ortholog(global: &GlobalOpts, args: &OrthologArgs) -> Result<(), CliError> {
    let _ = args.no_dotplot;
    if args.full && args.quota.is_some() {
        return Err(CliError::Usage(
            "--full cannot be combined with --quota (--full uses a fixed 1:1 quota)".to_string(),
        ));
    }
    validate_dbtype_mode(args.dbtype, args.mode)?;
    let cpus = resolve_cpus(args.cpus)?;
    validate_cscore(args.filter.cscore)?;
    validate_self_remove(args.raw.self_remove)?;
    let quota_ratio = args.quota.as_deref().map(QuotaRatio::parse).transpose()?;

    let a_name = args.a.file_name().ok_or_else(|| {
        CliError::Usage(format!(
            "invalid query species prefix '{}'",
            args.a.display()
        ))
    })?;
    let b_name = args.b.file_name().ok_or_else(|| {
        CliError::Usage(format!(
            "invalid subject species prefix '{}'",
            args.b.display()
        ))
    })?;

    let last_filename = join_pair_filename(a_name, b_name, ".last");
    let saved_last = if args.force_align {
        None
    } else {
        find_saved_last(&args.a, global.out_dir.as_deref(), &last_filename)
    };
    let live_mode = if saved_last.is_none() {
        Some(resolve_live_molecule_mode(
            args.dbtype,
            args.mode,
            global.jcvi_compat,
            &last_filename,
        )?)
    } else {
        None
    };

    // Fail-fast: resolve BEDs, detect canonicalized self-comparison, validate quota, and load
    // BED indexes BEFORE spawning upstream LAST or creating output artifacts.
    let qbed_base = append_bed_ext(&args.a);
    let sbed_base = append_bed_ext(&args.b);
    let qbed_path = resolve_existing_input_path(&qbed_base).unwrap_or(qbed_base);
    let sbed_path = resolve_existing_input_path(&sbed_base).unwrap_or(sbed_base);

    let is_self =
        global.is_self || args.a == args.b || is_self_comparison(&qbed_path, &sbed_path, false);
    if let Some(ratio) = quota_ratio {
        let mut qcfg = QuotaConfig::new(ratio);
        qcfg.is_self = is_self;
        qcfg.validate()?;
    }
    let beds = load_beds(&qbed_path, &sbed_path, is_self, global.bed_options())?;

    global.ensure_out_dir()?;
    let last_path = match saved_last {
        Some(path) => path,
        None => {
            let mode = live_mode.expect("live_mode validated when saved_last is None");
            let output_base = resolve_explicit_output(global.out_dir.as_deref(), &last_filename);
            let align_config = AlignConfig {
                query_fasta: append_fasta_ext(&args.a, mode),
                subject_fasta: append_fasta_ext(&args.b, mode),
                mode,
                cpus,
                compress: global.effective_compress(),
                last_dir: args.last_dir.clone(),
                cache_dir: args.cache_dir.clone(),
                provenance_path: args
                    .provenance
                    .as_deref()
                    .map(|p| resolve_explicit_output(global.out_dir.as_deref(), p)),
                output_base: output_base.clone(),
            };
            let new_last = run_last_align(&align_config)?.last_path;
            if args.force_align {
                remove_stale_last_siblings(&output_base, &new_last)?;
            }
            new_last
        }
    };

    let filtered_base = resolve_explicit_output(
        global.out_dir.as_deref(),
        &join_pair_filename(a_name, b_name, ".last.filtered"),
    );
    let anchors_path = resolve_explicit_output(
        global.out_dir.as_deref(),
        &join_pair_filename(a_name, b_name, ".anchors"),
    );
    let lifted_path = resolve_explicit_output(
        global.out_dir.as_deref(),
        &join_pair_filename(a_name, b_name, ".lifted.anchors"),
    );

    // Always recompute downstream Rust stages (ADR-0003) from the reused or freshly aligned `.last`.
    let filter_config = FilterConfig {
        cscore: args.filter.cscore,
        tandem_nmax: args.filter.tandem_nmax,
        is_self: beds.is_self,
        self_remove: args.raw.self_remove,
        no_strip_names: args.raw.no_strip_names,
        compress: global.effective_compress(),
        jcvi_compat: global.jcvi_compat,
        exclude_anchors: args.filter.exclude.clone(),
    };
    let filter_out = filter_blast_file(
        &last_path,
        &beds.qbed,
        beds.sbed(),
        &filtered_base,
        &filter_config,
    )?;

    if args.full {
        let scan_min_size = if global.jcvi_compat {
            DEFAULT_MIN_SIZE
        } else {
            args.scan.min_size
        };
        let scan_config = ScanConfig {
            dist: args.scan.dist,
            min_size: scan_min_size,
            intrabound: args.scan.intrabound,
            is_self: beds.is_self,
            jcvi_compat: global.jcvi_compat,
            ignore_zero_anchor: args.scan.ignore_zero_anchor,
        };
        scan_to_file(
            &filter_out.filtered_path,
            &anchors_path,
            &beds.qbed,
            beds.sbed(),
            &scan_config,
        )?;

        let quota_config = QuotaConfig {
            ratio: QuotaRatio::new(1, 1)?,
            nm: QUOTA_DEFAULT_NM,
            is_self: beds.is_self,
            screen: true,
        };
        let (_, _ids_path, screened_opt) = quota_anchors_file(
            &anchors_path,
            &beds.qbed,
            beds.sbed(),
            &quota_config,
            global.out_dir.as_deref(),
        )?;
        let screened_anchors_path =
            screened_opt.expect("quota_anchors_file with screen=true emits screened anchors");

        let lifted_1x1_path = default_lifted_anchors_path(&screened_anchors_path);
        let full_liftover_dist = if global.jcvi_compat {
            args.scan.dist
        } else {
            args.liftover_dist.unwrap_or(args.scan.dist)
        };
        let liftover_config = LiftoverConfig {
            dist: full_liftover_dist,
            is_self: beds.is_self,
            self_remove: args.raw.self_remove,
            no_strip_names: args.raw.no_strip_names,
        };
        liftover_to_file(
            &last_path,
            &screened_anchors_path,
            &lifted_1x1_path,
            &beds.qbed,
            beds.sbed(),
            &liftover_config,
        )?;

        let ab_blocks_path = resolve_explicit_output(
            global.out_dir.as_deref(),
            &join_pair_filename(a_name, b_name, ".1x1.blocks"),
        );
        let ba_blocks_path = resolve_explicit_output(
            global.out_dir.as_deref(),
            &join_pair_filename(b_name, a_name, ".1x1.blocks"),
        );
        let mcscan_config = McscanConfig {
            iter: 1,
            nm: PROJECT_DEFAULT_NM,
        };
        mcscan_to_file(
            &beds.qbed,
            &lifted_1x1_path,
            &ab_blocks_path,
            &mcscan_config,
        )?;
        if !(beds.is_self && ab_blocks_path == ba_blocks_path) {
            mcscan_to_file(
                beds.sbed(),
                &lifted_1x1_path,
                &ba_blocks_path,
                &mcscan_config,
            )?;
        }

        let rbh_path = resolve_explicit_output(
            global.out_dir.as_deref(),
            &join_pair_filename(a_name, b_name, ".rbh"),
        );
        let cscore_config = CscoreConfig {
            cutoff: DEFAULT_RBH_CUTOFF,
            no_strip_names: if global.jcvi_compat {
                false
            } else {
                args.raw.no_strip_names
            },
            is_self: beds.is_self,
            self_remove: args.raw.self_remove,
        };
        cscore_file(&last_path, &rbh_path, &cscore_config)?;

        let ab_ortholog_path = resolve_explicit_output(
            global.out_dir.as_deref(),
            &join_pair_filename(a_name, b_name, ".ortholog"),
        );
        let ba_ortholog_path = resolve_explicit_output(
            global.out_dir.as_deref(),
            &join_pair_filename(b_name, a_name, ".ortholog"),
        );
        make_ortholog(&ab_blocks_path, &rbh_path, &ab_ortholog_path)?;
        if !(beds.is_self && ab_ortholog_path == ba_ortholog_path) {
            make_ortholog(&ba_blocks_path, &rbh_path, &ba_ortholog_path)?;
        }

        return Ok(());
    }

    let scan_config = ScanConfig {
        dist: args.scan.dist,
        min_size: args.scan.min_size,
        intrabound: args.scan.intrabound,
        is_self: beds.is_self,
        jcvi_compat: global.jcvi_compat,
        ignore_zero_anchor: args.scan.ignore_zero_anchor,
    };
    scan_to_file(
        &filter_out.filtered_path,
        &anchors_path,
        &beds.qbed,
        beds.sbed(),
        &scan_config,
    )?;

    let liftover_config = LiftoverConfig {
        dist: args.liftover_dist.unwrap_or(args.scan.dist / 2),
        is_self: beds.is_self,
        self_remove: args.raw.self_remove,
        no_strip_names: args.raw.no_strip_names,
    };
    liftover_to_file(
        &last_path,
        &anchors_path,
        &lifted_path,
        &beds.qbed,
        beds.sbed(),
        &liftover_config,
    )?;

    if let Some(ratio) = quota_ratio {
        let quota_config = QuotaConfig {
            ratio,
            nm: QUOTA_DEFAULT_NM,
            is_self: beds.is_self,
            screen: true,
        };
        quota_anchors_file(
            &lifted_path,
            &beds.qbed,
            beds.sbed(),
            &quota_config,
            global.out_dir.as_deref(),
        )?;
    }

    Ok(())
}

fn infer_species_pair(path: &Path) -> Option<(String, String)> {
    let stripped = strip_compression_ext(path);
    let file_name = stripped.file_name()?.to_str()?;
    let mut parts = file_name.split('.');
    let q = parts.next()?;
    let s = parts.next()?;
    let _rest = parts.next()?;
    if q.is_empty() || s.is_empty() {
        return None;
    }
    Some((q.to_string(), s.to_string()))
}

fn resolve_inferred_bed(reference_path: &Path, stem: &str) -> PathBuf {
    let bed_name = format!("{stem}.bed");
    if let Some(parent) = reference_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        let sibling = parent.join(&bed_name);
        if let Some(found) = resolve_existing_input_path(&sibling) {
            return found;
        }
        if let Some(found_cwd) = resolve_existing_input_path(&bed_name) {
            return found_cwd;
        }
        return sibling;
    }
    resolve_existing_input_path(&bed_name).unwrap_or_else(|| PathBuf::from(bed_name))
}

fn resolve_bed_paths(
    qbed: Option<&Path>,
    sbed: Option<&Path>,
    hint_paths: &[&Path],
) -> Result<(PathBuf, PathBuf), CliError> {
    if let (Some(q), Some(s)) = (qbed, sbed) {
        return Ok((q.to_path_buf(), s.to_path_buf()));
    }

    let inferred = hint_paths
        .iter()
        .find_map(|p| infer_species_pair(p).map(|pair| (*p, pair)));

    let resolve_one = |explicit: Option<&Path>, is_query: bool| -> Result<PathBuf, CliError> {
        if let Some(path) = explicit {
            return Ok(path.to_path_buf());
        }
        let flag = if is_query { "--qbed" } else { "--sbed" };
        if let Some((ref_path, (q_stem, s_stem))) = &inferred {
            let stem = if is_query { q_stem } else { s_stem };
            return Ok(resolve_inferred_bed(ref_path, stem));
        }
        let hint_display = hint_paths
            .first()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Err(CliError::Usage(format!(
            "missing {flag}: could not infer '<q>.bed'/'<s>.bed' from '{hint_display}'; pass --qbed and --sbed explicitly"
        )))
    };

    Ok((resolve_one(qbed, true)?, resolve_one(sbed, false)?))
}

fn resolve_explicit_output(out_dir: Option<&Path>, path: &Path) -> PathBuf {
    match out_dir {
        Some(dir) => dir.join(path),
        None => path.to_path_buf(),
    }
}

struct LoadedBeds {
    qbed_path: PathBuf,
    sbed_path: PathBuf,
    qbed: BedIndex,
    sbed: Option<BedIndex>,
    is_self: bool,
}

impl LoadedBeds {
    fn sbed(&self) -> &BedIndex {
        self.sbed.as_ref().unwrap_or(&self.qbed)
    }
}

fn load_beds(
    qbed_path: &Path,
    sbed_path: &Path,
    is_self: bool,
    bed_opts: BedParseOptions,
) -> Result<LoadedBeds, CliError> {
    let qbed = BedIndex::from_path(qbed_path, bed_opts)?;
    let sbed = if is_self {
        None
    } else {
        Some(BedIndex::from_path(sbed_path, bed_opts)?)
    };
    Ok(LoadedBeds {
        qbed_path: qbed_path.to_path_buf(),
        sbed_path: sbed_path.to_path_buf(),
        qbed,
        sbed,
        is_self,
    })
}

fn resolve_and_load_beds(
    global: &GlobalOpts,
    bed_args: &BedArgs,
    hint_paths: &[&Path],
) -> Result<LoadedBeds, CliError> {
    let (qbed_path, sbed_path) = resolve_bed_paths(
        bed_args.qbed.as_deref(),
        bed_args.sbed.as_deref(),
        hint_paths,
    )?;
    let is_self = is_self_comparison(&qbed_path, &sbed_path, global.is_self);
    load_beds(&qbed_path, &sbed_path, is_self, global.bed_options())
}

fn run_blastfilter(global: &GlobalOpts, args: &BlastfilterArgs) -> Result<(), CliError> {
    validate_cscore(args.filter.cscore)?;
    validate_self_remove(args.raw.self_remove)?;
    global.ensure_out_dir()?;

    let beds = resolve_and_load_beds(global, &args.beds, &[&args.blast])?;

    let output_base = match &args.output {
        Some(path) => resolve_explicit_output(global.out_dir.as_deref(), path),
        None => default_filtered_path(&args.blast, global.out_dir.as_deref()),
    };

    let config = FilterConfig {
        cscore: args.filter.cscore,
        tandem_nmax: args.filter.tandem_nmax,
        is_self: beds.is_self,
        self_remove: args.raw.self_remove,
        no_strip_names: args.raw.no_strip_names,
        compress: global.effective_compress(),
        jcvi_compat: global.jcvi_compat,
        exclude_anchors: args.filter.exclude.clone(),
    };

    filter_blast_file(&args.blast, &beds.qbed, beds.sbed(), output_base, &config)?;
    Ok(())
}

fn default_lifted_anchors_path(anchors_path: &Path) -> PathBuf {
    let mut base = strip_anchors_ext(anchors_path).into_os_string();
    base.push(".lifted.anchors");
    PathBuf::from(base)
}

fn run_scan(global: &GlobalOpts, args: &ScanArgs) -> Result<(), CliError> {
    validate_self_remove(args.raw.self_remove)?;
    global.ensure_out_dir()?;

    let beds = resolve_and_load_beds(global, &args.beds, &[&args.filtered, &args.anchors])?;

    let anchors_path = resolve_explicit_output(global.out_dir.as_deref(), &args.anchors);
    let scan_config = ScanConfig {
        dist: args.scan.dist,
        min_size: args.scan.min_size,
        intrabound: args.scan.intrabound,
        is_self: beds.is_self,
        jcvi_compat: global.jcvi_compat,
        ignore_zero_anchor: args.scan.ignore_zero_anchor,
    };

    scan_to_file(
        &args.filtered,
        &anchors_path,
        &beds.qbed,
        beds.sbed(),
        &scan_config,
    )?;

    if let Some(blast_path) = &args.liftover {
        let lifted_path = default_lifted_anchors_path(&anchors_path);
        let liftover_config = LiftoverConfig {
            dist: args.liftover_dist.unwrap_or(args.scan.dist / 2),
            is_self: beds.is_self,
            self_remove: args.raw.self_remove,
            no_strip_names: args.raw.no_strip_names,
        };
        liftover_to_file(
            blast_path,
            &anchors_path,
            &lifted_path,
            &beds.qbed,
            beds.sbed(),
            &liftover_config,
        )?;
    }

    Ok(())
}

fn run_liftover(global: &GlobalOpts, args: &LiftoverArgs) -> Result<(), CliError> {
    validate_self_remove(args.raw.self_remove)?;
    global.ensure_out_dir()?;

    let beds = resolve_and_load_beds(global, &args.beds, &[&args.blast, &args.anchors])?;

    let output_path = match &args.output {
        Some(path) => resolve_explicit_output(global.out_dir.as_deref(), path),
        None => rebase_filename_to_dir(
            default_lifted_anchors_path(&args.anchors),
            global.out_dir.as_deref(),
        ),
    };

    let config = LiftoverConfig {
        dist: args.dist,
        is_self: beds.is_self,
        self_remove: args.raw.self_remove,
        no_strip_names: args.raw.no_strip_names,
    };

    liftover_to_file(
        &args.blast,
        &args.anchors,
        &output_path,
        &beds.qbed,
        beds.sbed(),
        &config,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Quota subcommand (`quota`) — M3.1 (#9)
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
struct QuotaArgs {
    /// Input `.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// Required `QUOTA-ALIGN` subgenome multiplicity ratio (`qa:qb`, e.g. `1:1`, `1:2`, `2:1`).
    #[arg(long, required = true, value_name = "QA:QB")]
    quota: String,

    /// Rank shrinkage subtracted from each block's upper bound before 1D overlap detection.
    #[arg(long = "Nm", alias = "nm", default_value_t = QUOTA_DEFAULT_NM)]
    nm: u32,

    /// Also write screened blocks to `<prefix>.<qa>x<qb>.anchors`.
    #[arg(long)]
    screen: bool,
}

fn run_quota(global: &GlobalOpts, args: &QuotaArgs) -> Result<(), CliError> {
    let ratio = QuotaRatio::parse(&args.quota)?;
    if global.is_self && ratio.qa != ratio.qb {
        return Err(QuotaError::AsymmetricSelfQuota {
            qa: ratio.qa,
            qb: ratio.qb,
        }
        .into());
    }
    let beds = resolve_and_load_beds(global, &args.beds, &[&args.anchors])?;
    let config = QuotaConfig {
        ratio,
        nm: args.nm,
        is_self: beds.is_self,
        screen: args.screen,
    };
    config.validate()?;
    global.ensure_out_dir()?;
    quota_anchors_file(
        &args.anchors,
        &beds.qbed,
        beds.sbed(),
        &config,
        global.out_dir.as_deref(),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Reporting subcommands (`screen`, `simple`, `depth`, `summary`) — M3.3 (#11)
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
struct ScreenArgs {
    /// Input `.anchors` / `.lifted.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,

    /// Output screened `.anchors` file path.
    output: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// File containing comma- or whitespace-separated 0-based block IDs to retain.
    #[arg(long, value_name = "PATH")]
    ids: Option<PathBuf>,

    /// Comma-separated list of allowed chromosome/seqid names (both query and subject must match).
    #[arg(long, value_name = "LIST")]
    seqids: Option<String>,

    /// Comma-separated list of allowed `chrA:chrB` chromosome pairs.
    #[arg(long, value_name = "LIST")]
    seqpairs: Option<String>,

    /// Minimum number of anchors per block (`block.len() >= minsize`).
    #[arg(
        long = "minsize",
        alias = "min_size",
        alias = "min-size",
        default_value_t = 0
    )]
    minsize: usize,

    /// Minimum gene-rank span on both query and subject sides (`aspan >= minspan && bspan >= minspan`).
    #[arg(
        long = "minspan",
        alias = "min_span",
        alias = "min-span",
        default_value_t = 0
    )]
    minspan: usize,

    /// Minimum same-chromosome range distance on Self Comparison (`0` disables filtering).
    #[arg(long, default_value_t = DEFAULT_INTRABOUND)]
    intrabound: u32,

    /// Also emit `<output_no_ext>.simple` (with `--noheader`).
    #[arg(long)]
    simple: bool,
}

#[derive(Debug, Args)]
struct SimpleArgs {
    /// Input `.anchors` / `.lifted.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// Suppress the header line in the emitted `.simple` table.
    #[arg(long = "noheader", alias = "no-header", alias = "no_header")]
    noheader: bool,

    /// Output `.simple` file path (defaults to `<anchors_stem>.simple`).
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct DepthArgs {
    /// Input `.anchors` / `.lifted.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,

    #[command(flatten)]
    beds: BedArgs,

    /// Optional output path for per-gene syntenic depth (`<gene_id>\t<depth>`).
    #[arg(
        long = "depthfile",
        alias = "depth-file",
        alias = "depth_file",
        value_name = "PATH"
    )]
    depthfile: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct SummaryArgs {
    /// Input `.anchors` / `.lifted.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,
}

fn parse_seqids_arg(raw: &str) -> Result<HashSet<String>, CliError> {
    let set: HashSet<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if set.is_empty() {
        return Err(CliError::Usage(
            "invalid --seqids value: expected a non-empty comma-separated list of chromosome names"
                .to_string(),
        ));
    }
    Ok(set)
}

fn parse_seqpairs_arg(raw: &str) -> Result<HashSet<(String, String)>, CliError> {
    let mut set = HashSet::new();
    for entry in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let mut parts = entry.split(':');
        let a = parts.next().map(str::trim).unwrap_or_default();
        let b = parts.next().map(str::trim).unwrap_or_default();
        let extra = parts.next();
        if a.is_empty() || b.is_empty() || extra.is_some() {
            return Err(CliError::Usage(format!(
                "invalid --seqpairs entry '{entry}': expected 'chrA:chrB' pairs separated by commas"
            )));
        }
        set.insert((a.to_string(), b.to_string()));
    }
    if set.is_empty() {
        return Err(CliError::Usage(
            "invalid --seqpairs value: expected at least one 'chrA:chrB' pair".to_string(),
        ));
    }
    Ok(set)
}

fn bed_genome_label(path: &Path) -> String {
    let stripped = strip_compression_ext(path);
    stripped
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

fn run_screen(global: &GlobalOpts, args: &ScreenArgs) -> Result<(), CliError> {
    let seqids = match &args.seqids {
        Some(raw) => Some(parse_seqids_arg(raw)?),
        None => None,
    };
    let seqpairs = match &args.seqpairs {
        Some(raw) => Some(parse_seqpairs_arg(raw)?),
        None => None,
    };
    let ids = match &args.ids {
        Some(path) => Some(parse_ids_file(path)?),
        None => None,
    };

    global.ensure_out_dir()?;
    let beds = resolve_and_load_beds(global, &args.beds, &[&args.anchors, &args.output])?;
    let output_path = resolve_explicit_output(global.out_dir.as_deref(), &args.output);

    let config = ScreenConfig {
        ids,
        seqids,
        seqpairs,
        minsize: args.minsize,
        minspan: args.minspan,
        intrabound: args.intrabound,
        is_self: beds.is_self,
        emit_simple: args.simple,
        jcvi_compat: global.jcvi_compat,
    };

    screen_to_file(
        &args.anchors,
        &output_path,
        &beds.qbed,
        beds.sbed(),
        &config,
    )?;
    Ok(())
}

fn run_simple(global: &GlobalOpts, args: &SimpleArgs) -> Result<(), CliError> {
    global.ensure_out_dir()?;
    let beds = resolve_and_load_beds(global, &args.beds, &[&args.anchors])?;

    let output_path = match &args.output {
        Some(path) => resolve_explicit_output(global.out_dir.as_deref(), path),
        None => default_simple_path(&args.anchors, global.out_dir.as_deref()),
    };

    let config = SimpleConfig {
        noheader: args.noheader,
        jcvi_compat: global.jcvi_compat,
    };

    simple_to_file(
        &args.anchors,
        &output_path,
        &beds.qbed,
        beds.sbed(),
        &config,
    )?;
    Ok(())
}

fn run_depth(global: &GlobalOpts, args: &DepthArgs) -> Result<(), CliError> {
    global.ensure_out_dir()?;

    let beds = resolve_and_load_beds(global, &args.beds, &[&args.anchors])?;
    let blocks = read_anchors(&args.anchors)?;

    let result = compute_depth(&blocks, &beds.qbed, beds.sbed(), beds.is_self)?;

    if let Some(depthfile) = &args.depthfile {
        let out_path = resolve_explicit_output(global.out_dir.as_deref(), depthfile);
        write_depth_file(&out_path, &beds.qbed, &result.query)?;
    }

    let qlabel = bed_genome_label(&beds.qbed_path);
    let slabel = if beds.is_self {
        None
    } else {
        Some(bed_genome_label(&beds.sbed_path))
    };
    print!(
        "{}",
        format_depth_report(&result, &qlabel, slabel.as_deref())
    );
    Ok(())
}

fn run_summary(args: &SummaryArgs) -> Result<(), CliError> {
    let report = summarize_anchors_file(&args.anchors)?;
    print!("{}", format_summary_report(&report));
    Ok(())
}

// ---------------------------------------------------------------------------
// Projection & RBH subcommands (`mcscan`, `cscore`) — M3.2 (#10)
// ---------------------------------------------------------------------------

#[derive(Debug, Args)]
struct McscanArgs {
    /// Pivot reference genome BED file (plain, `.zst`, or `.gz`).
    bed: PathBuf,

    /// Input `.anchors` / `.lifted.anchors` file (plain, `.zst`, or `.gz`).
    anchors: PathBuf,

    /// Maximum number of non-overlapping projected tracks (`>= 1`).
    #[arg(long, default_value_t = PROJECT_DEFAULT_ITER)]
    iter: usize,

    /// Tip-clipping threshold (`qmax - qmin >= 2 * Nm` clips `Nm / 2` from each end).
    #[arg(long = "Nm", alias = "nm", default_value_t = PROJECT_DEFAULT_NM)]
    nm: u32,

    /// Output `.blocks` file path (defaults to `<anchors_stem>.blocks`).
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    output: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct CscoreArgs {
    /// Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`).
    blast: PathBuf,

    /// Strict minimum C-score cutoff (`score / max(best_q, best_s) > cutoff`).
    #[arg(long, default_value_t = DEFAULT_RBH_CUTOFF)]
    cutoff: f64,

    /// Preserve raw gene IDs without stripping `|...` or single-character `.N` suffixes.
    #[arg(long = "no_strip_names", alias = "no-strip-names")]
    no_strip_names: bool,

    /// Output `.rbh` / `.cscore` file path (defaults to `<blast>.cscore`).
    #[arg(short = 'o', long = "output", value_name = "PATH")]
    output: Option<PathBuf>,
}

fn run_mcscan(global: &GlobalOpts, args: &McscanArgs) -> Result<(), CliError> {
    let config = McscanConfig {
        iter: args.iter,
        nm: args.nm,
    };
    config.validate()?;
    global.ensure_out_dir()?;

    let bed = BedIndex::from_path(&args.bed, global.bed_options())?;
    let output_path = match &args.output {
        Some(path) => resolve_explicit_output(global.out_dir.as_deref(), path),
        None => default_blocks_path(&args.anchors, global.out_dir.as_deref()),
    };

    mcscan_to_file(&bed, &args.anchors, &output_path, &config)?;
    Ok(())
}

fn run_cscore(global: &GlobalOpts, args: &CscoreArgs) -> Result<(), CliError> {
    let config = CscoreConfig {
        cutoff: args.cutoff,
        no_strip_names: args.no_strip_names,
        ..CscoreConfig::default()
    };
    config.validate()?;
    global.ensure_out_dir()?;

    let output_path = match &args.output {
        Some(path) => resolve_explicit_output(global.out_dir.as_deref(), path),
        None => default_cscore_path(&args.blast, global.out_dir.as_deref()),
    };

    cscore_file(&args.blast, &output_path, &config)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_exits_zero() {
        let code = run([OsString::from("synten"), OsString::from("--version")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn help_exits_zero() {
        let code = run([OsString::from("synten"), OsString::from("--help")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn no_args_exits_zero() {
        let code = run([OsString::from("synten")]);
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn unknown_arg_exits_two() {
        let code = run([OsString::from("synten"), OsString::from("nope")]);
        assert_eq!(code, ExitCode::from(2));
    }
}
