//! CLI entry point, JCVI MCscan subcommand mimicry, flat aliases, and exit status handling.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use thiserror::Error;

use crate::filter::{
    DEFAULT_CSCORE, DEFAULT_SELF_REMOVE, DEFAULT_TANDEM_NMAX, FilterConfig, default_filtered_path,
    filter_blast_file, is_self_comparison,
};
use crate::io::{
    BedIndex, BedParseOptions, CompressMode, IoError, resolve_existing_input_path,
    strip_compression_ext,
};
use crate::liftover::{DEFAULT_DIST as LIFTOVER_DEFAULT_DIST, LiftoverConfig, liftover_to_file};
use crate::quota::{
    DEFAULT_NM as QUOTA_DEFAULT_NM, QuotaConfig, QuotaError, QuotaRatio, quota_anchors_file,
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

    /// Flat alias for `catalog ortholog`: run pairwise filter -> scan -> liftover pipeline.
    Ortholog(OrthologArgs),

    /// Filter raw BlastTab alignments (ID normalization, self pre-filter, C-score, tandem collapse).
    Blastfilter(BlastfilterArgs),

    /// JCVI `synteny` subcommand namespace (`scan`, `liftover`).
    Synteny(SyntenyCommand),

    /// Flat alias for `synteny scan`: cluster filtered hits into synteny anchor blocks.
    Scan(ScanArgs),

    /// Flat alias for `synteny liftover`: rescue nearby raw hits and synchronize anchor scores.
    Liftover(LiftoverArgs),

    /// Screen synteny blocks under a `QUOTA-ALIGN` depth ratio (`--quota=qa:qb`).
    Quota(QuotaArgs),
}

#[derive(Debug, Args)]
struct CatalogCommand {
    #[command(subcommand)]
    subcommand: CatalogSubcommand,
}

#[derive(Debug, Subcommand)]
enum CatalogSubcommand {
    /// Run pairwise synteny pipeline (`filter` -> `scan` -> `liftover`) reusing saved `.last[.zst|.gz]`.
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

    /// Regenerate `<A>.<B>.last` via live LAST even when a saved alignment already exists (M2).
    #[arg(long = "force-align", alias = "force_align")]
    force_align: bool,

    /// Optional `QUOTA-ALIGN` ratio (`qa:qb`) applied post-liftover with `--screen` enabled.
    #[arg(long, value_name = "QA:QB")]
    quota: Option<String>,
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
        },
        Command::Scan(args) => run_scan(&cli.global, &args),
        Command::Liftover(args) => run_liftover(&cli.global, &args),
        Command::Quota(args) => run_quota(&cli.global, &args),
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

fn run_ortholog(global: &GlobalOpts, args: &OrthologArgs) -> Result<(), CliError> {
    let _ = args.no_dotplot;
    validate_dbtype_mode(args.dbtype, args.mode)?;
    validate_cscore(args.filter.cscore)?;
    validate_self_remove(args.raw.self_remove)?;
    let quota_ratio = match &args.quota {
        Some(raw) => {
            let ratio = QuotaRatio::parse(raw)?;
            if (global.is_self || args.a == args.b) && ratio.qa != ratio.qb {
                return Err(QuotaError::AsymmetricSelfQuota {
                    qa: ratio.qa,
                    qb: ratio.qb,
                }
                .into());
            }
            Some(ratio)
        }
        None => None,
    };

    if args.force_align {
        return Err(CliError::Runtime(
            "--force-align requires live LAST alignment, which is not implemented yet (planned for M2)"
                .to_string(),
        ));
    }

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
    let Some(saved_last_path) = find_saved_last(&args.a, global.out_dir.as_deref(), &last_filename)
    else {
        return Err(CliError::Runtime(format!(
            "no saved alignment file found for '{}' (checked plain, .zst, .gz); live LAST alignment is not implemented yet (planned for M2) — provide an existing saved alignment file",
            last_filename.display()
        )));
    };

    global.ensure_out_dir()?;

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

    // Always recompute downstream Rust stages (ADR-0003) from the reused `.last` alignment.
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
        &saved_last_path,
        &beds.qbed,
        beds.sbed(),
        &filtered_base,
        &filter_config,
    )?;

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
        &saved_last_path,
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
    let stripped = strip_compression_ext(anchors_path);
    let mut base = if stripped.extension().and_then(|e| e.to_str()) == Some("anchors") {
        stripped.with_extension("").into_os_string()
    } else {
        stripped.into_os_string()
    };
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
        None => {
            let default_path = default_lifted_anchors_path(&args.anchors);
            match global.out_dir.as_deref() {
                Some(dir) => match default_path.file_name() {
                    Some(name) => dir.join(name),
                    None => default_path,
                },
                None => default_path,
            }
        }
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
