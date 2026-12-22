//! Upstream LAST (`lastdb` / `lastal`) subprocess adapter, index cache keying, and provenance capture.

use std::borrow::Cow;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use thiserror::Error;

use crate::io::{ArtifactKind, CompressMode, StagedTempFile, resolve_output_path, wrap_writer};

const HASH_BUF_CAPACITY: usize = 64 * 1024;
const STREAM_BUF_CAPACITY: usize = 64 * 1024;
const MAX_STDERR_CAPTURE_BYTES: usize = 256 * 1024;
const MAX_TEMP_CREATE_ATTEMPTS: usize = 1024;
const MAX_ETXTBSY_RETRIES: usize = 10;
const ETXTBSY_RETRY_DELAY: Duration = Duration::from_millis(10);
const OOM_EXIT_CODE: i32 = 137;
const SIGKILL_SIGNAL: i32 = 9;
const CACHE_KEY_DOMAIN: &str = "synten-last-index-v1";
const ENV_LAST_DIR: &str = "SYNTEN_LAST_DIR";

static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Molecule mode for live upstream LAST alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoleculeMode {
    /// Protein alignment (`.pep`, `lastdb -p`).
    Protein,
    /// Nucleotide / CDS alignment (`.cds`, `lastdb` without `-p`).
    Cds,
}

impl MoleculeMode {
    /// Canonical string identifier used in cache keys, logs, and provenance JSON.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Protein => "protein",
            Self::Cds => "cds",
        }
    }

    /// FASTA filename extension (including leading dot) resolved for this molecule mode.
    #[inline]
    pub const fn fasta_extension(self) -> &'static str {
        match self {
            Self::Protein => ".pep",
            Self::Cds => ".cds",
        }
    }

    /// Mode-specific invariant flags passed to `lastdb` (excluding paths).
    #[inline]
    pub const fn lastdb_mode_args(self) -> &'static [&'static str] {
        match self {
            Self::Protein => &["-p"],
            Self::Cds => &[],
        }
    }
}

/// Appends the mode-specific FASTA extension (`.pep` or `.cds`) to a species path prefix
/// without stripping dots in multi-dot prefixes (e.g., `sp.v1` -> `sp.v1.pep`).
pub fn append_fasta_ext(prefix: &Path, mode: MoleculeMode) -> PathBuf {
    let mut os: OsString = prefix.as_os_str().to_os_string();
    os.push(mode.fasta_extension());
    PathBuf::from(os)
}

/// Returns the default thread count for `lastal -P` based on available parallelism (minimum `1`).
pub fn default_cpus() -> usize {
    thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(1)
}

/// Guards relative paths beginning with `-` by prefixing `./` so upstream LAST's `getopt`
/// parser cannot misinterpret a filename or cache prefix as an option flag or stdin `-`.
/// On Windows, also strips `\\?\` when the equivalent short path is safe for MinGW/CRT.
fn safe_cli_path(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    if let Some(stripped) = path.to_str().and_then(strip_windows_verbatim_str) {
        return Cow::Owned(PathBuf::from(stripped));
    }
    if path.is_relative() && path.as_os_str().as_encoded_bytes().starts_with(b"-") {
        Cow::Owned(Path::new(".").join(path))
    } else {
        Cow::Borrowed(path)
    }
}

#[cfg(unix)]
fn current_unix_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

#[cfg(unix)]
fn sanitize_user_tag(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect()
}

#[cfg(unix)]
fn unix_temp_user_tag() -> String {
    if let Some(uid) = current_unix_uid() {
        return format!("uid-{uid}");
    }
    for key in ["USER", "LOGNAME"] {
        if let Ok(val) = env::var(key) {
            let sanitized = sanitize_user_tag(&val);
            if !sanitized.is_empty() {
                return format!("user-{sanitized}");
            }
        }
    }
    format!("pid-{}", std::process::id())
}

fn resolve_default_cache_dir(
    xdg_cache_home: Option<OsString>,
    home: Option<OsString>,
    local_app_data: Option<OsString>,
    temp_dir: PathBuf,
) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let _ = (&xdg_cache_home, &local_app_data);
        if let Some(home) = home {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Caches")
                    .join("synten")
                    .join("last-index");
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = &local_app_data;
        if let Some(xdg) = xdg_cache_home {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("synten").join("last-index");
            }
        }
        if let Some(home) = home {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".cache")
                    .join("synten")
                    .join("last-index");
            }
        }
    }

    #[cfg(windows)]
    {
        let _ = (&xdg_cache_home, &home);
        if let Some(local_app_data) = local_app_data {
            if !local_app_data.is_empty() {
                return PathBuf::from(local_app_data)
                    .join("synten")
                    .join("last-index");
            }
        }
    }

    #[cfg(unix)]
    {
        temp_dir.join(format!("synten-last-index-{}", unix_temp_user_tag()))
    }
    #[cfg(not(unix))]
    {
        temp_dir.join("synten-last-index")
    }
}

/// Resolves the platform-specific default cache directory for reusable LAST indexes.
pub fn default_cache_dir() -> PathBuf {
    resolve_default_cache_dir(
        env::var_os("XDG_CACHE_HOME"),
        env::var_os("HOME"),
        env::var_os("LOCALAPPDATA"),
        env::temp_dir(),
    )
}

/// Errors returned while discovering, invoking, caching, or recording upstream LAST runs.
#[derive(Debug, Error)]
pub enum AlignError {
    #[error("invalid thread count '--cpus {0}': expected >= 1")]
    InvalidCpus(usize),

