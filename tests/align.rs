mod common;

use std::fs;
use std::path::{Path, PathBuf};

use synten::align::{
    AlignConfig, AlignError, MoleculeMode, append_fasta_ext, compute_index_cache_key,
    default_cache_dir, discover_last_binaries, hash_file_blake3, run_last_align,
};
use synten::io::CompressMode;
use tempfile::TempDir;

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SCRIPT_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{seq}"));
    let path = dir.join(name);
    let script = format!("#!/bin/sh\nset -eu\n{body}\n");
    fs::write(&tmp, script).expect("write mock script");
    let mut perms = fs::metadata(&tmp).expect("metadata").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tmp, perms).expect("chmod +x");
    fs::rename(&tmp, &path).expect("rename mock script");
    path
}

#[cfg(unix)]
#[test]
fn discover_last_binaries_from_explicit_dir_and_errors() {
    let dir = TempDir::new().expect("tempdir");

    // Missing both binaries in explicit --last-dir -> BinaryNotFound (no PATH fallback).
    let err = discover_last_binaries(Some(dir.path())).expect_err("missing binaries should fail");
    assert!(
        matches!(err, AlignError::BinaryNotFound { name: "lastdb", .. }),
        "expected BinaryNotFound for lastdb, got: {err:?}"
    );

    // Create valid mock lastdb and lastal.
    write_executable_script(dir.path(), "lastdb", "printf 'lastdb 1655\\n'");
    write_executable_script(dir.path(), "lastal", "printf 'lastal 1655\\n'");

    let bins = discover_last_binaries(Some(dir.path())).expect("discover mock binaries");
    assert_eq!(bins.lastdb, dir.path().join("lastdb"));
    assert_eq!(bins.lastal, dir.path().join("lastal"));
    assert_eq!(bins.lastdb_version, "lastdb 1655");
    assert_eq!(bins.lastal_version, "lastal 1655");

    // Non-executable lastal -> BinaryNotExecutable.
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&bins.lastal).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&bins.lastal, perms).unwrap();
    }
    let err = discover_last_binaries(Some(dir.path())).expect_err("non-executable should fail");
    assert!(
        matches!(err, AlignError::BinaryNotExecutable { name: "lastal", .. }),
        "expected BinaryNotExecutable for lastal, got: {err:?}"
    );

    // Non-zero --version exit -> VersionFailed with stderr.
    write_executable_script(
        dir.path(),
        "lastal",
        "printf 'corrupt binary\\n' >&2\nexit 1",
    );
    let err = discover_last_binaries(Some(dir.path())).expect_err("failing --version should fail");
    match err {
        AlignError::VersionFailed {
            program: "lastal",
            stderr,
            ..
        } => {
            assert!(
                stderr.contains("corrupt binary"),
                "expected child stderr, got: {stderr}"
            );
        }
        other => panic!("expected VersionFailed for lastal, got: {other:?}"),
    }
}

#[test]
fn append_fasta_ext_preserves_multidot_species_prefixes() {
    assert_eq!(
        append_fasta_ext(Path::new("dir/sp.v1.2"), MoleculeMode::Protein),
        PathBuf::from("dir/sp.v1.2.pep")
    );
    assert_eq!(
        append_fasta_ext(Path::new("dir/sp.v1.2"), MoleculeMode::Cds),
        PathBuf::from("dir/sp.v1.2.cds")
    );
    let cache = default_cache_dir();
    assert!(!cache.as_os_str().is_empty());
}

#[test]
fn cache_key_changes_with_target_hash_mode_version_and_args() {
    let dir = TempDir::new().expect("tempdir");
    let fasta1 = dir.path().join("B.pep");
    let fasta2 = dir.path().join("B2.pep");
    fs::write(&fasta1, ">g1\nMKTLL\n").unwrap();
    fs::write(&fasta2, ">g1\nMKTLA\n").unwrap();

    let h1 = hash_file_blake3(&fasta1).expect("hash1");
    let h2 = hash_file_blake3(&fasta2).expect("hash2");
    assert_eq!(h1.len(), 64);
    assert_ne!(h1, h2);

    let k_prot = compute_index_cache_key(&h1, MoleculeMode::Protein, "lastdb 1655", &["-p"]);
    let k_prot_same = compute_index_cache_key(&h1, MoleculeMode::Protein, "lastdb 1655", &["-p"]);
    assert_eq!(k_prot, k_prot_same);
    assert_eq!(k_prot.len(), 64);

    let k_target = compute_index_cache_key(&h2, MoleculeMode::Protein, "lastdb 1655", &["-p"]);
    let k_mode = compute_index_cache_key(&h1, MoleculeMode::Cds, "lastdb 1655", &[]);
    let k_ver = compute_index_cache_key(&h1, MoleculeMode::Protein, "lastdb 1656", &["-p"]);
    let k_args = compute_index_cache_key(&h1, MoleculeMode::Protein, "lastdb 1655", &["-p", "-c"]);

    assert_ne!(k_prot, k_target);
    assert_ne!(k_prot, k_mode);
    assert_ne!(k_prot, k_ver);
    assert_ne!(k_prot, k_args);
}

#[cfg(unix)]
fn install_mock_last(bin_dir: &Path, version: &str, log_file: &Path, payload_file: &Path) {
    let log_str = log_file.to_str().expect("utf8 log path");
    let payload_str = payload_file.to_str().expect("utf8 payload path");

    // Mock lastdb: prints version on --version, logs argv, and creates <prefix>.prj
    let lastdb_body = format!(
        r#"if [ "${{1:-}}" = "--version" ]; then
  printf 'lastdb {version}\n'
  exit 0
fi
printf 'lastdb:' >> '{log_str}'
for a in "$@"; do printf ' [%s]' "$a" >> '{log_str}'; done
printf '\n' >> '{log_str}'
if [ "$1" = "-p" ]; then
  prefix="$2"
  fasta="$3"
else
  prefix="$1"
  fasta="$2"
fi
[ -f "$fasta" ] || {{ printf 'missing fasta %s\n' "$fasta" >&2; exit 2; }}
printf 'version=1655\n' > "${{prefix}}.prj"
printf 'mock-tis\n' > "${{prefix}}.tis"
"#
    );

    // Mock lastal: prints version on --version, logs argv, verifies db.prj and query fasta, emits payload
    let lastal_body = format!(
        r#"if [ "${{1:-}}" = "--version" ]; then
  printf 'lastal {version}\n'
  exit 0
fi
printf 'lastal:' >> '{log_str}'
for a in "$@"; do printf ' [%s]' "$a" >> '{log_str}'; done
printf '\n' >> '{log_str}'
# Expected args: -u 0 -i1M -f BlastTab -P <cpus> <prefix> <query_fasta>
prefix="$8"
query="$9"
[ -f "${{prefix}}.prj" ] || {{ printf 'missing index %s.prj\n' "$prefix" >&2; exit 3; }}
[ -f "$query" ] || {{ printf 'missing query %s\n' "$query" >&2; exit 4; }}
while IFS= read -r line || [ -n "$line" ]; do
  printf '%s\n' "$line"
done < '{payload_str}'
"#
    );

    write_executable_script(bin_dir, "lastdb", &lastdb_body);
    write_executable_script(bin_dir, "lastal", &lastal_body);
}

