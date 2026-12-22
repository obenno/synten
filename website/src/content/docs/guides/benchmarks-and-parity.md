---
title: Benchmarks & Parity
description: End-to-end anchor discovery parity against JCVI MCscan plus runtime, memory, and disk benchmarks on legume proteomes and Arabidopsis CDS genomes.
---

On genome-scale plant datasets, `synten` reproduces JCVI `MCscan` anchor files byte-for-byte while running 2×–12× faster and using 3×–7× less memory.

Every comparison below runs `synten` against pinned JCVI `MCscan` (`tanghaibao/jcvi@90e3811`, OR-Tools `9.15.6755` SCIP backend) using the exact same compiled upstream LAST `v1655` binaries (`mcfrith/last@7485309`). Wall-clock time and Peak RSS were measured with `/usr/bin/time -v` on a 16-core AMD Ryzen AI Max+ 395 (`--cpus 16`, Ubuntu Linux).

## Datasets tested

We test three real plant comparisons covering both protein and coding-sequence workflows. The legume pair stress-tests paleopolyploid block overlap in `QUOTA-ALIGN`, while the two *Arabidopsis* pairs verify every downstream reporting and projection file.

| Dataset | Query genome | Subject genome | Molecule mode | What it tests |
|---|---|---|---|---|
| Plant 50K × 50K Proteome | *Glycine max* `v2.1` (55,897 primary proteins, 21.71M AA) | *Medicago truncatula* `MtrunA17r5.0` (44,450 primary proteins, 15.05M AA) | Protein (`--dbtype prot`) | Paleotetraploid legume WGD (`2:1` primary depth; 1,298-variable giant BIP component) |
| *Arabidopsis* Live CDS | *Arabidopsis thaliana* `TAIR10` (27,628 primary CDS, 33.62 Mbp) | *Arabidopsis lyrata* `v.1.0` (32,667 primary CDS, 35.41 Mbp) | CDS (`--dbtype nucl`) | Full 18-check live CDS workflow (`lastdb` through `--full`, `screen`, and `depth`) |
| *Arabidopsis* `ShinySyn` Phytozome | `Athaliana167` (27,416 genes) | `Alyrata384` (31,073 genes) | Offline saved-hit CDS | 5-check downstream parity (`anchors`, `lifted`, `screen`, `simple`, `depth`, `quota 1:1`) |

## End-to-end anchor discovery parity against JCVI MCscan

Both `synten` and JCVI `MCscan` start from the same FASTA and BED files and invoke the same `lastdb`/`lastal` executables. Across both genome-scale runs, seed `.anchors` and rescued `.lifted.anchors` match JCVI byte-for-byte (identical SHA-256 digests).

### Soybean × barrel medic proteome (50K × 50K)

This Ensembl Plants `release-63` comparison aligns 55,897 *Glycine max* proteins against 44,450 *Medicago truncatula* proteins (~2.49 billion protein pairs). Both the standalone CLI build and the packed npm bundle produce byte-identical `.anchors` and `.lifted.anchors` files matching JCVI `90e3811`.

