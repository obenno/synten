# Real 50K × 50K Plant Proteome Benchmark & Packaging Verification

> **Benchmark pair:** *Glycine max* (`55,897` proteins, `21.71M` AA) × *Medicago truncatula* (`44,450` proteins, `15.05M` AA) — `2.485 × 10⁹` protein pairs (`99.4%` of 50K × 50K), Ensembl Plants `release-63`  
> **Reference oracle:** `tanghaibao/jcvi@90e3811` (`jcvi 1.6.10.dev2+g90e3811f7`, OR-Tools `9.15.6755` SCIP backend)  
> **Pinned aligner:** Upstream LAST `v1655` (`mcfrith/last@74853097e479949c45736906b87b1ec9b1bd14a2`, `GPL-3.0-or-later`) — identical binaries used by all three runners (`synten` Cargo release, `synten` packed npm bundle, and JCVI)

---

## 1. Executive Summary

- **End-to-end live `ortholog` (`--dbtype prot --cpus 16`):** `synten` (`--compress auto`) completes in **8.79 s** cold (**7.09 s** warm cached index) at **157.2 MiB** Peak RSS vs JCVI's **19.29 s** at **459.8 MiB** Peak RSS — **2.19× faster end-to-end** (**2.72× warm**) and **2.92× lower Peak RSS**, despite both spending ~7.0 s inside the exact same upstream LAST `v1655` alignment binaries.
- **Downstream synteny stages (Rust vs Python, saved hits):**
  - `ortholog` (`blastfilter` + `scan` + `liftover`): **1.05 s** plain / **1.26 s** zstd (**83–87 MiB** RSS) vs JCVI **10.28 s** summed isolated stages (**246 MiB** peak stage RSS, **460 MiB** end-to-end) — **~8.2×–9.8× faster**.
  - `ortholog --full` (incl. `1:1` BIP quota + `liftover` + bidirectional `mcscan` + `cscore` RBH): **2.11 s** (`--jcvi-compat`) / **2.39 s** (canonical) at **76–78 MiB** RSS vs JCVI **19.78 s** at **379.7 MiB** RSS — **8.3×–9.4× faster** and **5.0× lower Peak RSS**.
- **Disk footprint (`--compress auto` streaming `zstd` vs plain text):** `.last.zst` is **24.13 MiB** vs **71.45 MiB** plain (**2.96× smaller**, 66.2% saved); `.last.filtered.zst` is **1.37 MiB** vs **4.23 MiB** plain (**3.09× smaller**, 67.7% saved). Reusable content-addressed `lastdb` cache (`68.20 MiB`) avoids regenerating local index files on repeated queries.
- **100% algorithmic parity at 50K × 50K scale:**
  - `gmax.mtru.anchors` (**1,364 blocks, 42,084 anchors**): **100.00% byte-for-byte identical** to JCVI `90e3811`.
  - `gmax.mtru.lifted.anchors` (**1,364 blocks, 82,351 anchors**): **100.00% byte-for-byte identical** to JCVI `90e3811`.
  - `gmax.mtru.1x1.blocks` (**55,897 slots**) & `gmax.mtru.rbh` (**20,075 strict RBH pairs**) given identical `1x1` anchors: **100.00% byte-for-byte identical** to JCVI `90e3811`.
  - Packed npm `synten` bundle vs Cargo release: **100.00% byte-for-byte identical** outputs (warm live & saved-hit), with negligible Node launcher overhead (~0.14 s, +0.4 MiB RSS).
- **`PureRustBipSolver` verdict (`TARGET.md` §7.1):** **HiGHS is NOT needed.** On this real paleopolyploid legume graph containing a **1,298-variable × 1,445-constraint giant connected component**, `PureRustBipSolver` proves **exact global optimality** in **0.16–0.20 s** at **60–73 MiB** Peak RSS — **10.2×–12.8× faster** than JCVI + OR-Tools SCIP (**1.76–2.03 s**, **254–276 MiB** RSS) with **identical optimal objectives** and **0 constraint violations** across all tested ratios (`1:1`, `2:1`, `2:2`, raw `1:1`).