#[cfg(unix)]
#[test]
fn run_last_align_protein_and_cds_args_cache_hit_miss_and_invalidation() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    let log_file = dir.path().join("invocations.log");
    let payload_file = common::fixture_dir("cross_small").join("A.B.last");
    install_mock_last(&bin_dir, "1655", &log_file, &payload_file);

    let a_pep = dir.path().join("A.pep");
    let b_pep = dir.path().join("B.pep");
    let a_cds = dir.path().join("A.cds");
    let b_cds = dir.path().join("B.cds");
    fs::write(&a_pep, ">A1g01\nMKTLL\n").unwrap();
    fs::write(&b_pep, ">B1g01\nMKTLL\n").unwrap();
    fs::write(&a_cds, ">A1g01\nATGAAA\n").unwrap();
    fs::write(&b_cds, ">B1g01\nATGAAA\n").unwrap();

    // 1) Protein mode: cache miss -> runs lastdb -p <prefix> B.pep and lastal -u 0 -i1M -f BlastTab -P 2 <prefix> A.pep
    let cfg_prot = AlignConfig {
        query_fasta: a_pep.clone(),
        subject_fasta: b_pep.clone(),
        mode: MoleculeMode::Protein,
        cpus: 2,
        compress: CompressMode::None,
        last_dir: Some(bin_dir.clone()),
        cache_dir: Some(cache_dir.clone()),
        provenance_path: None,
        output_base: dir.path().join("A.B.last"),
    };
    let out1 = run_last_align(&cfg_prot).expect("protein run 1");
    assert!(!out1.provenance.cache_hit, "first run must be cache miss");
    assert_eq!(out1.last_path, dir.path().join("A.B.last"));
    assert_eq!(
        fs::read_to_string(&out1.last_path).unwrap(),
        fs::read_to_string(&payload_file).unwrap()
    );
    let expected_prefix = cache_dir.join(&out1.provenance.cache_key).join("db");
    assert!(
        cache_dir
            .join(&out1.provenance.cache_key)
            .join("db.prj")
            .is_file()
    );
    assert_eq!(
        out1.provenance.lastdb_args,
        vec![
            "-p".to_string(),
            expected_prefix.to_string_lossy().into_owned(),
            b_pep.to_string_lossy().into_owned(),
        ]
    );
    assert_eq!(
        out1.provenance.lastal_args,
        vec![
            "-u".to_string(),
            "0".to_string(),
            "-i1M".to_string(),
            "-f".to_string(),
            "BlastTab".to_string(),
            "-P".to_string(),
            "2".to_string(),
            expected_prefix.to_string_lossy().into_owned(),
            a_pep.to_string_lossy().into_owned(),
        ]
    );

    let log1 = fs::read_to_string(&log_file).unwrap();
    assert_eq!(log1.lines().filter(|l| l.starts_with("lastdb:")).count(), 1);
    assert_eq!(log1.lines().filter(|l| l.starts_with("lastal:")).count(), 1);

    // 2) Second protein run with identical B.pep -> cache HIT (lastdb NOT re-invoked!)
    let out2 = run_last_align(&cfg_prot).expect("protein run 2");
    assert!(out2.provenance.cache_hit, "second run must hit index cache");
    assert_eq!(out2.provenance.cache_key, out1.provenance.cache_key);
    let log2 = fs::read_to_string(&log_file).unwrap();
    assert_eq!(
        log2.lines().filter(|l| l.starts_with("lastdb:")).count(),
        1,
        "cache hit must not re-run lastdb"
    );
    assert_eq!(log2.lines().filter(|l| l.starts_with("lastal:")).count(), 2);

    // 3) CDS mode omits -p, uses B.cds / A.cds, and produces a distinct cache key
    let cfg_cds = AlignConfig {
        query_fasta: a_cds.clone(),
        subject_fasta: b_cds.clone(),
        mode: MoleculeMode::Cds,
        cpus: 3,
        compress: CompressMode::None,
        last_dir: Some(bin_dir.clone()),
        cache_dir: Some(cache_dir.clone()),
        provenance_path: None,
        output_base: dir.path().join("A.B.cds.last"),
    };
    let out_cds = run_last_align(&cfg_cds).expect("cds run");
    assert!(!out_cds.provenance.cache_hit);
    assert_ne!(out_cds.provenance.cache_key, out1.provenance.cache_key);
    let cds_prefix = cache_dir.join(&out_cds.provenance.cache_key).join("db");
    assert_eq!(
        out_cds.provenance.lastdb_args,
        vec![
            cds_prefix.to_string_lossy().into_owned(),
            b_cds.to_string_lossy().into_owned(),
        ]
    );

    // 4) Mutating target FASTA content invalidates cache key (rebuilds index)
    fs::write(&b_pep, ">B1g01\nMKTLLVV\n").unwrap();
    let out3 = run_last_align(&cfg_prot).expect("protein run after target mutation");
    assert!(!out3.provenance.cache_hit);
    assert_ne!(out3.provenance.cache_key, out1.provenance.cache_key);

    // 5) Changing LAST version invalidates cache key
    install_mock_last(&bin_dir, "1656", &log_file, &payload_file);
    let out4 = run_last_align(&cfg_prot).expect("protein run after version bump");
    assert!(!out4.provenance.cache_hit);
    assert_ne!(out4.provenance.cache_key, out3.provenance.cache_key);
}

#[cfg(unix)]
#[test]
fn failed_lastdb_cleans_up_staging_directory() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    write_executable_script(
        &bin_dir,
        "lastdb",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastdb 1655\n'; exit 0; fi
printf 'partial' > "${2}.tis"
printf 'lastdb boom\n' >&2
exit 1"#,
    );
    write_executable_script(
        &bin_dir,
        "lastal",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
exit 0"#,
    );

    let a_pep = dir.path().join("A.pep");
    let b_pep = dir.path().join("B.pep");
    fs::write(&a_pep, ">A1\nMKT\n").unwrap();
    fs::write(&b_pep, ">B1\nMKT\n").unwrap();

    let cfg = AlignConfig {
        query_fasta: a_pep,
        subject_fasta: b_pep,
        mode: MoleculeMode::Protein,
        cpus: 1,
        compress: CompressMode::None,
        last_dir: Some(bin_dir),
        cache_dir: Some(cache_dir.clone()),
        provenance_path: None,
        output_base: dir.path().join("A.B.last"),
    };
    let err = run_last_align(&cfg).expect_err("lastdb failure should error");
    match err {
        AlignError::CommandFailed {
            program: "lastdb",
            exit_code: Some(1),
            stderr,
            ..
        } => {
            assert!(stderr.contains("lastdb boom"), "stderr={stderr}");
        }
        other => panic!("expected CommandFailed for lastdb, got: {other:?}"),
    }

    // Zero leftover staging or cache entries in cache_dir
    let entries: Vec<_> = fs::read_dir(&cache_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        entries.is_empty(),
        "expected empty cache_dir after failed lastdb, found: {entries:?}"
    );
    assert!(!dir.path().join("A.B.last").exists());
}

#[cfg(unix)]
#[test]
fn run_last_align_streams_zst_gz_none_and_handles_paths_with_spaces_and_provenance_json() {
    use synten::io::{CompressionCodec, detect_compression};

    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("last bins");
    let cache_dir = dir.path().join("index cache");
    let data_dir = dir.path().join("genome inputs");
    let out_dir = dir.path().join("align out");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();

    let log_file = dir.path().join("calls.log");
    let payload_file = common::fixture_dir("cross_small").join("A.B.last");
    let expected_payload = fs::read_to_string(&payload_file).unwrap();
    install_mock_last(&bin_dir, "1655", &log_file, &payload_file);

    let a_pep = data_dir.join("sp A.pep");
    let b_pep = data_dir.join("sp B.pep");
    fs::write(&a_pep, ">A1g01\nMKTLL\n").unwrap();
    fs::write(&b_pep, ">B1g01\nMKTLL\n").unwrap();

    // Auto -> zstd + JSON provenance sidecar
    let prov_path = out_dir.join("prov report.json");
    let cfg_auto = AlignConfig {
        query_fasta: a_pep.clone(),
        subject_fasta: b_pep.clone(),
        mode: MoleculeMode::Protein,
        cpus: 2,
        compress: CompressMode::Auto,
        last_dir: Some(bin_dir.clone()),
        cache_dir: Some(cache_dir.clone()),
        provenance_path: Some(prov_path.clone()),
        output_base: out_dir.join("sp A.sp B.last"),
    };
    let out_auto = run_last_align(&cfg_auto).expect("auto zst with spaces");
    assert_eq!(out_auto.last_path, out_dir.join("sp A.sp B.last.zst"));
    assert_eq!(
        detect_compression(&fs::read(&out_auto.last_path).unwrap()),
        CompressionCodec::Zstd
    );
    assert_eq!(common::read_decoded(&out_auto.last_path), expected_payload);
    assert!(prov_path.is_file(), "expected provenance JSON sidecar");

    let json = fs::read_to_string(&prov_path).unwrap();
    assert!(json.starts_with("{\n") && json.ends_with("}\n"));
    for key in [
        "\"synten_version\"",
        "\"mode\": \"protein\"",
        "\"query_fasta\"",
        "\"subject_fasta\"",
        "\"target_blake3\"",
        "\"lastdb_path\"",
        "\"lastal_path\"",
        "\"lastdb_version\": \"lastdb 1655\"",
        "\"lastal_version\": \"lastal 1655\"",
        "\"lastdb_args\"",
        "\"lastal_args\"",
        "\"cache_key\"",
        "\"cache_dir\"",
        "\"cache_hit\": false",
        "\"cpus\": 2",
        "\"output_path\"",
    ] {
        assert!(
            json.contains(key),
            "missing {key} in provenance JSON:\n{json}"
        );
    }
    assert!(
        json.contains("sp A.pep")
            && json.contains("sp B.pep")
            && json.contains("sp A.sp B.last.zst"),
        "expected space-containing paths in provenance JSON:\n{json}"
    );

    // Gzip + no provenance path -> must not emit any extra provenance file
    let cfg_gz = AlignConfig {
        compress: CompressMode::Gz,
        provenance_path: None,
        output_base: out_dir.join("sp A.sp B.gztest.last"),
        ..cfg_auto
    };
    let out_gz = run_last_align(&cfg_gz).expect("gz run");
    assert!(out_gz.provenance.cache_hit);
    assert_eq!(out_gz.last_path, out_dir.join("sp A.sp B.gztest.last.gz"));
    assert_eq!(
        detect_compression(&fs::read(&out_gz.last_path).unwrap()),
        CompressionCodec::Gzip
    );
    assert_eq!(common::read_decoded(&out_gz.last_path), expected_payload);
}