| Stage / Artifact | Scale | Parity vs JCVI `MCscan` (`90e3811`) | Notes |
|---|---|---|---|
| Raw `.last` (data rows, `#` stripped) | 1,101,780 alignments | 100.00% exact line and order match | Only comment header line 4 differs (cache index path vs local DB name). |
| `.last.filtered` | 67,178 filtered hits | 100.00% identical `(q, s, ..., bitscore)` and order | 4 rows differ by 2 chars in E-value text (`synten` keeps raw `1e-322`; Python `str(float(...))` prints `9.9e-323`). |
| Seed `.anchors` (canonical & `--jcvi-compat`) | 1,364 blocks, 42,084 anchors | 100.00% byte-for-byte identical | Identical SHA-256 hash. |
| Lifted `.lifted.anchors` (canonical & `--jcvi-compat`) | 1,364 blocks, 82,351 anchors | 100.00% byte-for-byte identical | Identical SHA-256 hash. |
| `quota 1:1` (`.lifted.anchors`, `--screen`) | 1,364 input blocks (1,298 × 1,445 giant component) | Exact optimal objective (18,834 == 18,834) | 0 violations; alternate tied optimum (267 vs 270 blocks, 255 shared). |
| `quota 2:1` (`.lifted.anchors`, `--screen`) | 1,364 input blocks (1,242 × 1,363 component) | Exact block ID match (504 / 504, obj 35,330) | 0 violations. |
| `quota 2:2` (`.lifted.anchors`, `--screen`) | 1,364 input blocks (896 × 522 component) | Exact optimal objective (35,952 == 35,952) | 0 violations; tied optimum (555 vs 555 blocks, 553 shared). |
| `--full` post-quota (`1x1.blocks` & `rbh`) | 55,897 slots, 20,075 strict RBH pairs | 100.00% byte-for-byte identical | Given identical `1x1.anchors`, `1x1.blocks` and `rbh` have 0 byte diffs (34,335/34,335 lifted anchors). |
| `--full` end-to-end `.ortholog` | 55,897 query rows | 97.17% identical gene-to-ortholog rows (54,314 / 55,897, Jaccard 0.9449) | The 2.83% delta comes solely from the tied global optimum in `1:1` `quota` (obj = 15,686). |
| Standalone CLI vs npm package bundle | `.anchors` & `.lifted.anchors` (live & offline) | 100.00% byte-for-byte identical | Identical SHA-256 across both install channels. |

### *Arabidopsis thaliana* × *Arabidopsis lyrata* live CDS (18 / 18 checks)

This run mirrors `ShinySyn`'s CDS pipeline (`--dbtype nucl --cscore=0.7 --no_strip_names --no_dotplot`, followed by `screen --minspan=30 --simple`, `depth --depthfile`, `quota 1:1`, and `--full`). Every one of the 18 checks matches JCVI `90e3811`.

| Artifact / Check | Scale | Size (Bytes) | Parity vs JCVI `MCscan` (`90e3811`) |
|---|---|---:|---|
| Raw `.last` (data rows, `#` stripped) | 418,454 hits | 34,671,616 | 100% exact (0 diffs) |
| `.last.filtered` | 26,748 hits | 2,147,904 | 0 real diffs (26,616 verbatim + 132 minus-strand raw `qstart>qend`) |
| Live `.anchors` | 202 blocks / 22,624 anchors | 1,008,877 | Byte-exact SHA-256 |
| Live `.lifted.anchors` | 202 blocks / 38,263 anchors | 1,676,922 | Byte-exact SHA-256 |
| Offline replay `.anchors` (`PATH=""`) | 202 blocks / 22,624 anchors | 1,008,877 | Byte-exact SHA-256 |
| Offline replay `.lifted.anchors` (`PATH=""`) | 202 blocks / 38,263 anchors | 1,676,922 | Byte-exact SHA-256 |
| `screen --minspan=30` `.anchors.new` | 100 blocks / 22,030 anchors | 982,518 | Byte-exact SHA-256 |
| `screen --minspan=30 --simple` `.anchors.simple` | 100 rows | 8,460 | Byte-exact SHA-256 |
| `depth --depthfile` (query + subject) | 60,295 rows | 1,300,335 | Byte-exact SHA-256 |
| `quota 1:1` `.lifted.1x1` | 64 block IDs | 216 | Byte-exact SHA-256 |
| `quota 1:1 --screen` `.lifted.1x1.anchors` | 64 blocks / 35,049 anchors | 1,535,690 | Byte-exact SHA-256 |
| `--full` `ath.aly.1x1.anchors` | 21,551 lines | 958,094 | Byte-exact (`--jcvi-compat`) |
| `--full` `ath.aly.1x1.lifted.anchors` | 36,994 lines | 1,615,271 | Byte-exact (`--jcvi-compat`) |
| `--full` `ath.aly.1x1.blocks` | 27,628 rows | 999,745 | Byte-exact (`--jcvi-compat`) |
| `--full` `aly.ath.1x1.blocks` | 32,667 rows | 1,151,370 | Byte-exact (`--jcvi-compat`) |
| `--full` `ath.aly.rbh` | 22,706 pairs | 936,948 | Byte-exact (`--jcvi-compat`) |
| `--full` `ath.aly.ortholog` | 27,628 rows | 999,766 | Byte-exact (`--jcvi-compat`) |
| `--full` `aly.ath.ortholog` | 32,667 rows | 1,155,531 | Byte-exact (`--jcvi-compat`) |