---

## 2. Packaging & End-to-End Smoke Verification (Linux `x86_64`)

All distribution targets were built and verified end-to-end on `x86_64-unknown-linux-gnu`:

| Artifact / Install Path | Size | Compliance & Smoke Verification |
|---|---|---|
| `last-1655-source.tar.gz` (GPLv3 §6(d) Corresponding Source) | 2.8 MiB | Exact commit `74853097e479949c45736906b87b1ec9b1bd14a2`; SHA-256 `f186c2fa272d62f71ffa8458b5b1611e198641ffc34fbd226f14b86a98699a7e` |
| `synten-0.1.0-x86_64-unknown-linux-gnu.tar.gz` (Standalone) | 2.2 MiB | Verified `bin/{synten,lastdb,lastal}`, `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, `LICENSES.md`, `LAST_BUILD_INFO.txt`, `README.md`; `--version`, offline (`PATH=""`), and live LAST (`PATH=""`, sibling discovery) PASS |
| `synten-0.1.0.tgz` + `synten-linux-x64-0.1.0.tgz` (npm) | 9.7 KiB + 2.3 MiB | Verified thin launcher + platform optional package compliance files; offline install (`npm install --offline --omit=optional`) + `--version`, offline (`PATH=""`), live LAST (`PATH` restricted to `node`, zero system LAST) PASS |
| `cargo install --path . --locked` (Pure-Rust external-LAST) | Native binary | Zero GPL files in crate (`cargo package --list`); offline saved-hit (`PATH=""`) and live (`PATH=""` + `--last-dir`) PASS |

---

## 3. Benchmark Dataset

Selected for real biological scale (~50K × ~50K primary proteins), clean chromosome-level assemblies, and genuine paleopolyploid synteny (*Glycine max* underwent the ~13 Mya *Glycine*-specific WGD after diverging from *Medicago truncatula*, producing textbook `2:1` orthologous depth plus deeper Papilionoideae WGD overlap):

| Property | Query (`gmax`) | Subject (`mtru`) |
|---|---|---|
| Species | *Glycine max* (Soybean) | *Medicago truncatula* (Barrel medic) |
| Assembly / Release | `Glycine_max_v2.1` (Ensembl Plants `release-63`) | `MtrunA17r5.0_ANR` (Ensembl Plants `release-63`) |
| Primary proteins (longest isoform/gene) | **55,897** (from 88,412 isoforms) | **44,450** (from 44,450 isoforms) |
| Matched GFF3 genes | 55,897 / 55,897 (100%) | 44,450 / 44,450 (100%) |
| Sequence contigs / chromosomes (`seqids`) | 145 (20 chromosomes + scaffolds) | 30 (8 chromosomes + scaffolds) |
| Total amino acids | **21,714,126 AA** (mean 388.5, median 321) | **15,054,850 AA** (mean 338.7, median 260) |
| Prepared `.pep` / `.bed` size | 21.90 MiB / 2.12 MiB | 15.01 MiB / 1.79 MiB |
| Prepared `.pep` SHA-256 | `2a0dd956516d050a6ddec83fe47fa0b231b2b36d0acc57f597c814b05d280f4e` | `a0dbe640dd964160935a6e34787312094e91a0ca5d3c64424fe4506835e50754` |
| Prepared `.bed` SHA-256 | `2dc34ca3645cbdd2262edfd284a6762c41a4a1147aa1a82067564cb5fa7edbe9` | `949a19f76f4ffb7c4dec7f8f740b702ae8d2164fbfee99bff1307ae0982b23d3` |
| Source PEP SHA-256 | `5e6504b5d4f5bed5d462b21e4bd8f301ce7dd80de02b6f38b219f8dff30935c1` | `712361c6a4d5b49e12ea71b99429aa9f2a1ff29fabe1ff9afc7db1f133fdb898` |
| Source GFF3 SHA-256 | `5ac50863eb8f864f35d2c72a33b1c523a148112c28787fbbc72885d59faf4dfb` | `001436232c728d3a80d017078a2bbe105b2ec655a0b34397af811073ea266d70` |

**Source URLs (Ensembl Plants `release-63`):**
- `https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/release-63/fasta/glycine_max/pep/Glycine_max.Glycine_max_v2.1.pep.all.fa.gz`
- `https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/release-63/gff3/glycine_max/Glycine_max.Glycine_max_v2.1.63.gff3.gz`
- `https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/release-63/fasta/medicago_truncatula/pep/Medicago_truncatula.MtrunA17r5.0_ANR.pep.all.fa.gz`
- `https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/release-63/gff3/medicago_truncatula/Medicago_truncatula.MtrunA17r5.0_ANR.63.gff3.gz`

---

## 4. Hardware & Software Environment

- **CPU:** AMD Ryzen AI Max+ 395 (16 cores / 32 threads, Zen 5, `x86_64`); benchmarked with **`--cpus 16`**
- **Memory / OS:** 89 GiB RAM; Ubuntu Linux `7.0.0-44-generic` (`glibc 2.43`)
- **Rust toolchain:** `rustc 1.100.1`, `cargo 1.100.1` (`--release`)
- **C++ toolchain (LAST build):** `g++ 15.2.0` (`-msse4 -O3 -std=c++11 -pthread`, unmodified `mcfrith/last@7485309`, `lastdb 1655` / `lastal 1655`)
- **Node.js (npm bundle):** `v24.19.0`, `npm 11.17.0`
- **Python / JCVI oracle:** CPython `3.12.13` (`uv` venv), `jcvi 1.6.10.dev2+g90e3811f7`, `ortools 9.15.6755` (SCIP MIP backend), `scipy 1.18.1`
- **Measurement:** `/usr/bin/time -v` (captures Peak RSS across parent + child processes) wrapped in `time.perf_counter()` via `scripts/bench/run-plant-benchmark.sh`

---

## 5. Timing & Peak RSS Results (`--cpus 16`)

### 5.1 End-to-End Pipelines (Cargo vs npm vs JCVI)

| Workload | Runner | Mode / Flags | Wall (s) | User (s) | Sys (s) | Peak RSS (MiB) | Speedup vs JCVI |
|---|---|---|---:|---:|---:|---:|---:|
| Isolated `lastdb -p` (`mtru.pep`) | LAST `v1655` | `-p mtru mtru.pep` | 1.823 | 1.78 | 0.04 | 73.97 | — |
| **Cold live `ortholog`** | **`synten` (Cargo)** | `--dbtype prot --compress auto` | **8.794** | 52.71 | 0.22 | **157.20** | **2.19×** |
| **Cold live `ortholog`** | JCVI `90e3811` | `--dbtype=prot --no_dotplot` | 19.289 | 68.67 | 0.47 | 459.77 | 1.00× |
| **Warm reused-index live `ortholog`** | **`synten` (Cargo)** | `--force-align --compress auto` | **7.087** | 53.44 | 0.17 | **155.68** | **2.72×** *(vs cold JCVI)* |
| **Warm reused-index live `ortholog`** | **`synten` (npm)** | `--force-align --compress auto` *(no system LAST)* | **7.879** | 61.30 | 0.15 | **156.38** | **2.45×** *(vs cold JCVI)* |
| **Saved-hit downstream `ortholog`** | **`synten` (Cargo)** | `--jcvi-compat` *(plain `.last`)* | **1.050** | 1.03 | 0.08 | **83.02** | **9.79×** *(vs JCVI stages)* |
| **Saved-hit downstream `ortholog`** | **`synten` (Cargo)** | `--compress auto` *(reusing `.last.zst`)* | **1.257** | 1.27 | 0.03 | **86.50** | **8.18×** *(vs JCVI stages)* |
| **Saved-hit downstream `ortholog`** | **`synten` (npm)** | `--compress auto` *(reusing `.last.zst`)* | **1.399** | 1.40 | 0.05 | **86.91** | **7.34×** *(vs JCVI stages)* |
| **Saved-hit `ortholog --full`** | **`synten` (Cargo)** | `--full --jcvi-compat` | **2.111** | 2.03 | 0.10 | **75.97** | **9.37×** |
| **Saved-hit `ortholog --full`** | **`synten` (Cargo)** | `--full --compress none` *(canonical)* | **2.385** | 2.31 | 0.09 | **77.53** | **8.29×** |
| **Saved-hit `ortholog --full`** | JCVI `90e3811` | `--full --no_dotplot` | 19.776 | 23.57 | 0.28 | 379.71 | 1.00× |

### 5.2 Isolated Downstream Stage Breakdown (Plain `.last`, `1,101,780` raw alignments)

| Stage | `synten` Wall (s) | `synten` RSS (MiB) | JCVI Wall (s) | JCVI RSS (MiB) | Wall Speedup | RSS Reduction |
|---|---:|---:|---:|---:|---:|---:|
| `blastfilter` (plain) | **0.609** | **51.92** | 5.660 | 208.54 | **9.30×** | **4.02×** |
| `blastfilter` (`.last.zst` → `.filtered.zst`) | **0.696** | **54.68** | — | — | **8.13×** | **3.81×** |
| `scan` (`67,178` filtered → `1,364` blocks) | **0.121** | **40.95** | 1.100 | 163.05 | **9.07×** | **3.98×** |
| `liftover` (`42,084` → `82,351` anchors) | **0.683** | **83.02** | 3.516 | 246.30 | **5.15×** | **2.97×** |
| **Sum (`blastfilter` + `scan` + `liftover`)** | **1.413** *(1.050 fused)* | **83.02** | **10.276** | **246.30** | **7.27×** *(9.79× fused)* | **2.97×** |
| `quota 1:1` (`.lifted.anchors`, `--screen`) | **0.200** | **73.20** | 2.028 | 275.95 | **10.16×** | **3.77×** |
| `quota 2:1` (`.lifted.anchors`, `--screen`) | **0.156** | **70.07** | 1.996 | 275.14 | **12.78×** | **3.93×** |
| `quota 2:2` (`.lifted.anchors`, `--screen`) | **0.158** | **59.65** | 1.959 | 272.30 | **12.37×** | **4.56×** |
| `quota 1:1` (raw `.anchors`, `--screen`) | **0.161** | **66.13** | 1.763 | 254.14 | **10.94×** | **3.84×** |

---

## 6. Disk Footprint (`--compress auto` Streaming `zstd` vs Plain Text / JCVI)

| Artifact | `synten --compress auto` | Plain Text / JCVI | Compression Ratio / Savings |
|---|---:|---:|---:|
| Raw alignments (`.last.zst` vs `.last`, `1,101,780` rows) | **24.13 MiB** (`25,307,264` B) | 71.45 MiB (`74,924,564` B) | **2.96× smaller** (−66.2%) |
| Filtered hits (`.filtered.zst` vs `.filtered`, `67,178` rows) | **1.37 MiB** (`1,434,976` B) | 4.23 MiB (`4,437,357` B) | **3.09× smaller** (−67.7%) |
| `.anchors` (`1,364` blocks, `42,084` anchors) | 1.21 MiB (`1,266,494` B) | 1.21 MiB (`1,266,494` B) | Plain text (small) |
| `.lifted.anchors` (`1,364` blocks, `82,351` anchors) | 2.39 MiB (`2,504,250` B) | 2.39 MiB (`2,504,250` B) | Plain text (small) |
| **Working-dir outputs (excl. cached index)** | **29.10 MiB** | **79.28 MiB** | **2.72× smaller** (−63.3%) |
| `lastdb` index (`mtru.*`) | 68.20 MiB (`71,515,526` B, **shared cache**) | 68.20 MiB (**duplicated per workdir**) | Reused across queries |
| Total JCVI live working directory | — | **147.48 MiB** (`154,648,093` B) | — |

---

## 7. `PureRustBipSolver` Evaluation (`TARGET.md` §7.1)

Because *Glycine max* (paleotetraploid) × *Medicago truncatula* retains extensive overlapping homologous segments across both the ~13 Mya *Glycine* WGD and older Papilionoideae WGD, the `QUOTA-ALIGN` overlap graph forms a large, dense connected component (**up to 1,298 variables and 1,445 clique constraints**):

| Problem (`Nm = 10`) | Input Blocks | Presolved Constraints | Free / Constrained Vars | Components | Giant Component (Vars × Cons) | `PureRustBipSolver` Wall / RSS | JCVI OR-Tools SCIP Wall / RSS | Objective (`synten` vs JCVI) | Violations | Block Selection |
|---|---:|---:|---:|---:|---|---:|---:|---|---:|---|
| `.lifted.anchors` `1:1` | 1,364 | 1,476 | 10 / 1,354 | 23 | **1,298 × 1,445** | **0.200 s** / 73.2 MiB | 2.028 s / 276.0 MiB | **18,834 == 18,834** | 0 | 267 vs 270 (255 shared; tied optimum) |
| `.lifted.anchors` `2:1` | 1,364 | 1,385 | 87 / 1,277 | 7 | **1,242 × 1,363** | **0.156 s** / 70.1 MiB | 1.996 s / 275.1 MiB | **35,330 == 35,330** | 0 | **504 / 504 exact ID match** |
| `.lifted.anchors` `2:2` | 1,364 | 644 | 146 / 1,218 | 56 | **896 × 522** | **0.158 s** / 59.7 MiB | 1.959 s / 272.3 MiB | **35,952 == 35,952** | 0 | 555 vs 555 (553 shared; tied optimum) |
| raw `.anchors` `1:1` (`--full`) | 1,364 | 1,455 | 13 / 1,351 | 22 | **1,297 × 1,424** | **0.161 s** / 66.1 MiB | 1.763 s / 254.1 MiB | **15,686 == 15,686** | 0 | 277 vs 284 (264 shared; tied optimum) |

**Recommendation (`TARGET.md` §7.1):** **Do NOT add an optional HiGHS Cargo feature.** `PureRustBipSolver` solves real 50K × 50K paleopolyploid plant block graphs (including giant components >1,200 variables) to provable exact global optimality in **≤0.20 s** and **≤74 MiB RSS**, outperforming JCVI's OR-Tools SCIP backend by **10×–13×** while preserving a zero-C++-dependency pure-Rust `cargo install synten` build.

---

## 8. Parity Verification vs Pinned JCVI `90e3811` & Cargo vs npm

| Artifact / Comparison | Count / Metric | Parity Result | Root-Cause Notes |
|---|---|---|---|
| Raw `.last` data lines (`synten` vs JCVI) | `1,101,780` data rows (`58` `#` headers) | **100.00% exact line & order match** | Only header line 4 differs (`# <cache_dir>/db` vs `# mtru`). |
| `.last.filtered` (`synten` vs JCVI) | `67,178` rows | **100.00% identical `(q, s, ..., bitscore)` & exact order** | Only 4 rows differ by 2 chars in E-value formatting: `synten` preserves LAST's raw IEEE-754 subnormal `1e-322` verbatim, whereas Python `str(float("1e-322"))` rounds it to `9.9e-323`. |
| `.anchors` (`--jcvi-compat` & canonical vs JCVI) | `1,364` blocks, `42,084` anchors | **100.00% byte-for-byte identical** | SHA-256 identical. |
| `.lifted.anchors` (`--jcvi-compat` & canonical vs JCVI) | `1,364` blocks, `82,351` anchors | **100.00% byte-for-byte identical** | SHA-256 identical. |
| `quota` (`1:1`, `2:1`, `2:2`, raw `1:1`) | `1,364` blocks | **100.00% exact optimal objective parity** (`0` violations) | `2:1` selects the exact same `504/504` block IDs; `1:1` and `2:2` have alternate tied global optima with identical total block weight. |
| `--full` post-quota (`1x1.blocks` & `rbh` given identical `1x1.anchors`) | `55,897` block slots, `20,075` strict RBH pairs | **100.00% byte-for-byte identical** | Verified by feeding JCVI's `gmax.mtru.1x1.anchors` into `synten liftover` → `mcscan` → `cscore` (`0` diffs in `1x1.blocks` and `rbh`; `1x1.lifted.anchors` has `34,335/34,335` exact anchor set parity). |
| `--full` end-to-end `.ortholog` (`synten` vs JCVI) | `55,897` query rows (`29,281` vs `29,406` assigned; `10,689` vs `10,639` RBH) | **97.17% identical gene→ortholog rows** (`54,314 / 55,897`, Jaccard `0.9449`) | Entire `2.83%` delta stems exclusively from the tied global optimum in `1:1` `quota` (`obj = 15,686`, `277` vs `284` blocks). |
| Cargo release vs packed npm bundle (warm live & saved-hit) | `.anchors` & `.lifted.anchors` | **100.00% byte-for-byte identical** | SHA-256 identical across both warm live and saved-hit runs. |