    #[error("missing {role} FASTA file: {path}")]
    MissingFasta { role: &'static str, path: PathBuf },

    #[error(
        "upstream LAST binary '{name}' not found ({searched}); install upstream LAST (lastdb/lastal), set SYNTEN_LAST_DIR, or pass --last-dir <DIR>"
    )]
    BinaryNotFound {
        name: &'static str,
        searched: String,
    },

    #[error("upstream LAST binary '{name}' at {path} is not executable: {reason}")]
    BinaryNotExecutable {
        name: &'static str,
        path: PathBuf,
        reason: String,
    },

    #[error("failed to spawn {program} ({path}): {source}")]
    SpawnFailed {
        program: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{program} --version ({path}) failed ({exit_desc}): {stderr}")]
    VersionFailed {
        program: &'static str,
        path: PathBuf,
        exit_desc: String,
        stderr: String,
    },

    #[error(
        "{}",
        format_command_failed(.program, *.exit_code, *.signal, .stderr, .hint.as_deref())
    )]
    CommandFailed {
        program: &'static str,
        exit_code: Option<i32>,
        signal: Option<i32>,
        stderr: String,
        hint: Option<String>,
    },

    #[error("lastdb exited successfully but did not create expected index marker {path}")]
    IncompleteIndex { path: PathBuf },

    #[error("{context} ({path}): {source}")]
    Fs {
        context: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn format_command_failed(
    program: &str,
    exit_code: Option<i32>,
    signal: Option<i32>,
    stderr: &str,
    hint: Option<&str>,
) -> String {
    let exit_desc = format_exit_desc(exit_code, signal);
    let mut msg = format!("{program} failed ({exit_desc})");
    if !stderr.is_empty() {
        let _ = write!(msg, ": {stderr}");
    }
    if let Some(h) = hint {
        let _ = write!(msg, "; hint: {h}");
    }
    msg
}

impl AlignError {
    fn command_failed(program: &'static str, status: ExitStatus, stderr: String) -> Self {
        let exit_code = status.code();
        let signal = status_signal(status);
        let trimmed_stderr = stderr.trim().to_string();
        let is_oom = exit_code == Some(OOM_EXIT_CODE) || signal == Some(SIGKILL_SIGNAL);
        let hint = if is_oom {
            Some(
                "process terminated with exit 137 / SIGKILL (often out-of-memory); try lowering --cpus (e.g., --cpus 1)"
                    .to_string(),
            )
        } else {
            None
        };
        Self::CommandFailed {
            program,
            exit_code,
            signal,
            stderr: trimmed_stderr,
            hint,
        }
    }
}

/// Discovered upstream LAST executables and their reported `--version` strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastBinaries {
    pub lastdb: PathBuf,
    pub lastal: PathBuf,
    pub lastdb_version: String,
    pub lastal_version: String,
}

/// Configuration for running a live upstream LAST alignment (`lastdb` on subject `B`, `lastal` with query `A`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignConfig {
    /// Query FASTA path (`A.pep` or `A.cds`).
    pub query_fasta: PathBuf,
    /// Subject/database FASTA path (`B.pep` or `B.cds`).
    pub subject_fasta: PathBuf,
    /// Molecule mode (`Protein` -> `-p`/`.pep`, `Cds` -> no `-p`/`.cds`).
    pub mode: MoleculeMode,
    /// Number of threads passed to `lastal -P <cpus>` (must be `>= 1`).
    pub cpus: usize,
    /// Output compression policy (`auto` compresses bulky `.last` output with `zstd`).
    pub compress: CompressMode,
    /// Optional explicit directory containing `lastdb` and `lastal` (disables `PATH` fallback).
    pub last_dir: Option<PathBuf>,
    /// Optional override for the content-addressed LAST index cache directory.
    pub cache_dir: Option<PathBuf>,
    /// Optional path to emit a JSON provenance sidecar.
    pub provenance_path: Option<PathBuf>,
    /// Uncompressed base output path (e.g. `<out_dir>/A.B.last`); codec suffix is appended per `compress`.
    pub output_base: PathBuf,
}

/// Structured provenance metadata captured for every live upstream LAST run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignProvenance {
    pub synten_version: String,
    pub mode: MoleculeMode,
    pub query_fasta: PathBuf,
    pub subject_fasta: PathBuf,
    pub target_blake3: String,
    pub lastdb_path: PathBuf,
    pub lastal_path: PathBuf,
    pub lastdb_version: String,
    pub lastal_version: String,
    pub lastdb_args: Vec<String>,
    pub lastal_args: Vec<String>,
    pub cache_key: String,
    pub cache_dir: PathBuf,
    pub cache_hit: bool,
    pub cpus: usize,
    pub output_path: PathBuf,
}

impl AlignProvenance {
    /// Serializes provenance metadata as formatted RFC 8259 JSON without external dependencies.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("{\n");
        push_json_kv_str(&mut out, "synten_version", &self.synten_version, true);
        push_json_kv_str(&mut out, "mode", self.mode.as_str(), true);
        push_json_kv_path(&mut out, "query_fasta", &self.query_fasta, true);
        push_json_kv_path(&mut out, "subject_fasta", &self.subject_fasta, true);
        push_json_kv_str(&mut out, "target_blake3", &self.target_blake3, true);
        push_json_kv_path(&mut out, "lastdb_path", &self.lastdb_path, true);
        push_json_kv_path(&mut out, "lastal_path", &self.lastal_path, true);
        push_json_kv_str(&mut out, "lastdb_version", &self.lastdb_version, true);
        push_json_kv_str(&mut out, "lastal_version", &self.lastal_version, true);
        push_json_kv_str_array(&mut out, "lastdb_args", &self.lastdb_args, true);
        push_json_kv_str_array(&mut out, "lastal_args", &self.lastal_args, true);
        push_json_kv_str(&mut out, "cache_key", &self.cache_key, true);
        push_json_kv_path(&mut out, "cache_dir", &self.cache_dir, true);
        let _ = writeln!(out, "  \"cache_hit\": {},", self.cache_hit);
        let _ = writeln!(out, "  \"cpus\": {},", self.cpus);
        push_json_kv_path(&mut out, "output_path", &self.output_path, false);
        out.push_str("}\n");
        out
    }
}

/// Output artifact path and captured provenance returned by [`run_last_align`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignOutput {
    pub last_path: PathBuf,
    pub provenance: AlignProvenance,
}