The bundled offline `ShinySyn` Phytozome dataset (`Athaliana167` × `Alyrata384`: 140 blocks, 37,889 lifted anchors, 72 screened blocks, 55 `1:1` blocks, and 58,489 depth rows) also passes all 5 downstream SHA-256 parity checks.

### Where outputs intentionally differ from JCVI

Three minor differences appear outside the core `.anchors` and `.lifted.anchors` files, and each comes from preserving raw input values or fixing a known numerical or flag quirk:

- **Minus-strand CDS coordinates in `.last.filtered` (132 of 26,748 rows):** `synten` keeps LAST's raw BlastTab columns 3–12 verbatim (`qstart > qend` on reverse-complement hits), whereas JCVI sorts `qstart` and `qend` ascending when writing `.filtered`. Downstream `.anchors` and `.lifted.anchors` are unaffected and remain byte-identical.
- **Canonical `--full` RBH recruitment:** Inside `--full`, JCVI drops `--no_strip_names` before calling `cscore`. That strips `.1`/`.2` suffixes and loses 1,071 (*A. thaliana*) and 916 (*A. lyrata*) RBH-recruited orthologs. `synten` forwards `--no_strip_names` by default to keep those orthologs; passing `--jcvi-compat` reproduces JCVI's 7 `--full` files byte-for-byte.
- **Zero-slope tie on an unfiltered inverted repeat:** On a symmetric chloroplast inverted repeat (`Pt` Block #200, which `--minspan=30` removes), the exact centered OLS slope is `0.0` (`+` in `synten`, matching `scipy.stats.linregress`). JCVI's uncentered `np.polyfit` hits floating-point cancellation (`-7.52e-14`) and emits `-`.

## Runtime, memory, and disk benchmarks

Both tools spend roughly 7 seconds inside `lastal` on a cold 50K × 50K protein run. The speedup comes from replacing Python parsing and OR-Tools SCIP with streaming Rust stages and caching `lastdb` indexes by content hash so warm runs skip indexing altogether.

### End-to-end 50K × 50K proteome (*G. max* × *M. truncatula*, `--cpus 16`)

| Workload | Runner | Wall time (s) | Peak RSS (MiB) | Speedup vs JCVI |
|---|---|---:|---:|---:|
| Cold live `ortholog` (`--dbtype prot`) | `synten` (`--compress auto`) | 8.79 | 157.2 | 2.19× |
| Cold live `ortholog` (`--dbtype prot`) | JCVI `90e3811` | 19.29 | 459.8 | 1.00× |
| Warm live `ortholog` (cached BLAKE3 index) | `synten` (Standalone CLI) | 7.09 | 155.7 | 2.72× |
| Warm live `ortholog` (cached BLAKE3 index) | `synten` (npm package) | 7.88 | 156.4 | 2.45× |
| Saved-hit `ortholog` (plain `.last`) | `synten` (Standalone CLI) | 1.05 | 83.0 | 9.79× |
| Saved-hit `ortholog` (`.last.zst`) | `synten` (Standalone CLI) | 1.26 | 86.5 | 8.18× |
| Saved-hit `ortholog` (`.last.zst`) | `synten` (npm package) | 1.40 | 86.9 | 7.34× |
| Saved-hit `ortholog --full` (`--jcvi-compat`) | `synten` (Standalone CLI) | 2.11 | 76.0 | 9.37× |
| Saved-hit `ortholog --full` | JCVI `90e3811` | 19.78 | 379.7 | 1.00× |

### Stage-by-stage breakdown (*G. max* × *M. truncatula*)

In `QUOTA-ALIGN`, the pure-Rust binary integer programming solver solves the 1,298-variable paleopolyploid overlap component to exact global optimality in 0.16–0.20 s—10×–13× faster than JCVI's OR-Tools SCIP backend at roughly one-quarter of the memory.

| Stage | `synten` Wall (s) | `synten` RSS (MiB) | JCVI Wall (s) | JCVI RSS (MiB) | Speedup |
|---|---:|---:|---:|---:|---:|
| `blastfilter` (plain) | 0.609 | 51.9 | 5.660 | 208.5 | 9.30× |
| `scan` (67,178 filtered → 1,364 blocks) | 0.121 | 41.0 | 1.100 | 163.1 | 9.07× |
| `liftover` (42,084 → 82,351 anchors) | 0.683 | 83.0 | 3.516 | 246.3 | 5.15× |
| `quota 1:1 --screen` | 0.200 | 73.2 | 2.028 | 276.0 | 10.16× |
| `quota 2:1 --screen` | 0.156 | 70.1 | 1.996 | 275.1 | 12.78× |
| `quota 2:2 --screen` | 0.158 | 59.7 | 1.959 | 272.3 | 12.37× |

### *Arabidopsis* CDS runtime and memory (`--cpus 16`)

| Stage | `synten` Wall (s) | `synten` RSS (MiB) | JCVI Wall (s) | JCVI RSS (MiB) | Speedup |
|---|---:|---:|---:|---:|---:|
| Cold live CDS `ortholog` | 15.99 | 236.0 | 23.03 | 335.6 | 1.44× |
| Warm live CDS `ortholog` (cached index) | 8.17 | 235.9 | 23.03 | 335.6 | 2.82× |
| Offline saved-hit `ortholog` (`PATH=""`) | 0.40 | 45.7 | 4.83 | 322.0 | 12.1× |
| Saved-hit `ortholog --full` (`--jcvi-compat`) | 0.66 | 42.0 | 7.57 | 301.5 | 11.4× |
| `screen --minspan=30 --simple` | 0.036 | 29.6 | 0.638 | 138.9 | 17.7× |
| `depth --depthfile` | 0.034 | 27.4 | 1.267 | 217.0 | 37.3× |
| `quota 1:1 --screen` | 0.046 | 34.6 | 0.827 | 185.6 | 18.0× |

### Disk usage (`--compress auto` vs plain text)

Default `--compress auto` streams bulky `.last` and `.last.filtered` tables through `zstd` while leaving compact `.anchors`, `.simple`, `.blocks`, and `.ortholog` files uncompressed. On the 50K × 50K proteome run, working-directory outputs drop by 63%.

| Artifact (*G. max* × *M. truncatula*) | `synten --compress auto` | Plain text / JCVI | Savings |
|---|---:|---:|---:|
| Raw alignments (`.last.zst` vs `.last`) | 24.13 MiB | 71.45 MiB | 2.96× smaller (−66.2%) |
| Filtered hits (`.filtered.zst` vs `.filtered`) | 1.37 MiB | 4.23 MiB | 3.09× smaller (−67.7%) |
| Working-directory outputs total | 29.10 MiB | 79.28 MiB | 2.72× smaller (−63.3%) |

## Reproduce these numbers locally

You can rerun both suites from a local clone of `https://github.com/obenno/synten` on Linux with `cargo`, `python3`, `uv`, and roughly 10 GB of scratch disk space. Each script fetches the Ensembl Plants `release-63` datasets, builds LAST `v1655`, sets up an isolated JCVI `90e3811` environment, and asserts parity automatically:

```bash
# 50K x 50K Glycine max x Medicago truncatula benchmark and parity checks
scripts/bench/run-plant-benchmark.sh

# Live Arabidopsis thaliana x Arabidopsis lyrata CDS 18/18 parity suite
scripts/bench/run-arabidopsis-parity.sh

# Offline ShinySyn Phytozome downstream parity (5/5 byte-exact)
cargo test --test arabidopsis_parity -- --ignored --nocapture
```