#[cfg(unix)]
#[test]
fn failed_lastal_fails_fast_without_retry_cleans_partial_output_and_hints_on_137_and_sigkill() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("bin");
    let cache_dir = dir.path().join("cache");
    let out_dir = dir.path().join("out");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();

    let a_pep = dir.path().join("A.pep");
    let b_pep = dir.path().join("B.pep");
    fs::write(&a_pep, ">A1\nMKT\n").unwrap();
    fs::write(&b_pep, ">B1\nMKT\n").unwrap();

    let calls_log = dir.path().join("lastal_calls.log");
    let calls_str = calls_log.to_str().unwrap();

    write_executable_script(
        &bin_dir,
        "lastdb",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastdb 1655\n'; exit 0; fi
printf 'version=1655\n' > "${2}.prj""#,
    );

    // 1) Simulated exit 137 (OOM) after emitting partial stdout & stderr:
    //    must fail fast (1 call, no -P 1 retry), surface stderr + --cpus hint, clean temp/output files.
    write_executable_script(
        &bin_dir,
        "lastal",
        &format!(
            r#"if [ "${{1:-}}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
printf 'call:%s\n' "$*" >> '{calls_str}'
printf 'A1\tB1\t99.0\t100\t1\t0\t1\t100\t1\t100\t1e-50\t200\n'
printf 'fatal: out of memory allocating matrix\n' >&2
exit 137"#
        ),
    );

    let cfg = AlignConfig {
        query_fasta: a_pep.clone(),
        subject_fasta: b_pep.clone(),
        mode: MoleculeMode::Protein,
        cpus: 4,
        compress: CompressMode::Auto,
        last_dir: Some(bin_dir.clone()),
        cache_dir: Some(cache_dir.clone()),
        provenance_path: Some(out_dir.join("prov.json")),
        output_base: out_dir.join("A.B.last"),
    };
    let err = run_last_align(&cfg).expect_err("exit 137 should fail");
    let msg = err.to_string();
    match &err {
        AlignError::CommandFailed {
            program: "lastal",
            exit_code: Some(137),
            stderr,
            hint: Some(hint),
            ..
        } => {
            assert!(stderr.contains("out of memory"), "stderr={stderr}");
            assert!(hint.contains("--cpus"), "hint={hint}");
        }
        other => panic!("expected CommandFailed(137) with hint, got: {other:?}"),
    }
    assert!(msg.contains("--cpus"), "Display should include hint: {msg}");

    // Exactly 1 invocation (no silent -P 1 retry!)
    assert_eq!(
        fs::read_to_string(&calls_log).unwrap().lines().count(),
        1,
        "must not silently retry lastal with -P 1"
    );

    // Zero output, provenance, or leftover temp files in out_dir
    let leftover: Vec<_> = fs::read_dir(&out_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        leftover.is_empty(),
        "expected no partial/temp/provenance files in out_dir, found: {leftover:?}"
    );

    // 2) Actual SIGKILL (signal 9) also produces OOM/--cpus hint and cleans up partial files.
    write_executable_script(
        &bin_dir,
        "lastal",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
printf 'partial line\n'
kill -9 $$"#,
    );
    let err_sig = run_last_align(&cfg).expect_err("SIGKILL should fail");
    match err_sig {
        AlignError::CommandFailed {
            program: "lastal",
            signal: Some(9),
            hint: Some(hint),
            ..
        } => {
            assert!(hint.contains("--cpus"), "hint={hint}");
        }
        other => panic!("expected CommandFailed(signal 9) with hint, got: {other:?}"),
    }
    assert!(
        fs::read_dir(&out_dir).unwrap().next().is_none(),
        "expected no leftover files after SIGKILL"
    );
}

#[cfg(unix)]
#[test]
fn lastal_streams_large_concurrent_stdout_and_stderr_without_pipe_deadlock() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    let a_pep = dir.path().join("A.pep");
    let b_pep = dir.path().join("B.pep");
    fs::write(&a_pep, ">A1\nMKT\n").unwrap();
    fs::write(&b_pep, ">B1\nMKT\n").unwrap();

    write_executable_script(
        &bin_dir,
        "lastdb",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastdb 1655\n'; exit 0; fi
printf 'version=1655\n' > "${2}.prj""#,
    );

    // Emit >128 KiB on stderr AND >128 KiB on stdout (larger than standard 64 KiB pipe buffer).
    write_executable_script(
        &bin_dir,
        "lastal",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
i=0
while [ "$i" -lt 2500 ]; do
  printf 'stderr-progress-line-0123456789abcdefghijklmnopqrstuvwxyz-%04d\n' "$i" >&2
  printf 'A1\tB1\t99.0\t100\t1\t0\t1\t100\t1\t100\t1e-50\t%d\n' "$i"
  i=$((i + 1))
done"#,
    );

    let cfg = AlignConfig {
        query_fasta: a_pep,
        subject_fasta: b_pep,
        mode: MoleculeMode::Protein,
        cpus: 1,
        compress: CompressMode::Auto,
        last_dir: Some(bin_dir),
        cache_dir: Some(cache_dir),
        provenance_path: None,
        output_base: dir.path().join("A.B.last"),
    };
    let out = run_last_align(&cfg).expect("concurrent stdout+stderr must not deadlock");
    let decoded = common::read_decoded(&out.last_path);
    assert_eq!(decoded.lines().count(), 2500);
}

#[test]
fn provenance_json_escapes_quotes_backslashes_and_control_chars() {
    use synten::align::AlignProvenance;

    let prov = AlignProvenance {
        synten_version: "0.1.0".to_string(),
        mode: MoleculeMode::Cds,
        query_fasta: PathBuf::from("dir \"q\"\\A.cds"),
        subject_fasta: PathBuf::from("dir\tB.cds"),
        target_blake3: "0".repeat(64),
        lastdb_path: PathBuf::from("/usr/bin/lastdb"),
        lastal_path: PathBuf::from("/usr/bin/lastal"),
        lastdb_version: "lastdb 1655".to_string(),
        lastal_version: "lastal 1655".to_string(),
        lastdb_args: vec!["db".to_string(), "dir\tB.cds".to_string()],
        lastal_args: vec!["-u".to_string(), "0".to_string()],
        cache_key: "f".repeat(64),
        cache_dir: PathBuf::from("/tmp/cache"),
        cache_hit: true,
        cpus: 8,
        output_path: PathBuf::from("A.B.last.zst"),
    };

    let json = prov.to_json();
    assert!(json.contains("\"query_fasta\": \"dir \\\"q\\\"\\\\A.cds\""));
    assert!(json.contains("\"subject_fasta\": \"dir\\tB.cds\""));
    assert!(json.contains("\"cache_hit\": true"));
    assert!(json.contains("\"cpus\": 8"));
}