/// Computes the streaming BLAKE3 hex digest of a file on disk without loading it into RAM.
pub fn hash_file_blake3(path: &Path) -> Result<String, AlignError> {
    let mut file = File::open(path).map_err(|source| AlignError::Fs {
        context: "failed to open FASTA for hashing".to_string(),
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; HASH_BUF_CAPACITY];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(AlignError::Fs {
                    context: "failed to read FASTA while hashing".to_string(),
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Computes the content-addressed LAST index cache key from
/// `(target_blake3, mode, lastdb_version, lastdb_args)` using length-prefixed BLAKE3 hashing.
pub fn compute_index_cache_key(
    target_blake3: &str,
    mode: MoleculeMode,
    lastdb_version: &str,
    lastdb_args: &[&str],
) -> String {
    let mut hasher = blake3::Hasher::new();
    update_len_prefixed(&mut hasher, CACHE_KEY_DOMAIN.as_bytes());
    update_len_prefixed(&mut hasher, target_blake3.as_bytes());
    update_len_prefixed(&mut hasher, mode.as_str().as_bytes());
    update_len_prefixed(&mut hasher, lastdb_version.as_bytes());
    let arg_count = lastdb_args.len() as u64;
    hasher.update(&arg_count.to_le_bytes());
    for arg in lastdb_args {
        update_len_prefixed(&mut hasher, arg.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

fn update_len_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    let len = bytes.len() as u64;
    hasher.update(&len.to_le_bytes());
    hasher.update(bytes);
}

fn binary_filename(name: &'static str) -> String {
    #[cfg(windows)]
    {
        format!("{name}.exe")
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

fn check_executable_file(name: &'static str, path: &Path) -> Result<(), AlignError> {
    let meta = fs::metadata(path).map_err(|source| AlignError::BinaryNotExecutable {
        name,
        path: path.to_path_buf(),
        reason: source.to_string(),
    })?;
    if !meta.is_file() {
        return Err(AlignError::BinaryNotExecutable {
            name,
            path: path.to_path_buf(),
            reason: "path is not a regular file".to_string(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(AlignError::BinaryNotExecutable {
                name,
                path: path.to_path_buf(),
                reason: "file does not have executable permission bits set".to_string(),
            });
        }
    }
    Ok(())
}

fn is_executable_candidate(path: &Path) -> bool {
    check_executable_file("", path).is_ok()
}

fn find_binary_in_explicit_dir(
    name: &'static str,
    dir: &Path,
    source_label: &str,
) -> Result<PathBuf, AlignError> {
    let dir = normalize_executable_dir(dir.to_path_buf());
    let filename = binary_filename(name);
    let candidate = dir.join(&filename);
    if !candidate.exists() {
        return Err(AlignError::BinaryNotFound {
            name,
            searched: format!("checked {source_label} {}", dir.display()),
        });
    }
    check_executable_file(name, &candidate)?;
    Ok(candidate)
}

/// Strips Windows verbatim path prefixes (`\\?\C:\...` -> `C:\...`, `\\?\UNC\srv\sh` -> `\\srv\sh`)
/// when handing canonicalized paths to external C/MinGW subprocesses (`lastdb.exe`/`lastal.exe`)
/// whose CRT file APIs may reject `\\?\` prefixes. Keep paths whose Win32 meaning would change.
#[cfg(any(windows, test))]
fn strip_windows_verbatim_str(raw: &str) -> Option<String> {
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        if unc.is_empty() {
            return None;
        }
        format!(r"\\{unc}")
    } else {
        let rest = raw.strip_prefix(r"\\?\")?;
        let bytes = rest.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
        {
            return None;
        }
        rest.to_owned()
    };
    if stripped.len() >= 248 {
        return None;
    }
    // Check raw components before Path can normalize `.` or `..`. DOS device
    // names remain reserved with extensions and even superscript port digits.
    for part in stripped.split(['\\', '/']) {
        if part.ends_with(['.', ' ']) {
            return None;
        }
        let stem = part
            .split(['.', ':'])
            .next()?
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let port = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"));
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || matches!(
            port,
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        ) {
            return None;
        }
    }
    Some(stripped)
}

fn normalize_executable_dir(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(stripped) = path.to_str().and_then(strip_windows_verbatim_str) {
        return PathBuf::from(stripped);
    }
    path
}

fn find_sibling_binaries(current_exe: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    let exe = current_exe?;
    let lastdb_name = binary_filename("lastdb");
    let lastal_name = binary_filename("lastal");

    let mut dirs_to_check: Vec<PathBuf> = Vec::with_capacity(2);
    if let Ok(canon) = fs::canonicalize(exe) {
        if let Some(parent) = canon.parent() {
            if !parent.as_os_str().is_empty() {
                dirs_to_check.push(normalize_executable_dir(parent.to_path_buf()));
            }
        }
    }
    if let Some(parent) = exe.parent() {
        let normalized = normalize_executable_dir(parent.to_path_buf());
        if !normalized.as_os_str().is_empty() && !dirs_to_check.iter().any(|d| d == &normalized) {
            dirs_to_check.push(normalized);
        }
    }

    for dir in dirs_to_check {
        let lastdb = dir.join(&lastdb_name);
        let lastal = dir.join(&lastal_name);
        if is_executable_candidate(&lastdb) && is_executable_candidate(&lastal) {
            return Some((lastdb, lastal));
        }
    }
    None
}

fn find_binary_in_path(
    name: &'static str,
    path_var: Option<&OsStr>,
) -> Result<PathBuf, AlignError> {
    let filename = binary_filename(name);
    if let Some(path_var) = path_var {
        for entry in env::split_paths(path_var) {
            if entry.as_os_str().is_empty() {
                continue;
            }
            let candidate = normalize_executable_dir(entry).join(&filename);
            if is_executable_candidate(&candidate) {
                return Ok(candidate);
            }
        }
    }

    Err(AlignError::BinaryNotFound {
        name,
        searched: "searched PATH".to_string(),
    })
}

fn resolve_last_binary_paths(
    last_dir: Option<&Path>,
    env_last_dir: Option<&OsStr>,
    current_exe: Option<&Path>,
    path_var: Option<&OsStr>,
) -> Result<(PathBuf, PathBuf), AlignError> {
    if let Some(dir) = last_dir {
        let lastdb = find_binary_in_explicit_dir("lastdb", dir, "--last-dir")?;
        let lastal = find_binary_in_explicit_dir("lastal", dir, "--last-dir")?;
        return Ok((lastdb, lastal));
    }

    if let Some(raw_env_dir) = env_last_dir {
        if !raw_env_dir.is_empty() {
            let dir = Path::new(raw_env_dir);
            let lastdb = find_binary_in_explicit_dir("lastdb", dir, ENV_LAST_DIR)?;
            let lastal = find_binary_in_explicit_dir("lastal", dir, ENV_LAST_DIR)?;
            return Ok((lastdb, lastal));
        }
    }

    if let Some((lastdb, lastal)) = find_sibling_binaries(current_exe) {
        return Ok((lastdb, lastal));
    }

    let lastdb = find_binary_in_path("lastdb", path_var)?;
    let lastal = find_binary_in_path("lastal", path_var)?;
    Ok((lastdb, lastal))
}

fn status_signal(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

fn format_exit_desc(exit_code: Option<i32>, signal: Option<i32>) -> String {
    match (exit_code, signal) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(sig)) => format!("terminated by signal {sig}"),
        (None, None) => "terminated abnormally".to_string(),
    }
}

fn first_non_empty_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

fn retry_on_etxtbsy<T, F>(mut f: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    for attempt in 0..=MAX_ETXTBSY_RETRIES {
        match f() {
            Err(err)
                if err.kind() == io::ErrorKind::ExecutableFileBusy
                    && attempt < MAX_ETXTBSY_RETRIES =>
            {
                thread::sleep(ETXTBSY_RETRY_DELAY);
            }
            other => return other,
        }
    }
    unreachable!("loop always returns on final attempt")
}

fn probe_version(program: &'static str, path: &Path) -> Result<String, AlignError> {
    let output = retry_on_etxtbsy(|| {
        Command::new(path)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    })
    .map_err(|source| AlignError::SpawnFailed {
        program,
        path: path.to_path_buf(),
        source,
    })?;

    if !output.status.success() {
        let code = output.status.code();
        let sig = status_signal(output.status);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(AlignError::VersionFailed {
            program,
            path: path.to_path_buf(),
            exit_desc: format_exit_desc(code, sig),
            stderr,
        });
    }

    Ok(first_non_empty_line(&output.stdout)
        .or_else(|| first_non_empty_line(&output.stderr))
        .unwrap_or_else(|| "unknown".to_string()))
}

/// Discovers `lastdb` and `lastal` with strict precedence:
/// 1. Explicit `--last-dir` (no fallback if set)
/// 2. `SYNTEN_LAST_DIR` environment variable when set and non-empty (no fallback if set)
/// 3. Sibling directory of `std::env::current_exe()` only when both executable `lastdb` and
///    `lastal` exist there (supports unpacked standalone and npm platform bundles)
/// 4. `PATH` lookup
///
/// Then probes `--version` on both executables.
pub fn discover_last_binaries(last_dir: Option<&Path>) -> Result<LastBinaries, AlignError> {
    let env_last_dir = env::var_os(ENV_LAST_DIR);
    let current_exe = env::current_exe().ok();
    let path_var = env::var_os("PATH");
    let (lastdb, lastal) = resolve_last_binary_paths(
        last_dir,
        env_last_dir.as_deref(),
        current_exe.as_deref(),
        path_var.as_deref(),
    )?;
    let lastdb_version = probe_version("lastdb", &lastdb)?;
    let lastal_version = probe_version("lastal", &lastal)?;
    Ok(LastBinaries {
        lastdb,
        lastal,
        lastdb_version,
        lastal_version,
    })
}

struct StagedDir {
    path: PathBuf,
    armed: bool,
}

impl StagedDir {
    fn create_in(parent: &Path, cache_key: &str) -> Result<Self, AlignError> {
        let pid = std::process::id();
        for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
            let seq = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".tmp.{cache_key}.{pid}.{seq}"));
            let create_res = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = fs::DirBuilder::new();
                    builder.mode(0o700);
                    builder.create(&candidate)
                }
                #[cfg(not(unix))]
                {
                    fs::create_dir(&candidate)
                }
            };
            match create_res {
                Ok(()) => {
                    return Ok(Self {
                        path: candidate,
                        armed: true,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(AlignError::Fs {
                        context: "failed to create LAST index staging directory".to_string(),
                        path: candidate,
                        source,
                    });
                }
            }
        }
        Err(AlignError::Fs {
            context: "exhausted unique staging directory names".to_string(),
            path: parent.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not create unique staging directory",
            ),
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagedDir {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn ensure_parent_dir(path: &Path, context: &str) -> Result<(), AlignError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| AlignError::Fs {
                context: context.to_string(),
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn is_under_temp_dir(path: &Path) -> bool {
    let tmp = env::temp_dir();
    if path.starts_with(&tmp) {
        return true;
    }
    if let Ok(canon_tmp) = fs::canonicalize(&tmp) {
        if path.starts_with(&canon_tmp) {
            return true;
        }
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            if canon_parent.starts_with(&canon_tmp) {
                return true;
            }
        }
    }
    false
}

#[cfg(unix)]
fn validate_existing_cache_dir(cache_dir: &Path) -> Result<(), AlignError> {
    use std::os::unix::fs::MetadataExt;

    let meta = match fs::symlink_metadata(cache_dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(AlignError::Fs {
                context: "failed to inspect LAST index cache directory".to_string(),
                path: cache_dir.to_path_buf(),
                source,
            });
        }
    };

    if is_under_temp_dir(cache_dir) {
        if meta.file_type().is_symlink() {
            return Err(AlignError::Fs {
                context: "refusing to use symlink LAST index cache directory in temp dir"
                    .to_string(),
                path: cache_dir.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "LAST index cache directory in temp dir must not be a symlink",
                ),
            });
        }
        if !meta.file_type().is_dir() {
            return Err(AlignError::Fs {
                context: "LAST index cache directory path is not a directory".to_string(),
                path: cache_dir.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected directory for LAST index cache",
                ),
            });
        }
        if let Some(uid) = current_unix_uid() {
            if meta.uid() != uid {
                return Err(AlignError::Fs {
                    context: "refusing to use LAST index cache directory owned by another user"
                        .to_string(),
                    path: cache_dir.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "LAST index cache directory in temp dir is owned by another user",
                    ),
                });
            }
        }
    }

    Ok(())
}

#[cfg(unix)]
fn validate_temp_cache_dir_owner_via_probe(
    cache_dir: &Path,
    probe_dir: &Path,
) -> Result<(), AlignError> {
    use std::os::unix::fs::MetadataExt;

    if !is_under_temp_dir(cache_dir) {
        return Ok(());
    }
    let cache_meta = fs::symlink_metadata(cache_dir).map_err(|source| AlignError::Fs {
        context: "failed to inspect LAST index cache directory".to_string(),
        path: cache_dir.to_path_buf(),
        source,
    })?;
    let probe_meta = fs::symlink_metadata(probe_dir).map_err(|source| AlignError::Fs {
        context: "failed to inspect LAST index staging directory".to_string(),
        path: probe_dir.to_path_buf(),
        source,
    })?;
    if cache_meta.uid() != probe_meta.uid() {
        return Err(AlignError::Fs {
            context: "refusing to use LAST index cache directory owned by another user".to_string(),
            path: cache_dir.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::PermissionDenied,
                "LAST index cache directory in temp dir is owned by another user",
            ),
        });
    }
    Ok(())
}

fn create_cache_dir(cache_dir: &Path) -> Result<(), AlignError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(cache_dir).map_err(|source| AlignError::Fs {
            context: "failed to create LAST index cache directory".to_string(),
            path: cache_dir.to_path_buf(),
            source,
        })
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(cache_dir).map_err(|source| AlignError::Fs {
            context: "failed to create LAST index cache directory".to_string(),
            path: cache_dir.to_path_buf(),
            source,
        })
    }
}

fn check_cache_hit(entry_dir: &Path, final_marker: &Path) -> Result<bool, AlignError> {
    match fs::symlink_metadata(entry_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AlignError::Fs {
                    context: "refusing to use symlink LAST index cache entry".to_string(),
                    path: entry_dir.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "LAST index cache entry must not be a symlink",
                    ),
                });
            }
            if !meta.file_type().is_dir() {
                return Err(AlignError::Fs {
                    context: "LAST index cache entry is not a directory".to_string(),
                    path: entry_dir.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected directory for LAST index cache entry",
                    ),
                });
            }
            #[cfg(unix)]
            if is_under_temp_dir(entry_dir) {
                use std::os::unix::fs::MetadataExt;
                if let Some(uid) = current_unix_uid() {
                    if meta.uid() != uid {
                        return Err(AlignError::Fs {
                            context: "refusing to use LAST index cache entry owned by another user"
                                .to_string(),
                            path: entry_dir.to_path_buf(),
                            source: io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "LAST index cache entry in temp dir is owned by another user",
                            ),
                        });
                    }
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(AlignError::Fs {
                context: "failed to inspect LAST index cache entry".to_string(),
                path: entry_dir.to_path_buf(),
                source,
            });
        }
    }

    match fs::symlink_metadata(final_marker) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AlignError::Fs {
                    context: "refusing to use symlink LAST index marker".to_string(),
                    path: final_marker.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "LAST index marker must not be a symlink",
                    ),
                });
            }
            Ok(meta.file_type().is_file())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(AlignError::Fs {
            context: "failed to inspect LAST index marker".to_string(),
            path: final_marker.to_path_buf(),
            source,
        }),
    }
}

