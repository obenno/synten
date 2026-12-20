#![allow(dead_code)]

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use synten::io::{BedIndex, BedParseOptions, BlastTabReader, open_reader};

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

pub fn fixture_dir(rel: &str) -> PathBuf {
    fixtures_dir().join(rel)
}

pub fn copy_fixture_files(rel_dir: &str, files: &[&str], dst: &Path) {
    let src_dir = fixture_dir(rel_dir);
    for file in files {
        fs::copy(src_dir.join(file), dst.join(file))
            .unwrap_or_else(|e| panic!("copy {rel_dir}/{file} failed: {e}"));
    }
}

pub fn read_decoded(path: &Path) -> String {
    let mut reader = open_reader(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut out = String::new();
    reader.read_to_string(&mut out).expect("decode text");
    out
}

pub fn bed_from_lines(lines: &[&str]) -> BedIndex {
    let text = lines.join("\n") + "\n";
    BedIndex::from_reader(
        Cursor::new(text.into_bytes()),
        "test.bed",
        BedParseOptions::default(),
    )
    .expect("valid test BED")
}

pub fn blast_reader(rows: &[(&str, &str, f64)]) -> BlastTabReader<Cursor<Vec<u8>>> {
    let mut text = String::new();
    for (q, s, score) in rows {
        text.push_str(&format!(
            "{q}\t{s}\t95.00\t200\t10\t0\t1\t200\t1\t200\t1e-50\t{score}\n"
        ));
    }
    BlastTabReader::new(Cursor::new(text.into_bytes()), "test.filtered")
}

pub fn blast_reader_detailed(
    rows: &[(&str, &str, f64, f64, f64)],
) -> BlastTabReader<Cursor<Vec<u8>>> {
    let mut text = String::new();
    for (q, s, pctid, evalue, score) in rows {
        text.push_str(&format!(
            "{q}\t{s}\t{pctid:.2}\t200\t10\t0\t1\t200\t1\t200\t{evalue:e}\t{score}\n"
        ));
    }
    BlastTabReader::new(Cursor::new(text.into_bytes()), "test.last")
}

pub fn synten_cmd(cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_synten"));
    // Offline guarantee: zero external binaries (no LAST, no Python) on PATH.
    cmd.env("PATH", "").current_dir(cwd);
    cmd
}