#[cfg(unix)]
#[test]
fn cli_ortholog_live_protein_and_cds_match_saved_hit_golden_and_emit_provenance() {
    use std::process::Command;
    use synten::io::{CompressionCodec, detect_compression};

    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("mock_last");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    let log_file = dir.path().join("last.log");
    let golden = common::fixture_dir("cross_small");
    let payload_file = golden.join("A.B.last");
    install_mock_last(&bin_dir, "1655", &log_file, &payload_file);

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());
    fs::write(dir.path().join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("B.pep"), ">B1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("A.cds"), ">A1g01\nATGAAA\n").unwrap();
    fs::write(dir.path().join("B.cds"), ">B1g01\nATGAAA\n").unwrap();

    let expected_filtered = fs::read_to_string(golden.join("A.B.last.filtered")).unwrap();
    let expected_anchors = fs::read_to_string(golden.join("A.B.anchors")).unwrap();
    let expected_lifted = fs::read_to_string(golden.join("A.B.lifted.anchors")).unwrap();

    // 1) Live protein via `catalog ortholog` with --last-dir, --cache-dir, --cpus, --provenance
    let prot_out = dir.path().join("prot_out");
    let out_prot = common::synten_cmd(dir.path())
        .args([
            "catalog",
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--cpus",
            "2",
            "--last-dir",
        ])
        .arg(&bin_dir)
        .arg("--cache-dir")
        .arg(&cache_dir)
        .args(["--out-dir"])
        .arg(&prot_out)
        .args(["--provenance", "align.prov.json"])
        .output()
        .expect("run live protein ortholog");
    assert!(
        out_prot.status.success(),
        "live protein ortholog failed: {}",
        String::from_utf8_lossy(&out_prot.stderr)
    );

    let last_zst = prot_out.join("A.B.last.zst");
    assert!(last_zst.is_file(), "expected canonical A.B.last.zst");
    assert_eq!(
        detect_compression(&fs::read(&last_zst).unwrap()),
        CompressionCodec::Zstd
    );
    assert_eq!(
        common::read_decoded(&prot_out.join("A.B.last.filtered.zst")),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(prot_out.join("A.B.anchors")).unwrap(),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(prot_out.join("A.B.lifted.anchors")).unwrap(),
        expected_lifted
    );

    let stderr_prot = String::from_utf8_lossy(&out_prot.stderr);
    assert!(
        stderr_prot.contains("lastdb 1655")
            && stderr_prot.contains("lastal 1655")
            && stderr_prot.contains("cache=miss")
            && stderr_prot.contains("target_blake3="),
        "expected provenance summary on stderr, got: {stderr_prot}"
    );
    let prov_json = fs::read_to_string(prot_out.join("align.prov.json")).unwrap();
    assert!(prov_json.contains("\"mode\": \"protein\""));
    assert!(prov_json.contains("\"cache_hit\": false"));
    assert!(prov_json.contains("\"cpus\": 2"));

    // 2) Live CDS via flat `ortholog` discovering LAST via PATH (no --last-dir, no --provenance)
    let cds_out = dir.path().join("cds_out");
    let out_cds = Command::new(env!("CARGO_BIN_EXE_synten"))
        .env("PATH", &bin_dir)
        .current_dir(dir.path())
        .args(["ortholog", "A", "B", "--mode", "cds", "--cache_dir"])
        .arg(&cache_dir)
        .args(["--out-dir"])
        .arg(&cds_out)
        .output()
        .expect("run live cds ortholog via PATH");
    assert!(
        out_cds.status.success(),
        "live cds ortholog failed: {}",
        String::from_utf8_lossy(&out_cds.stderr)
    );
    assert_eq!(
        common::read_decoded(&cds_out.join("A.B.last.filtered.zst")),
        expected_filtered
    );
    assert_eq!(
        fs::read_to_string(cds_out.join("A.B.anchors")).unwrap(),
        expected_anchors
    );
    assert_eq!(
        fs::read_to_string(cds_out.join("A.B.lifted.anchors")).unwrap(),
        expected_lifted
    );
    assert!(
        !cds_out.join("align.prov.json").exists(),
        "must not write provenance sidecar unless --provenance is given"
    );

    // 3) Live self-comparison matches self_small golden
    let self_dir = TempDir::new().expect("self tempdir");
    let self_golden = common::fixture_dir("self_small");
    let self_log = self_dir.path().join("self.log");
    let self_bin = self_dir.path().join("bin");
    fs::create_dir_all(&self_bin).unwrap();
    install_mock_last(&self_bin, "1655", &self_log, &self_golden.join("S.S.last"));
    common::copy_fixture_files("self_small", &["S.bed"], self_dir.path());
    fs::write(self_dir.path().join("S.pep"), ">S1g01\nMKTLL\n").unwrap();

    let out_self = common::synten_cmd(self_dir.path())
        .args(["ortholog", "S", "S", "--mode", "protein", "--last_dir"])
        .arg(&self_bin)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run live self ortholog");
    assert!(
        out_self.status.success(),
        "live self ortholog failed: {}",
        String::from_utf8_lossy(&out_self.stderr)
    );
    assert_eq!(
        fs::read_to_string(self_dir.path().join("S.S.anchors")).unwrap(),
        fs::read_to_string(self_golden.join("S.S.anchors")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(self_dir.path().join("S.S.lifted.anchors")).unwrap(),
        fs::read_to_string(self_golden.join("S.S.lifted.anchors")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn cli_ortholog_mode_policy_force_align_errors_and_spaces_in_paths() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("last dir");
    let cache_dir = dir.path().join("cache dir");
    fs::create_dir_all(&bin_dir).unwrap();

    let golden = common::fixture_dir("cross_small");
    let log_file = dir.path().join("cli.log");
    install_mock_last(&bin_dir, "1655", &log_file, &golden.join("A.B.last"));

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());
    fs::write(dir.path().join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("B.pep"), ">B1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("A.cds"), ">A1g01\nATGAAA\n").unwrap();
    fs::write(dir.path().join("B.cds"), ">B1g01\nATGAAA\n").unwrap();

    // 1) Canonical missing --dbtype/--mode on live run -> exit 2 with actionable hint
    let out_missing_mode = common::synten_cmd(dir.path())
        .args(["catalog", "ortholog", "A", "B", "--last-dir"])
        .arg(&bin_dir)
        .output()
        .expect("run missing mode");
    assert_eq!(out_missing_mode.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out_missing_mode.stderr);
    assert!(
        stderr.contains("--dbtype") && stderr.contains("--jcvi-compat"),
        "expected actionable mode hint, got: {stderr}"
    );

    // 2) --cpus 0 -> exit 2
    let out_zero_cpus = common::synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--dbtype", "prot", "--cpus", "0"])
        .output()
        .expect("run cpus 0");
    assert_eq!(out_zero_cpus.status.code(), Some(2));

    // 3) --jcvi-compat without --dbtype/--mode defaults to nucl (.cds) and plain text output
    let compat_out = dir.path().join("compat out");
    let out_compat = common::synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--jcvi-compat", "--last-dir"])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .args(["--out-dir"])
        .arg(&compat_out)
        .output()
        .expect("run compat default nucl");
    assert!(
        out_compat.status.success(),
        "compat default nucl failed: {}",
        String::from_utf8_lossy(&out_compat.stderr)
    );
    assert!(
        compat_out.join("A.B.last").is_file(),
        "expected plain A.B.last under --jcvi-compat"
    );
    assert_eq!(
        fs::read_to_string(compat_out.join("A.B.anchors")).unwrap(),
        fs::read_to_string(golden.join("A.B.anchors")).unwrap()
    );

    // 4) --force-align bypasses existing stale A.B.last and regenerates fresh alignment
    let force_dir = TempDir::new().expect("force tempdir");
    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], force_dir.path());
    fs::write(force_dir.path().join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(force_dir.path().join("B.pep"), ">B1g01\nMKTLL\n").unwrap();
    // Write a stale/empty saved A.B.last that would produce 0 anchors if reused
    fs::write(force_dir.path().join("A.B.last"), "").unwrap();

    // Without --dbtype/--mode, --force-align exits 2 in canonical mode
    let out_force_no_mode = common::synten_cmd(force_dir.path())
        .args(["ortholog", "A", "B", "--force-align"])
        .output()
        .expect("run force-align without mode");
    assert_eq!(out_force_no_mode.status.code(), Some(2));

    // With --dbtype prot and --compress none, --force-align replaces stale A.B.last
    let out_force = common::synten_cmd(force_dir.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--compress",
            "none",
            "--last-dir",
        ])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run force-align");
    assert!(
        out_force.status.success(),
        "force-align failed: {}",
        String::from_utf8_lossy(&out_force.stderr)
    );
    assert_eq!(
        fs::read_to_string(force_dir.path().join("A.B.anchors")).unwrap(),
        fs::read_to_string(golden.join("A.B.anchors")).unwrap()
    );

    // 5) Missing binaries (PATH="", no --last-dir) with valid FASTAs -> exit 1 with actionable message
    let out_nobin = common::synten_cmd(dir.path())
        .args(["ortholog", "A", "B", "--dbtype", "prot"])
        .output()
        .expect("run missing binaries");
    assert_eq!(out_nobin.status.code(), Some(1));
    let stderr_nobin = String::from_utf8_lossy(&out_nobin.stderr);
    assert!(
        stderr_nobin.contains("lastdb") && stderr_nobin.contains("--last-dir"),
        "expected missing binary diagnostic, got: {stderr_nobin}"
    );

    // 6) End-to-end species prefixes & directories containing spaces
    let space_dir = TempDir::new().expect("space tempdir");
    let data_dir = space_dir.path().join("my genomes");
    let out_space = space_dir.path().join("my outputs");
    fs::create_dir_all(&data_dir).unwrap();
    fs::copy(golden.join("A.bed"), data_dir.join("sp A.bed")).unwrap();
    fs::copy(golden.join("B.bed"), data_dir.join("sp B.bed")).unwrap();
    fs::write(data_dir.join("sp A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(data_dir.join("sp B.pep"), ">B1g01\nMKTLL\n").unwrap();

    let out_sp = common::synten_cmd(space_dir.path())
        .args(["catalog", "ortholog"])
        .arg(data_dir.join("sp A"))
        .arg(data_dir.join("sp B"))
        .args(["--dbtype", "prot", "--last-dir"])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .args(["--out-dir"])
        .arg(&out_space)
        .output()
        .expect("run ortholog with spaces");
    assert!(
        out_sp.status.success(),
        "ortholog with spaces failed: {}",
        String::from_utf8_lossy(&out_sp.stderr)
    );
    assert!(out_space.join("sp A.sp B.last.zst").is_file());
    assert_eq!(
        fs::read_to_string(out_space.join("sp A.sp B.anchors")).unwrap(),
        fs::read_to_string(golden.join("A.B.anchors")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(out_space.join("sp A.sp B.lifted.anchors")).unwrap(),
        fs::read_to_string(golden.join("A.B.lifted.anchors")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn cli_force_align_exit_137_preserves_existing_last_and_last_dir_does_not_fallback_to_path() {
    use std::process::Command;

    let dir = TempDir::new().expect("tempdir");
    let good_bin = dir.path().join("good_bin");
    let empty_bin = dir.path().join("empty_bin");
    let bad_bin = dir.path().join("bad_bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&good_bin).unwrap();
    fs::create_dir_all(&empty_bin).unwrap();
    fs::create_dir_all(&bad_bin).unwrap();

    let golden = common::fixture_dir("cross_small");
    let log_file = dir.path().join("log.txt");
    install_mock_last(&good_bin, "1655", &log_file, &golden.join("A.B.last"));

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());
    fs::write(dir.path().join("A.pep"), ">A1\nMKT\n").unwrap();
    fs::write(dir.path().join("B.pep"), ">B1\nMKT\n").unwrap();

    // 1) Explicit --last-dir pointing at empty dir must NOT silently fall back to valid LAST on PATH.
    let out_no_fallback = Command::new(env!("CARGO_BIN_EXE_synten"))
        .env("PATH", &good_bin)
        .current_dir(dir.path())
        .args(["ortholog", "A", "B", "--dbtype", "prot", "--last-dir"])
        .arg(&empty_bin)
        .output()
        .expect("run --last-dir no fallback");
    assert_eq!(out_no_fallback.status.code(), Some(1));
    let stderr_nf = String::from_utf8_lossy(&out_no_fallback.stderr);
    assert!(
        stderr_nf.contains("--last-dir"),
        "expected --last-dir diagnostic, got: {stderr_nf}"
    );

    // 2) Failed --force-align (exit 137) preserves pre-existing A.B.last and cleans temp files.
    let sentinel = "SENTINEL_EXISTING_LAST\n";
    fs::write(dir.path().join("A.B.last"), sentinel).unwrap();
    write_executable_script(
        &bad_bin,
        "lastdb",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastdb 1655\n'; exit 0; fi
printf 'version=1655\n' > "${2}.prj""#,
    );
    write_executable_script(
        &bad_bin,
        "lastal",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
printf 'partial-out\n'
printf 'OOM killed\n' >&2
exit 137"#,
    );

    let out_137 = common::synten_cmd(dir.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--compress",
            "none",
            "--last-dir",
        ])
        .arg(&bad_bin)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run force-align 137");
    assert_eq!(out_137.status.code(), Some(1));
    let stderr_137 = String::from_utf8_lossy(&out_137.stderr);
    assert!(
        stderr_137.contains("OOM killed") && stderr_137.contains("--cpus"),
        "expected child stderr + --cpus hint, got: {stderr_137}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.last")).unwrap(),
        sentinel,
        "failed --force-align must not truncate pre-existing A.B.last"
    );
    let tmp_files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".synten-"))
        .collect();
    assert!(
        tmp_files.is_empty(),
        "expected no leftover temp files: {tmp_files:?}"
    );

    // 3) lastdb exiting 0 without producing db.prj -> IncompleteIndex + staging cleanup.
    let incomplete_bin = dir.path().join("incomplete_bin");
    let incomplete_cache = dir.path().join("incomplete_cache");
    fs::create_dir_all(&incomplete_bin).unwrap();
    write_executable_script(
        &incomplete_bin,
        "lastdb",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastdb 1655\n'; exit 0; fi
exit 0"#,
    );
    write_executable_script(
        &incomplete_bin,
        "lastal",
        r#"if [ "${1:-}" = "--version" ]; then printf 'lastal 1655\n'; exit 0; fi
exit 0"#,
    );
    let cfg = AlignConfig {
        query_fasta: dir.path().join("A.pep"),
        subject_fasta: dir.path().join("B.pep"),
        mode: MoleculeMode::Protein,
        cpus: 1,
        compress: CompressMode::None,
        last_dir: Some(incomplete_bin),
        cache_dir: Some(incomplete_cache.clone()),
        provenance_path: None,
        output_base: dir.path().join("incomplete.last"),
    };
    let err = run_last_align(&cfg).expect_err("missing db.prj must fail");
    assert!(
        matches!(err, AlignError::IncompleteIndex { .. }),
        "expected IncompleteIndex, got: {err:?}"
    );
    assert!(
        fs::read_dir(&incomplete_cache).unwrap().next().is_none(),
        "expected empty cache dir after IncompleteIndex"
    );
}

#[cfg(unix)]
#[test]
fn cli_ortholog_validates_beds_and_symlinked_self_quota_before_invoking_last() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("sentinel_bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    let invoked_log = dir.path().join("last_invoked.log");
    let golden = common::fixture_dir("cross_small");
    install_mock_last(&bin_dir, "1655", &invoked_log, &golden.join("A.B.last"));

    // 1) Missing BED file must fail BEFORE invoking lastdb/lastal.
    let miss_dir = dir.path().join("missing_bed");
    fs::create_dir_all(&miss_dir).unwrap();
    fs::write(miss_dir.join("A.pep"), ">A1\nMKT\n").unwrap();
    fs::write(miss_dir.join("B.pep"), ">B1\nMKT\n").unwrap();
    common::copy_fixture_files("cross_small", &["B.bed"], &miss_dir);

    let out_miss = common::synten_cmd(&miss_dir)
        .args(["ortholog", "A", "B", "--dbtype", "prot", "--last-dir"])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run missing bed");
    assert_eq!(out_miss.status.code(), Some(1));
    assert!(
        !invoked_log.exists(),
        "missing BED must fail before invoking lastdb/lastal"
    );

    // 2) Symlinked self-comparison (A.bed & B.bed -> S.bed) with asymmetric --quota 1:2
    //    must exit 2 BEFORE invoking lastdb/lastal.
    let sym_dir = dir.path().join("symlink_self");
    fs::create_dir_all(&sym_dir).unwrap();
    common::copy_fixture_files("self_small", &["S.bed"], &sym_dir);
    symlink(sym_dir.join("S.bed"), sym_dir.join("A.bed")).unwrap();
    symlink(sym_dir.join("S.bed"), sym_dir.join("B.bed")).unwrap();
    fs::write(sym_dir.join("A.pep"), ">S1\nMKT\n").unwrap();
    fs::write(sym_dir.join("B.pep"), ">S1\nMKT\n").unwrap();

    let out_sym = common::synten_cmd(&sym_dir)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--quota",
            "1:2",
            "--last-dir",
        ])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run symlinked self asymmetric quota");
    assert_eq!(
        out_sym.status.code(),
        Some(2),
        "symlinked self-comparison with --quota 1:2 must exit 2, stderr: {}",
        String::from_utf8_lossy(&out_sym.stderr)
    );
    assert!(
        !invoked_log.exists(),
        "asymmetric self-quota on symlinked BEDs must fail before invoking lastdb/lastal"
    );
}

