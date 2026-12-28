---
title: Troubleshooting
description: Diagnose and fix common synten issues including zero anchors, BED duplicate IDs, missing molecule mode, LAST OOM exits, and npm optional packages.
---

Use this guide to diagnose the most common errors when running live LAST alignments, offline saved-hit workflows, or migrating scripts from Python JCVI.

## Zero synteny anchors found

**Symptom:** `synten` logs a zero-anchor warning and writes an empty `.anchors` file (canonical exit `0`), or exits non-zero under `--jcvi-compat` with a zero-anchor error.

Check these four root causes in order:

1. **Gene ID mismatch between `.bed` column 4 and FASTA / `.last`:**
   Inspect the first lines of both files and confirm they share identical identifiers:

   ```bash
   head -n 5 A.bed
   grep '^>' A.pep | head -n 5
   ```

2. **Transcript suffix stripping (`--no_strip_names`):**
   By default (matching JCVI), `synten` strips `|...` and single-character `.N` suffixes (turning `AT1G01010.1` into `AT1G01010`). If your `.bed` column 4 keeps `.1`/`.2` suffixes, stripped alignment IDs will not match the BED index. Re-run with `--no_strip_names`.

3. **Wrong molecule mode (`--dbtype prot` vs `nucl`):**
   Using `--dbtype nucl` on amino-acid sequences (or `--dbtype prot` on CDS nucleotides) yields poor or empty alignments. Verify `.pep` uses `--dbtype prot` (or `--mode protein`) and `.cds` uses `--dbtype nucl` (or `--mode cds`).

4. **Overly strict filtering thresholds on divergent genomes:**
   High divergence or fragmented assemblies may fail `--cscore 0.99` or large `-n`/`--min_size` cutoffs. Reset to defaults (`--cscore 0.7 -n 4 --dist 20`) and inspect `.last.filtered` row counts first.

## Duplicate gene IDs in BED files

**Symptom:** `synten` exits with code `1` reporting a duplicate gene identifier with the exact `.bed` file path and 1-based line number.

- **Recommended fix:** Deduplicate the BED file to one primary transcript per gene before running synteny. See [Prepare primary-isoform BED and FASTA inputs](/synten/guides/input-prep-and-visualization/#prepare-primary-isoform-bed-and-fasta-inputs).
- **Legacy JCVI behavior:** If you must reproduce JCVI's silent last-entry-wins behavior on an uncleaned BED file, pass `--jcvi-compat`.

## Exit code `2` when running live `ortholog` without `--dbtype`

**Symptom:** `synten ortholog A B` exits with code `2` requesting `--dbtype` or `--mode`.

- On **live LAST runs** (when no `<A>.<B>.last`, `.last.zst`, or `.last.gz` exists), canonical `synten` requires explicit `--dbtype prot|nucl` (or `--mode protein|cds`) to prevent accidentally aligning proteins in nucleotide mode.
- On **offline saved-hit runs**, verify `<A>.<B>.last[.zst|.gz]` is located inside `--out-dir` (or the current working directory if `--out-dir` is omitted) and matches the `<A>.<B>` prefix exactly.
- Pass `--jcvi-compat` only if you intentionally want JCVI's legacy implicit `nucl` default.

## `lastal` killed by out-of-memory (`exit 137` / `SIGKILL`)

**Symptom:** Live alignment fails immediately with exit code `137` (or `SIGKILL`) and a memory hint.

`synten` intentionally fails fast rather than silently retrying single-threaded (`-P 1`) for hours. To resolve:

- Reduce thread parallelism (`--cpus 4` or `--cpus 8`) to lower peak memory per `lastal` worker.
- Point `--cache-dir` to a filesystem with adequate free space (each 50K-protein `lastdb` index uses ~70 MiB; large nucleotide genomes require several gigabytes).
- Filter annotations to primary isoforms to reduce database size before alignment.

## Missing `lastdb` / `lastal` or npm optional package errors

**Symptom:** Live alignment reports that `lastdb` or `lastal` cannot be found, or `npx @axonflux/synten` reports a missing `@axonflux/synten-<platform>` optional package.

- **npm install issue:** Confirm you did not pass `--omit=optional` or `--no-optional`. If a cross-OS `package-lock.json` omitted your platform package, run `rm -rf node_modules package-lock.json && npm install`.
- **Alpine / musl Linux:** Prebuilt Linux packages target `glibc >= 2.35` (`libc: ["glibc"]`). On Alpine/musl containers, build from source with Cargo or run on a Debian/Ubuntu/Rocky base image.
- **Pure-Rust Cargo builds or custom LAST installs:** Point `synten` directly to your LAST directory using `--last-dir /path/to/last/bin` or `export SYNTEN_LAST_DIR=/path/to/last/bin`.

## Differences with JCVI plotting and CLI flags

| JCVI flag / pattern | Status in `synten` | Recommended alternative |
|---|---|---|
| `synteny depth --histogram` | Not implemented (no matplotlib plotting) | Run `synten depth <anchors> --depthfile out.depth` for text summary, 0.9 peak, and per-gene depth table. |
| `catalog ortholog --no_dotplot` | Accepted as silent no-op | Safe to leave in migrated scripts; plotting is out of scope. |
| `catalog ortholog --full --quota 1:1` | Rejected (exit `2`) | Use `--full` alone (`--full` already runs internal `1:1` quota screening) or `--quota <qa:qb>` alone. |
| Deleting `.last.filtered` before changing `--cscore` | Not needed | `synten` always recomputes Rust downstream stages while reusing `.last[.zst|.gz]`. |