fn ensure_cached_index(
    bins: &LastBinaries,
    subject_fasta: &Path,
    mode: MoleculeMode,
    cache_dir: &Path,
    cache_key: &str,
) -> Result<(PathBuf, bool), AlignError> {
    #[cfg(unix)]
    validate_existing_cache_dir(cache_dir)?;

    let entry_dir = cache_dir.join(cache_key);
    let final_prefix = entry_dir.join("db");
    let final_marker = entry_dir.join("db.prj");

    if check_cache_hit(&entry_dir, &final_marker)? {
        return Ok((final_prefix, true));
    }

    create_cache_dir(cache_dir)?;
    #[cfg(unix)]
    validate_existing_cache_dir(cache_dir)?;

    let mut staged = StagedDir::create_in(cache_dir, cache_key)?;
    #[cfg(unix)]
    validate_temp_cache_dir_owner_via_probe(cache_dir, staged.path())?;

    let staged_prefix = staged.path().join("db");
    let staged_marker = staged.path().join("db.prj");
    let staged_prefix_arg = safe_cli_path(&staged_prefix);
    let subject_fasta_arg = safe_cli_path(subject_fasta);

    let output = retry_on_etxtbsy(|| {
        let mut cmd = Command::new(&bins.lastdb);
        for arg in mode.lastdb_mode_args() {
            cmd.arg(arg);
        }
        cmd.arg(staged_prefix_arg.as_ref())
            .arg(subject_fasta_arg.as_ref())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    })
    .map_err(|source| AlignError::SpawnFailed {
        program: "lastdb",
        path: bins.lastdb.clone(),
        source,
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(AlignError::command_failed("lastdb", output.status, stderr));
    }

    if !staged_marker.is_file() {
        return Err(AlignError::IncompleteIndex {
            path: staged_marker,
        });
    }

    match fs::rename(staged.path(), &entry_dir) {
        Ok(()) => {
            staged.disarm();
            Ok((final_prefix, false))
        }
        Err(source) => {
            // Concurrent builder may have populated the same content-addressed entry.
            if check_cache_hit(&entry_dir, &final_marker)? {
                Ok((final_prefix, true))
            } else {
                Err(AlignError::Fs {
                    context: "failed to commit LAST index cache entry".to_string(),
                    path: entry_dir,
                    source,
                })
            }
        }
    }
}

fn drain_bounded_stderr<R: Read>(mut reader: R) -> String {
    let mut captured = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if captured.len() < MAX_STDERR_CAPTURE_BYTES {
                    let remaining = MAX_STDERR_CAPTURE_BYTES - captured.len();
                    let take = n.min(remaining);
                    captured.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let mut text = String::from_utf8_lossy(&captured).into_owned();
    if truncated {
        text.push_str("\n... (stderr truncated)");
    }
    text
}

fn copy_stream<R: Read, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let mut buf = vec![0u8; STREAM_BUF_CAPACITY];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => writer.write_all(&buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn stream_lastal_child<W: Write>(
    child: &mut Child,
    lastal_path: &Path,
    staged_path: &Path,
    writer: &mut W,
) -> Result<(), AlignError> {
    let child_stdout = child
        .stdout
        .take()
        .expect("lastal stdout was configured as Stdio::piped()");
    let child_stderr = child
        .stderr
        .take()
        .expect("lastal stderr was configured as Stdio::piped()");

    let (copy_result, stderr_text) = thread::scope(|scope| {
        let stderr_handle = scope.spawn(|| drain_bounded_stderr(child_stderr));
        let copy_res = copy_stream(child_stdout, writer);
        if copy_res.is_err() {
            // `child_stdout` was already consumed and dropped by `copy_stream`.
            // Terminate the child before joining stderr so a write failure cannot deadlock
            // waiting on a child that ignores SIGPIPE or continues computing.
            let _ = child.kill();
        }
        let stderr_str = stderr_handle.join().unwrap_or_default();
        (copy_res, stderr_str)
    });

    let status = child.wait().map_err(|source| AlignError::Fs {
        context: "failed to wait for lastal child process".to_string(),
        path: lastal_path.to_path_buf(),
        source,
    })?;

    if let Err(source) = copy_result {
        return Err(AlignError::Fs {
            context: "failed while streaming lastal stdout to disk".to_string(),
            path: staged_path.to_path_buf(),
            source,
        });
    }

    if !status.success() {
        return Err(AlignError::command_failed("lastal", status, stderr_text));
    }

    Ok(())
}

fn run_lastal_streaming(
    bins: &LastBinaries,
    db_prefix: &Path,
    query_fasta: &Path,
    cpus: usize,
    compress: CompressMode,
    output_base: &Path,
) -> Result<(PathBuf, Vec<String>), AlignError> {
    let codec = compress.resolve_for(ArtifactKind::BulkyAlignment);
    let final_output = resolve_output_path(output_base, codec);
    ensure_parent_dir(
        &final_output,
        "failed to create parent directory for LAST alignment output",
    )?;

    let (staged, file) =
        StagedTempFile::create_sibling(&final_output, "lastal").map_err(|source| {
            AlignError::Fs {
                context: "failed to create staging file for lastal".to_string(),
                path: final_output.clone(),
                source,
            }
        })?;
    let mut writer = wrap_writer(file, codec).map_err(|source| AlignError::Fs {
        context: "failed to initialize compressed alignment writer".to_string(),
        path: staged.temp_path().to_path_buf(),
        source,
    })?;

    let cpus_str = cpus.to_string();
    let db_prefix_arg = safe_cli_path(db_prefix);
    let query_fasta_arg = safe_cli_path(query_fasta);
    let lastal_args_display = vec![
        "-u".to_string(),
        "0".to_string(),
        "-i1M".to_string(),
        "-f".to_string(),
        "BlastTab".to_string(),
        "-P".to_string(),
        cpus_str.clone(),
        db_prefix_arg.to_string_lossy().into_owned(),
        query_fasta_arg.to_string_lossy().into_owned(),
    ];

    let mut child = retry_on_etxtbsy(|| {
        Command::new(&bins.lastal)
            .args(["-u", "0", "-i1M", "-f", "BlastTab", "-P", &cpus_str])
            .arg(db_prefix_arg.as_ref())
            .arg(query_fasta_arg.as_ref())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    })
    .map_err(|source| AlignError::SpawnFailed {
        program: "lastal",
        path: bins.lastal.clone(),
        source,
    })?;

    if let Err(err) = stream_lastal_child(&mut child, &bins.lastal, staged.temp_path(), &mut writer)
    {
        // Drop writer before StagedTempFile drops so the file handle is closed cleanly.
        drop(writer);
        return Err(err);
    }

    let file = writer.finish().map_err(|source| AlignError::Fs {
        context: "failed to finalize alignment output stream".to_string(),
        path: staged.temp_path().to_path_buf(),
        source,
    })?;
    drop(file);

    staged.commit().map_err(|source| AlignError::Fs {
        context: "failed to commit alignment output file".to_string(),
        path: final_output.clone(),
        source,
    })?;

    Ok((final_output, lastal_args_display))
}

fn write_provenance_json(path: &Path, provenance: &AlignProvenance) -> Result<(), AlignError> {
    ensure_parent_dir(
        path,
        "failed to create parent directory for provenance JSON",
    )?;
    let (staged, mut file) =
        StagedTempFile::create_sibling(path, "provenance").map_err(|source| AlignError::Fs {
            context: "failed to create staging file for provenance".to_string(),
            path: path.to_path_buf(),
            source,
        })?;
    let json = provenance.to_json();
    file.write_all(json.as_bytes())
        .and_then(|()| file.flush())
        .map_err(|source| AlignError::Fs {
            context: "failed to write provenance JSON".to_string(),
            path: staged.temp_path().to_path_buf(),
            source,
        })?;
    drop(file);
    staged.commit().map_err(|source| AlignError::Fs {
        context: "failed to commit provenance JSON file".to_string(),
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Runs live upstream LAST (`lastdb` on subject `B` with content-addressed index cache, then
/// `lastal` with query `A` streaming through `--compress` to an atomic output file) and emits
/// provenance diagnostics to stderr (plus an optional JSON sidecar).
pub fn run_last_align(config: &AlignConfig) -> Result<AlignOutput, AlignError> {
    if config.cpus == 0 {
        return Err(AlignError::InvalidCpus(0));
    }
    if !config.query_fasta.is_file() {
        return Err(AlignError::MissingFasta {
            role: "query",
            path: config.query_fasta.clone(),
        });
    }
    if !config.subject_fasta.is_file() {
        return Err(AlignError::MissingFasta {
            role: "subject",
            path: config.subject_fasta.clone(),
        });
    }

    let bins = discover_last_binaries(config.last_dir.as_deref())?;
    let target_blake3 = hash_file_blake3(&config.subject_fasta)?;
    let cache_key = compute_index_cache_key(
        &target_blake3,
        config.mode,
        &bins.lastdb_version,
        config.mode.lastdb_mode_args(),
    );
    let cache_dir = config.cache_dir.clone().unwrap_or_else(default_cache_dir);

    let (db_prefix, cache_hit) = ensure_cached_index(
        &bins,
        &config.subject_fasta,
        config.mode,
        &cache_dir,
        &cache_key,
    )?;

    let mut lastdb_args: Vec<String> = config
        .mode
        .lastdb_mode_args()
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    lastdb_args.push(safe_cli_path(&db_prefix).to_string_lossy().into_owned());
    lastdb_args.push(
        safe_cli_path(&config.subject_fasta)
            .to_string_lossy()
            .into_owned(),
    );

    let (output_path, lastal_args) = run_lastal_streaming(
        &bins,
        &db_prefix,
        &config.query_fasta,
        config.cpus,
        config.compress,
        &config.output_base,
    )?;

    let provenance = AlignProvenance {
        synten_version: env!("CARGO_PKG_VERSION").to_string(),
        mode: config.mode,
        query_fasta: config.query_fasta.clone(),
        subject_fasta: config.subject_fasta.clone(),
        target_blake3,
        lastdb_path: bins.lastdb,
        lastal_path: bins.lastal,
        lastdb_version: bins.lastdb_version,
        lastal_version: bins.lastal_version,
        lastdb_args,
        lastal_args,
        cache_key,
        cache_dir,
        cache_hit,
        cpus: config.cpus,
        output_path: output_path.clone(),
    };

    eprintln!(
        "synten align: mode={} lastdb_version={:?} lastal_version={:?} target_blake3={} cache={} cache_key={} lastdb_args={:?} lastal_args={:?} output={}",
        provenance.mode.as_str(),
        provenance.lastdb_version,
        provenance.lastal_version,
        provenance.target_blake3,
        if provenance.cache_hit { "hit" } else { "miss" },
        provenance.cache_key,
        provenance.lastdb_args,
        provenance.lastal_args,
        provenance.output_path.display(),
    );

    if let Some(prov_path) = &config.provenance_path {
        write_provenance_json(prov_path, &provenance)?;
    }

    Ok(AlignOutput {
        last_path: output_path,
        provenance,
    })
}

fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_kv_str(out: &mut String, key: &str, value: &str, trailing_comma: bool) {
    out.push_str("  ");
    push_json_escaped(out, key);
    out.push_str(": ");
    push_json_escaped(out, value);
    if trailing_comma {
        out.push(',');
    }
    out.push('\n');
}

fn push_json_kv_path(out: &mut String, key: &str, path: &Path, trailing_comma: bool) {
    let text = path.to_string_lossy();
    push_json_kv_str(out, key, &text, trailing_comma);
}

fn push_json_kv_str_array(out: &mut String, key: &str, values: &[String], trailing_comma: bool) {
    out.push_str("  ");
    push_json_escaped(out, key);
    out.push_str(": [");
    for (idx, value) in values.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        push_json_escaped(out, value);
    }
    out.push(']');
    if trailing_comma {
        out.push(',');
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

    #[cfg(unix)]
    struct FailingWriter;

    #[cfg(unix)]
    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("simulated disk full (ENOSPC)"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn safe_cli_path_prefixes_only_relative_leading_dash_paths() {
        assert_eq!(
            safe_cli_path(Path::new("-spA.pep")).as_ref(),
            Path::new("./-spA.pep")
        );
        assert_eq!(
            safe_cli_path(Path::new("-cache/key/db")).as_ref(),
            Path::new("./-cache/key/db")
        );
        assert_eq!(safe_cli_path(Path::new("-")).as_ref(), Path::new("./-"));
        assert_eq!(
            safe_cli_path(Path::new("./-spA.pep")).as_ref(),
            Path::new("./-spA.pep")
        );
        assert_eq!(
            safe_cli_path(Path::new("spA.pep")).as_ref(),
            Path::new("spA.pep")
        );
        assert_eq!(
            safe_cli_path(Path::new("/tmp/-spA.pep")).as_ref(),
            Path::new("/tmp/-spA.pep")
        );
    }

    #[test]
    fn strip_windows_verbatim_str_handles_drive_unc_and_device_paths() {
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\C:\Users\bio\bin\lastdb.exe").as_deref(),
            Some(r"C:\Users\bio\bin\lastdb.exe")
        );
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\UNC\fileserver\share\bin").as_deref(),
            Some(r"\\fileserver\share\bin")
        );
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\Volume{1234-5678}\bin"),
            None
        );
        assert_eq!(strip_windows_verbatim_str(r"C:\Users\bio\bin"), None);
        assert_eq!(strip_windows_verbatim_str("/usr/local/bin"), None);
    }

    #[test]
    fn strip_windows_verbatim_str_preserves_paths_win32_would_reinterpret() {
        for prefix in [r"\\?\C:\", r"\\?\UNC\server\share\"] {
            for suffix in [
                "NUL.pep",
                r"con\bin",
                "Aux.txt",
                "PrN .cds",
                "CoM1.fa",
                "lpT9",
                "COM²",
                r"foo.\bin",
                "bar ",
                r".\bin",
                r"dir\..\bin",
            ] {
                let path = format!("{prefix}{suffix}");
                assert_eq!(strip_windows_verbatim_str(&path), None, "{path}");
            }
        }
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\C:\data sets\com10\null.pep").as_deref(),
            Some(r"C:\data sets\com10\null.pep")
        );
        assert_eq!(
            strip_windows_verbatim_str(&format!(r"\\?\C:\{}", "a".repeat(245))),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn path_lookup_strips_only_short_verbatim_directories() {
        let temp = tempfile::tempdir().unwrap();
        let short = fs::canonicalize(temp.path()).unwrap();
        assert!(short.to_string_lossy().starts_with(r"\\?\"));
        let long = short.join("a".repeat(125)).join("b".repeat(125));
        fs::create_dir_all(&long).unwrap();
        fs::write(short.join("lastdb.exe"), b"stub").unwrap();
        fs::write(long.join("lastal.exe"), b"stub").unwrap();

        let path = env::join_paths([&short, &long]).unwrap();
        let (db, al) = resolve_last_binary_paths(None, None, None, Some(&path)).unwrap();
        assert!(!db.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(fs::canonicalize(db).unwrap(), short.join("lastdb.exe"));
        assert_eq!(al, long.join("lastal.exe"));
    }

    #[test]
    fn find_sibling_binaries_discovers_platform_named_executables() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let bin_dir = dir.path().join("bundle_bin");
        fs::create_dir_all(&bin_dir).unwrap();

        let make_exec = |p: &Path| {
            fs::write(p, b"stub").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(p).unwrap().permissions();
                perms.set_mode(0o755);
                fs::set_permissions(p, perms).unwrap();
            }
        };

        let exe = bin_dir.join(binary_filename("synten"));
        let lastdb = bin_dir.join(binary_filename("lastdb"));
        let lastal = bin_dir.join(binary_filename("lastal"));
        make_exec(&exe);
        make_exec(&lastdb);
        make_exec(&lastal);

        let (found_db, found_al) =
            find_sibling_binaries(Some(&exe)).expect("should discover sibling LAST binaries");
        assert_eq!(
            found_db.file_name().and_then(OsStr::to_str),
            Some(binary_filename("lastdb").as_str())
        );
        assert_eq!(
            found_al.file_name().and_then(OsStr::to_str),
            Some(binary_filename("lastal").as_str())
        );
        #[cfg(windows)]
        {
            assert!(
                !found_db.to_string_lossy().starts_with(r"\\?\"),
                "Windows sibling path should strip short verbatim prefix: {found_db:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_default_cache_dir_scopes_temp_fallback_per_user() {
        let tmp = env::temp_dir();
        let resolved = resolve_default_cache_dir(None, None, None, tmp.clone());
        let bare = tmp.join("synten-last-index");
        assert_ne!(
            resolved, bare,
            "Unix fallback must not return bare shared temp path {bare:?}"
        );
        let name = resolved
            .file_name()
            .expect("cache dir filename")
            .to_string_lossy();
        assert!(
            name.starts_with("synten-last-index-") && name.len() > "synten-last-index-".len(),
            "expected user-scoped temp fallback name, got: {name}"
        );
        assert_eq!(resolved.parent(), Some(tmp.as_path()));
    }

    #[cfg(unix)]
    #[test]
    fn find_sibling_binaries_prefers_canonical_target_parent_over_symlink_dir() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::TempDir::new().expect("tempdir");
        let target_dir = dir.path().join("target_bin");
        let link_dir = dir.path().join("link_bin");
        fs::create_dir_all(&target_dir).unwrap();
        fs::create_dir_all(&link_dir).unwrap();

        let make_exec = |p: &Path| {
            fs::write(p, "#!/bin/sh\nexit 0\n").unwrap();
            let mut perms = fs::metadata(p).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(p, perms).unwrap();
        };

        let target_exe = target_dir.join("synten");
        make_exec(&target_exe);
        make_exec(&target_dir.join("lastdb"));
        make_exec(&target_dir.join("lastal"));

        let link_exe = link_dir.join("synten");
        symlink(&target_exe, &link_exe).unwrap();
        make_exec(&link_dir.join("lastdb"));
        make_exec(&link_dir.join("lastal"));

        let (found_db, found_al) =
            find_sibling_binaries(Some(&link_exe)).expect("should find sibling binaries");
        let canon_target = fs::canonicalize(&target_dir).unwrap();
        assert_eq!(found_db, canon_target.join("lastdb"));
        assert_eq!(found_al, canon_target.join("lastal"));
    }

    #[cfg(unix)]
    #[test]
    fn stream_lastal_child_write_error_kills_child_without_deadlock_and_reports_fs_error() {
        // Child ignores SIGPIPE, emits stdout to trigger FailingWriter, then sleeps holding stderr
        // open. Killing the child before joining stderr must prevent a 30s hang, and checking
        // copy_result before status.success() must surface AlignError::Fs rather than SIGKILL/OOM.
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                "trap '' PIPE; printf 'A1\tB1\t99.0\t100\t1\t0\t1\t100\t1\t100\t1e-50\t200\n'; exec sleep 30",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh child");

        let start = Instant::now();
        let err = stream_lastal_child(
            &mut child,
            Path::new("/bin/sh"),
            Path::new("/tmp/fake.last.tmp"),
            &mut FailingWriter,
        )
        .expect_err("simulated write failure must return Err");
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(5),
            "stream_lastal_child hung instead of killing child before stderr join: {elapsed:?}"
        );
        match err {
            AlignError::Fs {
                context,
                path,
                source,
            } => {
                assert!(
                    context.contains("streaming lastal stdout"),
                    "unexpected context: {context}"
                );
                assert_eq!(path, Path::new("/tmp/fake.last.tmp"));
                assert!(
                    source.to_string().contains("simulated disk full"),
                    "unexpected source error: {source}"
                );
            }
            other => {
                panic!(
                    "expected AlignError::Fs for write error (not CommandFailed/OOM), got: {other:?}"
                )
            }
        }
    }
}