#[cfg(unix)]
#[test]
fn cli_force_align_removes_stale_sibling_last_file_across_codec_switch() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("mock_bin");
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&bin_dir).unwrap();

    let log_file = dir.path().join("last.log");
    let golden = common::fixture_dir("cross_small");
    install_mock_last(&bin_dir, "1655", &log_file, &golden.join("A.B.last"));

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], dir.path());
    fs::write(dir.path().join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("B.pep"), ">B1g01\nMKTLL\n").unwrap();

    // Seed a stale empty plain A.B.last alongside a stale empty A.B.last.gz.
    let stale_plain = dir.path().join("A.B.last");
    let stale_gz = dir.path().join("A.B.last.gz");
    fs::write(&stale_plain, "").unwrap();
    fs::write(&stale_gz, "").unwrap();

    // Canonical --force-align writes A.B.last.zst and removes stale sibling plain/.gz files.
    let out_force = common::synten_cmd(dir.path())
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--last-dir",
        ])
        .arg(&bin_dir)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .output()
        .expect("run force-align auto zst");
    assert!(
        out_force.status.success(),
        "force-align failed: {}",
        String::from_utf8_lossy(&out_force.stderr)
    );
    assert!(dir.path().join("A.B.last.zst").is_file());
    assert!(
        !stale_plain.exists(),
        "stale plain A.B.last must be removed after --force-align writes A.B.last.zst"
    );
    assert!(
        !stale_gz.exists(),
        "stale A.B.last.gz must be removed after --force-align writes A.B.last.zst"
    );

    // Subsequent offline run (PATH="", no --force-align) picks up A.B.last.zst and matches golden.
    let out_offline = common::synten_cmd(dir.path())
        .args(["ortholog", "A", "B"])
        .output()
        .expect("run subsequent offline ortholog");
    assert!(
        out_offline.status.success(),
        "subsequent offline run failed: {}",
        String::from_utf8_lossy(&out_offline.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("A.B.anchors")).unwrap(),
        fs::read_to_string(golden.join("A.B.anchors")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn cli_ortholog_guards_leading_dash_relative_paths_for_lastdb_and_lastal() {
    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("mock_bin");
    fs::create_dir_all(&bin_dir).unwrap();

    let log_file = dir.path().join("dash_args.log");
    let golden = common::fixture_dir("cross_small");
    let payload_file = golden.join("A.B.last");

    // Strict mock lastdb/lastal that simulates getopt rejecting any positional arg starting with '-'.
    let lastdb_body = format!(
        r#"if [ "${{1:-}}" = "--version" ]; then
  printf 'lastdb 1655\n'
  exit 0
fi
printf 'lastdb:' >> '{log}'
for a in "$@"; do printf ' [%s]' "$a" >> '{log}'; done
printf '\n' >> '{log}'
if [ "$1" = "-p" ]; then
  prefix="$2"
  fasta="$3"
else
  prefix="$1"
  fasta="$2"
fi
case "$prefix" in -*) printf 'getopt rejected prefix %s\n' "$prefix" >&2; exit 99 ;; esac
case "$fasta" in -*) printf 'getopt rejected fasta %s\n' "$fasta" >&2; exit 99 ;; esac
[ -f "$fasta" ] || {{ printf 'missing fasta %s\n' "$fasta" >&2; exit 2; }}
printf 'version=1655\n' > "${{prefix}}.prj"
"#,
        log = log_file.to_str().unwrap()
    );
    let lastal_body = format!(
        r#"if [ "${{1:-}}" = "--version" ]; then
  printf 'lastal 1655\n'
  exit 0
fi
printf 'lastal:' >> '{log}'
for a in "$@"; do printf ' [%s]' "$a" >> '{log}'; done
printf '\n' >> '{log}'
prefix="$8"
query="$9"
case "$prefix" in -*) printf 'getopt rejected db %s\n' "$prefix" >&2; exit 99 ;; esac
case "$query" in -*) printf 'getopt rejected query %s\n' "$query" >&2; exit 99 ;; esac
[ -f "${{prefix}}.prj" ] || {{ printf 'missing index %s.prj\n' "$prefix" >&2; exit 3; }}
[ -f "$query" ] || {{ printf 'missing query %s\n' "$query" >&2; exit 4; }}
while IFS= read -r line || [ -n "$line" ]; do
  printf '%s\n' "$line"