---

## 9. Reproduction Commands

Use a scratch volume with at least `10 GB` free (e.g. `/data/tmp/synten-m4`):

```bash
export BENCH_ROOT=/data/tmp/synten-m4
export CARGO_TARGET_DIR="${BENCH_ROOT}/target"
export TMPDIR="${BENCH_ROOT}/tmp"
mkdir -p "${TMPDIR}"

# 1. Build pinned LAST v1655, release synten, and release bundles
scripts/build-last.sh --out-dir "${BENCH_ROOT}/last-1655" --jobs 16
cargo build --release
scripts/package-release.sh \
  --target x86_64-unknown-linux-gnu \
  --synten-bin "${CARGO_TARGET_DIR}/release/synten" \
  --last-dir "${BENCH_ROOT}/last-1655" \
  --out-dir "${BENCH_ROOT}/dist" \
  --smoke-test

# 2. Create isolated pinned JCVI@90e3811 + OR-Tools venv
UV_CACHE_DIR="${BENCH_ROOT}/uv-cache" uv venv --python 3.12 "${BENCH_ROOT}/venv-jcvi"
UV_CACHE_DIR="${BENCH_ROOT}/uv-cache" uv pip install \
  --python "${BENCH_ROOT}/venv-jcvi/bin/python" \
  "jcvi @ git+https://github.com/tanghaibao/jcvi.git@90e3811f7c04293689b52be61be31d379806031e" \
  ortools scipy

# 3. Download & prepare Glycine max x Medicago truncatula (Ensembl Plants r63)
python3 scripts/bench/prepare-plant-proteomes.py --out-dir "${BENCH_ROOT}/data"

# 4. Run full Cargo vs npm vs JCVI benchmark suite
scripts/bench/run-plant-benchmark.sh \
  --data-dir "${BENCH_ROOT}/data" \
  --work-dir "${BENCH_ROOT}/bench-run" \
  --synten-bin "${CARGO_TARGET_DIR}/release/synten" \
  --last-dir "${BENCH_ROOT}/last-1655" \
  --dist-dir "${BENCH_ROOT}/dist" \
  --jcvi-python "${BENCH_ROOT}/venv-jcvi/bin/python" \
  --cpus 16 \
  --out-json "${BENCH_ROOT}/bench-run/benchmark-results.json"
```