done < '{payload}'
"#,
        log = log_file.to_str().unwrap(),
        payload = payload_file.to_str().unwrap()
    );
    write_executable_script(&bin_dir, "lastdb", &lastdb_body);
    write_executable_script(&bin_dir, "lastal", &lastal_body);

    fs::copy(golden.join("A.bed"), dir.path().join("-spA.bed")).unwrap();
    fs::copy(golden.join("B.bed"), dir.path().join("-spB.bed")).unwrap();
    fs::write(dir.path().join("-spA.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(dir.path().join("-spB.pep"), ">B1g01\nMKTLL\n").unwrap();

    let prov_path = dir.path().join("prov.json");
    let out = common::synten_cmd(dir.path())
        .args([
            "ortholog",
            "--dbtype",
            "prot",
            "--compress",
            "none",
            "--last-dir",
        ])
        .arg(&bin_dir)
        .args(["--cache-dir=-cache", "--provenance"])
        .arg(&prov_path)
        .args(["--", "-spA", "-spB"])
        .output()
        .expect("run ortholog with leading-dash relative paths");
    assert!(
        out.status.success(),
        "leading-dash relative paths failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let log = fs::read_to_string(&log_file).expect("read mock log");
    let lastdb_line = log
        .lines()
        .find(|l| l.starts_with("lastdb:"))
        .expect("lastdb log line");
    let lastal_line = log
        .lines()
        .find(|l| l.starts_with("lastal:"))
        .expect("lastal log line");
    assert!(
        lastdb_line.contains("[./-cache/") && lastdb_line.contains("[./-spB.pep]"),
        "expected ./-prefixed paths in lastdb args, got: {lastdb_line}"
    );
    assert!(
        lastal_line.contains("[./-cache/") && lastal_line.contains("[./-spA.pep]"),
        "expected ./-prefixed paths in lastal args, got: {lastal_line}"
    );

    let prov = fs::read_to_string(&prov_path).expect("read provenance json");
    assert!(
        prov.contains("\"./-spB.pep\"") && prov.contains("\"./-spA.pep\""),
        "provenance should record ./-prefixed invoked args, got:\n{prov}"
    );
}

#[cfg(unix)]
#[test]
fn unix_temp_cache_fallback_is_per_user_0700_and_rejects_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    let dir = TempDir::new().expect("tempdir");
    let bin_dir = dir.path().join("mock_bin");
    let work_dir = dir.path().join("work");
    let tmp_root = dir.path().join("tmpdir");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&work_dir).unwrap();
    fs::create_dir_all(&tmp_root).unwrap();

    let log_file = dir.path().join("last.log");
    let golden = common::fixture_dir("cross_small");
    install_mock_last(&bin_dir, "1655", &log_file, &golden.join("A.B.last"));

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], &work_dir);
    let a_pep = work_dir.join("A.pep");
    let b_pep = work_dir.join("B.pep");
    fs::write(&a_pep, ">A1g01\nMKTLL\n").unwrap();
    fs::write(&b_pep, ">B1g01\nMKTLL\n").unwrap();

    // 1) With XDG_CACHE_HOME and HOME unset, default_cache_dir() creates a user-scoped 0700 dir
    //    under TMPDIR (never bare <TMPDIR>/synten-last-index).
    let prov_path = work_dir.join("prov.json");
    let out = Command::new(env!("CARGO_BIN_EXE_synten"))
        .current_dir(&work_dir)
        .env("PATH", "")
        .env("TMPDIR", &tmp_root)
        .env_remove("XDG_CACHE_HOME")
        .env_remove("HOME")
        .args(["ortholog", "A", "B", "--dbtype", "prot", "--last-dir"])
        .arg(&bin_dir)
        .args(["--provenance"])
        .arg(&prov_path)
        .output()
        .expect("run ortholog with unset XDG_CACHE_HOME/HOME");
    assert!(
        out.status.success(),
        "ortholog with unset XDG_CACHE_HOME/HOME failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !tmp_root.join("synten-last-index").exists(),
        "must not create bare shared synten-last-index directory"
    );
    let scoped_dirs: Vec<PathBuf> = fs::read_dir(&tmp_root)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("synten-last-index-") && n.len() > 18)
        })
        .collect();
    assert_eq!(
        scoped_dirs.len(),
        1,
        "expected exactly one user-scoped cache dir in TMPDIR, found: {scoped_dirs:?}"
    );
    let mode = fs::metadata(&scoped_dirs[0]).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o700,
        "created cache dir should have 0700 permissions, got {mode:o}"
    );

    // 2) Symlink cache_dir inside env::temp_dir() is rejected rather than trusted as a cache hit.
    let target_hash = hash_file_blake3(&b_pep).unwrap();
    let cache_key =
        compute_index_cache_key(&target_hash, MoleculeMode::Protein, "lastdb 1655", &["-p"]);

    let attacker_root = dir.path().join("attacker_cache");
    fs::create_dir_all(attacker_root.join(&cache_key)).unwrap();
    fs::write(
        attacker_root.join(&cache_key).join("db.prj"),
        "poisoned=1\n",
    )
    .unwrap();
    let symlink_cache = dir.path().join("symlink_cache");
    symlink(&attacker_root, &symlink_cache).unwrap();

    let cfg_sym_cache = AlignConfig {
        query_fasta: a_pep.clone(),
        subject_fasta: b_pep.clone(),
        mode: MoleculeMode::Protein,
        cpus: 1,
        compress: CompressMode::None,
        last_dir: Some(bin_dir.clone()),
        cache_dir: Some(symlink_cache),
        provenance_path: None,
        output_base: dir.path().join("sym_cache.last"),
    };
    let err_sym_cache =
        run_last_align(&cfg_sym_cache).expect_err("symlink cache_dir in temp dir must be rejected");
    match err_sym_cache {
        AlignError::Fs { source, .. } => {
            assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
        }
        other => panic!("expected AlignError::Fs PermissionDenied, got: {other:?}"),
    }

    // 3) Symlink entry_dir inside a real cache_dir under temp dir is rejected (no poisoned hit).
    let real_cache = dir.path().join("real_cache");
    fs::create_dir_all(&real_cache).unwrap();
    let attacker_entry = dir.path().join("attacker_entry");
    fs::create_dir_all(&attacker_entry).unwrap();
    fs::write(attacker_entry.join("db.prj"), "poisoned=1\n").unwrap();
    symlink(&attacker_entry, real_cache.join(&cache_key)).unwrap();

    let cfg_sym_entry = AlignConfig {
        query_fasta: a_pep,
        subject_fasta: b_pep,
        mode: MoleculeMode::Protein,
        cpus: 1,
        compress: CompressMode::None,
        last_dir: Some(bin_dir),
        cache_dir: Some(real_cache),
        provenance_path: None,
        output_base: dir.path().join("sym_entry.last"),
    };
    let err_sym_entry =
        run_last_align(&cfg_sym_entry).expect_err("symlink entry_dir must be rejected");
    match err_sym_entry {
        AlignError::Fs { source, .. } => {
            assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
        }
        other => panic!("expected AlignError::Fs PermissionDenied, got: {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn cli_last_discovery_env_var_and_precedence() {
    use std::process::Command;

    let dir = TempDir::new().expect("tempdir");
    let env_bin = dir.path().join("env_bin");
    let cli_bin = dir.path().join("cli_bin");
    let path_bin = dir.path().join("path_bin");
    let empty_bin = dir.path().join("empty_bin");
    let cache_dir = dir.path().join("cache");
    let work_dir = dir.path().join("work");
    for d in [&env_bin, &cli_bin, &path_bin, &empty_bin, &work_dir] {
        fs::create_dir_all(d).unwrap();
    }

    let golden = common::fixture_dir("cross_small");
    let env_log = dir.path().join("env.log");
    let cli_log = dir.path().join("cli.log");
    let path_log = dir.path().join("path.log");
    install_mock_last(&env_bin, "1655-env", &env_log, &golden.join("A.B.last"));
    install_mock_last(&cli_bin, "1655-cli", &cli_log, &golden.join("A.B.last"));
    install_mock_last(&path_bin, "1655-path", &path_log, &golden.join("A.B.last"));

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], &work_dir);
    fs::write(work_dir.join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(work_dir.join("B.pep"), ">B1g01\nMKTLL\n").unwrap();

    // 1) SYNTEN_LAST_DIR discovers LAST even with PATH="".
    let prov_env = dir.path().join("prov_env.json");
    let out_env = Command::new(env!("CARGO_BIN_EXE_synten"))
        .current_dir(&work_dir)
        .env("PATH", "")
        .env("SYNTEN_LAST_DIR", &env_bin)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_env)
        .output()
        .expect("run ortholog with SYNTEN_LAST_DIR");
    assert!(
        out_env.status.success(),
        "SYNTEN_LAST_DIR run failed: {}",
        String::from_utf8_lossy(&out_env.stderr)
    );
    let prov_env_json = fs::read_to_string(&prov_env).unwrap();
    assert!(
        prov_env_json.contains("\"lastdb_version\": \"lastdb 1655-env\""),
        "expected env_bin lastdb in provenance:\n{prov_env_json}"
    );
    assert!(env_log.is_file(), "expected env_bin to be invoked");

    // 2) Explicit --last-dir overrides SYNTEN_LAST_DIR (even when SYNTEN_LAST_DIR is invalid).
    let prov_cli = dir.path().join("prov_cli.json");
    let out_cli = Command::new(env!("CARGO_BIN_EXE_synten"))
        .current_dir(&work_dir)
        .env("PATH", &path_bin)
        .env("SYNTEN_LAST_DIR", &empty_bin)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--last-dir",
        ])
        .arg(&cli_bin)
        .args(["--cache-dir"])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_cli)
        .output()
        .expect("run ortholog with --last-dir overriding SYNTEN_LAST_DIR");
    assert!(
        out_cli.status.success(),
        "--last-dir override failed: {}",
        String::from_utf8_lossy(&out_cli.stderr)
    );
    let prov_cli_json = fs::read_to_string(&prov_cli).unwrap();
    assert!(
        prov_cli_json.contains("\"lastdb_version\": \"lastdb 1655-cli\""),
        "expected cli_bin lastdb in provenance:\n{prov_cli_json}"
    );
    assert!(cli_log.is_file(), "expected cli_bin to be invoked");

    // 3) Invalid SYNTEN_LAST_DIR fails fast WITHOUT falling back to valid LAST on PATH.
    let out_invalid_env = Command::new(env!("CARGO_BIN_EXE_synten"))
        .current_dir(&work_dir)
        .env("PATH", &path_bin)
        .env("SYNTEN_LAST_DIR", &empty_bin)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .expect("run ortholog with invalid SYNTEN_LAST_DIR");
    assert_eq!(
        out_invalid_env.status.code(),
        Some(1),
        "invalid SYNTEN_LAST_DIR must fail without PATH fallback, stderr: {}",
        String::from_utf8_lossy(&out_invalid_env.stderr)
    );
    let stderr_invalid = String::from_utf8_lossy(&out_invalid_env.stderr);
    assert!(
        stderr_invalid.contains("SYNTEN_LAST_DIR"),
        "expected SYNTEN_LAST_DIR diagnostic, got: {stderr_invalid}"
    );
    assert!(
        !path_log.exists(),
        "invalid SYNTEN_LAST_DIR must not fall back to PATH"
    );

    // 4) Empty SYNTEN_LAST_DIR="" is treated as unset and falls through to PATH.
    let prov_empty_env = dir.path().join("prov_empty_env.json");
    let out_empty_env = Command::new(env!("CARGO_BIN_EXE_synten"))
        .current_dir(&work_dir)
        .env("PATH", &path_bin)
        .env("SYNTEN_LAST_DIR", "")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_empty_env)
        .output()
        .expect("run ortholog with empty SYNTEN_LAST_DIR");
    assert!(
        out_empty_env.status.success(),
        "empty SYNTEN_LAST_DIR should fall through to PATH: {}",
        String::from_utf8_lossy(&out_empty_env.stderr)
    );
    let prov_path_json = fs::read_to_string(&prov_empty_env).unwrap();
    assert!(
        prov_path_json.contains("\"lastdb_version\": \"lastdb 1655-path\""),
        "expected path_bin lastdb in provenance:\n{prov_path_json}"
    );
    assert!(path_log.is_file(), "expected path_bin to be invoked");
}

#[cfg(unix)]
#[test]
fn cli_last_discovery_sibling_of_exe_and_partial_fallthrough() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    let dir = TempDir::new().expect("tempdir");
    let bundle_dir = dir.path().join("bundle_bin");
    let link_dir = dir.path().join("link_bin");
    let env_bin = dir.path().join("env_bin");
    let empty_env_bin = dir.path().join("empty_env_bin");
    let partial_dir = dir.path().join("partial_bin");
    let nonexec_dir = dir.path().join("nonexec_bin");
    let alone_dir = dir.path().join("alone_bin");
    let path_bin = dir.path().join("path_bin");
    let cache_dir = dir.path().join("cache");
    let work_dir = dir.path().join("work");
    for d in [
        &bundle_dir,
        &link_dir,
        &env_bin,
        &empty_env_bin,
        &partial_dir,
        &nonexec_dir,
        &alone_dir,
        &path_bin,
        &work_dir,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let golden = common::fixture_dir("cross_small");
    let bundle_log = dir.path().join("bundle.log");
    let env_log = dir.path().join("env.log");
    let path_log = dir.path().join("path.log");
    install_mock_last(
        &bundle_dir,
        "1655-bundle",
        &bundle_log,
        &golden.join("A.B.last"),
    );
    install_mock_last(&env_bin, "1655-env", &env_log, &golden.join("A.B.last"));
    install_mock_last(&path_bin, "1655-path", &path_log, &golden.join("A.B.last"));

    let src_exe = Path::new(env!("CARGO_BIN_EXE_synten"));
    let copy_exe_into = |target_dir: &Path| -> PathBuf {
        let dst = target_dir.join("synten");
        fs::copy(src_exe, &dst).expect("copy synten binary");
        let mut perms = fs::metadata(&dst).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&dst, perms).unwrap();
        dst
    };

    let bundle_exe = copy_exe_into(&bundle_dir);
    let symlink_exe = link_dir.join("synten");
    symlink(&bundle_exe, &symlink_exe).expect("symlink to bundled synten");

    common::copy_fixture_files("cross_small", &["A.bed", "B.bed"], &work_dir);
    fs::write(work_dir.join("A.pep"), ">A1g01\nMKTLL\n").unwrap();
    fs::write(work_dir.join("B.pep"), ">B1g01\nMKTLL\n").unwrap();

    // 1) Sibling discovery: both lastdb & lastal exist beside copied synten -> works with PATH="".
    let prov_bundle = dir.path().join("prov_bundle.json");
    let out_bundle = Command::new(&bundle_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_bundle)
        .output()
        .expect("run bundled synten");
    assert!(
        out_bundle.status.success(),
        "sibling discovery failed: {}",
        String::from_utf8_lossy(&out_bundle.stderr)
    );
    let prov_bundle_json = fs::read_to_string(&prov_bundle).unwrap();
    assert!(
        prov_bundle_json.contains("\"lastdb_version\": \"lastdb 1655-bundle\""),
        "expected bundled lastdb in provenance:\n{prov_bundle_json}"
    );
    assert!(
        prov_bundle_json.contains("\"lastal_version\": \"lastal 1655-bundle\""),
        "expected bundled lastal in provenance:\n{prov_bundle_json}"
    );

    // 2) Symlink pointing at bundled synten still discovers sibling lastdb/lastal with PATH="".
    let prov_symlink = dir.path().join("prov_symlink.json");
    let out_symlink = Command::new(&symlink_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_symlink)
        .output()
        .expect("run symlinked bundled synten");
    assert!(
        out_symlink.status.success(),
        "symlink sibling discovery failed: {}",
        String::from_utf8_lossy(&out_symlink.stderr)
    );
    let prov_symlink_json = fs::read_to_string(&prov_symlink).unwrap();
    assert!(
        prov_symlink_json.contains("\"lastdb_version\": \"lastdb 1655-bundle\""),
        "expected bundled lastdb via symlink:\n{prov_symlink_json}"
    );

    // 3) SYNTEN_LAST_DIR overrides sibling-of-exe (valid overrides; invalid fails fast without sibling fallback).
    let prov_env_override = dir.path().join("prov_env_override.json");
    let out_env_override = Command::new(&bundle_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env("SYNTEN_LAST_DIR", &env_bin)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_env_override)
        .output()
        .expect("run bundled synten with SYNTEN_LAST_DIR override");
    assert!(
        out_env_override.status.success(),
        "SYNTEN_LAST_DIR override over sibling failed: {}",
        String::from_utf8_lossy(&out_env_override.stderr)
    );
    assert!(
        fs::read_to_string(&prov_env_override)
            .unwrap()
            .contains("\"lastdb_version\": \"lastdb 1655-env\""),
        "SYNTEN_LAST_DIR must take precedence over sibling-of-exe"
    );

    let out_invalid_env_no_sibling = Command::new(&bundle_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env("SYNTEN_LAST_DIR", &empty_env_bin)
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .expect("run bundled synten with invalid SYNTEN_LAST_DIR");
    assert_eq!(
        out_invalid_env_no_sibling.status.code(),
        Some(1),
        "invalid SYNTEN_LAST_DIR must fail fast without falling back to sibling-of-exe"
    );
    assert!(
        String::from_utf8_lossy(&out_invalid_env_no_sibling.stderr).contains("SYNTEN_LAST_DIR"),
        "expected SYNTEN_LAST_DIR error"
    );

    // 4) Partial sibling dir (only lastdb, missing lastal) falls through to PATH.
    let partial_exe = copy_exe_into(&partial_dir);
    write_executable_script(&partial_dir, "lastdb", "printf 'lastdb 1655-partial\\n'");
    let out_partial_empty_path = Command::new(&partial_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .expect("run partial sibling synten with PATH=''");
    assert_eq!(
        out_partial_empty_path.status.code(),
        Some(1),
        "partial sibling with PATH='' must fail cleanly"
    );
    assert!(
        String::from_utf8_lossy(&out_partial_empty_path.stderr).contains("searched PATH"),
        "partial sibling should fall through to PATH, got: {}",
        String::from_utf8_lossy(&out_partial_empty_path.stderr)
    );

    let prov_partial_path = dir.path().join("prov_partial_path.json");
    let out_partial_with_path = Command::new(&partial_exe)
        .current_dir(&work_dir)
        .env("PATH", &path_bin)
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .args(["--provenance"])
        .arg(&prov_partial_path)
        .output()
        .expect("run partial sibling synten with PATH");
    assert!(
        out_partial_with_path.status.success(),
        "partial sibling with valid PATH should succeed: {}",
        String::from_utf8_lossy(&out_partial_with_path.stderr)
    );
    let prov_partial_json = fs::read_to_string(&prov_partial_path).unwrap();
    assert!(
        prov_partial_json.contains("\"lastdb_version\": \"lastdb 1655-path\"")
            && prov_partial_json.contains("\"lastal_version\": \"lastal 1655-path\""),
        "partial sibling must fall through completely to PATH (not mix sibling+PATH):\n{prov_partial_json}"
    );

    // 5) Non-executable sibling (lastal 0644) falls through to PATH and fails under PATH="".
    let nonexec_exe = copy_exe_into(&nonexec_dir);
    write_executable_script(&nonexec_dir, "lastdb", "printf 'lastdb 1655-nonexec\\n'");
    let nonexec_lastal =
        write_executable_script(&nonexec_dir, "lastal", "printf 'lastal 1655-nonexec\\n'");
    {
        let mut perms = fs::metadata(&nonexec_lastal).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&nonexec_lastal, perms).unwrap();
    }
    let out_nonexec = Command::new(&nonexec_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .expect("run non-executable sibling synten with PATH=''");
    assert_eq!(out_nonexec.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out_nonexec.stderr).contains("searched PATH"),
        "non-executable sibling should fall through to PATH, got: {}",
        String::from_utf8_lossy(&out_nonexec.stderr)
    );

    // 6) Standalone exe with neither lastdb nor lastal beside it falls through to PATH and fails under PATH="".
    let alone_exe = copy_exe_into(&alone_dir);
    let out_alone = Command::new(&alone_exe)
        .current_dir(&work_dir)
        .env("PATH", "")
        .env_remove("SYNTEN_LAST_DIR")
        .args([
            "ortholog",
            "A",
            "B",
            "--dbtype",
            "prot",
            "--force-align",
            "--cache-dir",
        ])
        .arg(&cache_dir)
        .output()
        .expect("run standalone synten with PATH=''");
    assert_eq!(out_alone.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out_alone.stderr).contains("searched PATH"),
        "standalone exe should fall through to PATH, got: {}",
        String::from_utf8_lossy(&out_alone.stderr)
    );
}
