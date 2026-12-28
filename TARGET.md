# `synten` Development Target

- **Project:** `synten` (Cargo crate, CLI binary, npm package)
- **Repository:** `https://github.com/obenno/synten.git`
- **Local path:** `/home/xzx/Development/synten`
- **Status:** M0 skeleton & design contracts settled (`GLOSSARY.md`, `docs/adr/0001..0003`); ready for golden fixtures and M1 offline slice

## 1. Objective

Build **`synten`**, a native Rust comparative-genomics synteny engine that reproduces JCVI's Python `MCscan` (`jcvi.compara`) workflow using upstream LAST (`lastdb` / `lastal`) as external native executables.

- **Single native Rust engine** usable directly via CLI/Cargo and via an npm launcher (TypeScript invokes the native binary and handles optional presentation). No Python or WASM runtime in production.
- **Python JCVI is the reference oracle.** Parity is tested first on identical saved `BlastTab` inputs to isolate downstream processing bugs from aligner or packaging differences.
- **Target workload:** Pairs of plant proteomes with 50,000+ proteins (~20–30M amino acids per genome), including large duplicated gene families. Prioritize protein mode while retaining native CDS support.

### Non-Goals / Deferred

- Rewriting sequence alignment (`mcscan-align`, `block-aligner`, C++ FFI into LAST).
- Top-48 pruning, generating new alignments near anchors, or browser/WASM workers.
- `MCScanX` parity (target is JCVI's Python `MCscan` workflow).
- Built-in plotting/dotplot rendering (delegated to downstream/TypeScript consumers).
- `DIAMOND` as a production dependency (optional benchmark reference only).

## 2. Architecture & Data Flow

```text
CLI / npm launcher -> synten (Rust)
  A.bed + B.bed                         -> ordered gene ranks (0-based genome-wide)
  saved mode: existing A.B.last         -> ordered raw BlastTab hits
  live mode:  lastdb(B) -> lastal(A)    -> ordered raw BlastTab hits
  raw hits -> [self pre-filter] -> C-score -> best-HSP dedup -> tandem collapse -> .filtered
  .filtered -> 2D single-linkage synteny scan -> .anchors
  .anchors + eligible raw hits -> L1 liftover -> .lifted.anchors
  [optional] quota BIP -> [optional --full] bidirectional projection + RBH -> .ortholog
```

### Proposed Crate Layout

- `io` — BED parser/natural sorter, `BlastTab` streaming parser, `.anchors` / `.simple` / `.blocks` I/O.
- `align` — Upstream `lastdb` / `lastal` subprocess adapter, index cache keying, version/arg provenance.
- `filter` — ID normalization, self pre-filter, 2-pass C-score, best-HSP dedup, tandem grouper/collapse.
- `scan` — Per-chromosome-pair union-find synteny clustering.
- `liftover` — Spatial $L_1$ nearest-anchor rescue and anchor-block synchronization.
- `quota` — 1D sweep-line overlap constraints and native binary integer programming (`QUOTA-ALIGN`).
- `project` — Iterative 1D weighted interval DP (`mcscan` track projection) and strict RBH recruitment.
- `report` — `screen`, `simple`, `depth`, and `summary` outputs.
- `cli` — Subcommands, flag parsing, exit codes, and diagnostics.

### CLI, Streaming & Replay Contract

- **JCVI MCscan CLI mimicry (`docs/adr/0003`):** Expose JCVI's nested core MCscan commands (`catalog ortholog`, `blastfilter`, `synteny <scan|liftover|mcscan|screen|simple|depth|summary>`, `quota`, `cscore`) plus flat top-level aliases (`ortholog`, `scan`, etc.), accepting both snake_case and kebab-case flags. Accept `--no_dotplot` as a silent no-op; keep non-core/viz commands out of scope. Emit JCVI `<A>.<B>.*` filenames (CWD or `--out-dir`), auto-reuse existing `.last`/`.last.zst`/`.last.gz` (`--force-align` to regenerate), and always recompute downstream Rust stages rather than skipping by mtime.
- **Single streaming `BlastTab` parser:** Share one parser for saved files and `lastal` stdout, transparently decompressing `.zst` and `.gz` inputs by magic bytes across `BlastTab`, BED, and `.anchors`. Skip blank and `#` comment lines, support arbitrary-length IDs (no 127-byte truncation), fail fast on malformed data rows and duplicate BED gene IDs (last-wins only under `--jcvi-compat`), and warn-and-drop unmatched BlastTab IDs.
- **Replay & compression (`docs/adr/0001`):** Preserve raw IDs, input order, `%id`, E-value, and bit score (all 12 columns for `.filtered`). Spool live `lastal` stdout to disk for bounded-memory multi-pass replay (2-pass C-score and liftover over discarded hits). On self comparisons (auto-detected via canonicalized BED paths or explicit `--self`), apply the self pre-filter inline without writing a duplicate `.last.P98L0.inverse` file unless `--jcvi-compat` is set. Expose `--compress <auto|zst|gz|none>` defaulting to `auto` (fast streaming `zstd` for bulky `.last`/`.last.filtered`; plain text for small `.anchors`/`.simple`/`.blocks`/`.ortholog` and under `--jcvi-compat`).

## 3. Upstream LAST Integration Contract

Query is `A`, database/subject is `B` (matching `src/jcvi/apps/align.py`):

```text
# Protein mode (primary)
lastdb -p <db-prefix> B.pep
lastal -u 0 -i1M -f BlastTab -P <threads> <db-prefix> A.pep

# CDS / nucleotide mode (omit -p)
lastdb <db-prefix> B.cds
lastal -u 0 -i1M -f BlastTab -P <threads> <db-prefix> A.cds
```

- **Explicit mode:** Accept `--dbtype prot|nucl` (alias `--mode protein|cds`); require it explicitly on live LAST runs (exit 2 if omitted, except `--jcvi-compat` which restores JCVI's `nucl` default). Saved-hit runs reusing existing `.last` do not require it.
- **Discovery:** Support an explicit `--last-dir` flag and `PATH` lookup; saved-hit workflows must run without LAST installed.
- **Process hygiene & provenance:** Capture stderr separately, check both exit statuses, fail fast without silent `-P 1` retry (emit child stderr + actionable hint such as lowering `--cpus` on exit 137/OOM), handle paths with spaces, and clean up partial/temporary files. Log LAST version, exact arguments, target hash, and cache hit/miss to stderr by default; write JSON provenance only when `--provenance <path>` is passed.
- **Index reuse:** Store reusable indexes in a platform cache directory (`--cache-dir` override) keyed by `(target_hash, mode, last_version, lastdb_args)`.

## 4. JCVI Parity Specification

Pinned reference: `tanghaibao/jcvi@90e3811f7c04293689b52be61be31d379806031e`.

| Stage | Exact Behavior to Match & Fixture-Test |
|---|---|
| **BED & IDs** | Parse 4+ col BED (0-based half-open -> 1-based closed `[start, end]`). Sort by `(natsort_key(seqid), start, accn)` into 0-based genome-wide ranks. Check raw `query == subject` before normalization. Strip after first `\|`; unless ID starts with `ev`, strip a 1-char suffix after last `.` (`.1` stripped, `.10` kept). Support `--no_strip_names`. |
| **Self comparison (`A == B`)** | Drop identical raw IDs (`query == subject`). Pre-filter hits with both `pctid >= 98.0` and `evalue <= 0.01`. Fold hits to upper triangle (`qi <= si`). At scan/liftover input, omit same-chromosome hits with `si - qi < 40`. Enforce global `intrabound = 300` (`min(\|qi - si\|, \|qj - sj\|) < 300` skipped during scan union). |
| **Filtering (`blastfilter`)** | Apply `--exclude` anchor pairs (both directions) before computing maxima. Pass 1 computes shared `best_score[g]` across all valid hits where `g` is query or subject. Pass 2 keeps strict `score / max(best_q, best_s) > 0.7`. Sort by descending score and keep best HSP per `(q, s)`. Tandem collapse: filter `evalue < 1e-10`, group same-chromosome genes within rank spacing `<= 10` sharing a partner (merge q/s sets on self), elect mother by longest genomic span `(-abs(end - start), accn)`, remap, drop `q == s`, re-dedup by descending score. |
| **Synteny scan** | **2D single-linkage union-find** (not DAGchainer DP) per `(qseqid, sseqid)` in sorted chromosome-pair order. Sort points by `(qi, si, score)`. Join pairs when `del_x <= 20` and `\|del_y\| <= 20` (and `intrabound >= 300` on self). Keep components with `min(\|{qi}\|, \|{si}\|) >= 4`. Emit `###`-delimited blocks of `<query>\t<subject>\t<int(score)>` preserving block and row order. |
| **Liftover** | Keep first raw alignment per `(qi, si)` in input order on chromosome pairs that already have anchors. Query nearest anchor under Manhattan ($L_1$) rank distance with strict `0 < d_L1 < dist` (default `10` from `scan`, `20` in `--full`). Append rescued pairs with `<score>L` to the nearest anchor's block (do not re-sort). Sync existing anchor scores against raw hits and drop missing anchors / empty blocks. Never generate new alignments. |
| **Quota (`QUOTA-ALIGN`)** | Default optional `--quota qa:qb` runs after liftover. Block weight `w_j = min(\|{q}\|, \|{s}\|)`. Shrink upper rank bounds by `Nm = 10` (swapping if `max < min`). Build 1D sweep-line overlap cliques per chromosome; solve BIP `max sum w_j x_j` with flipped caps `sum_{j in C_x} x_j <= qb`, `sum_{j in C_y} x_j <= qa`, `x_j in {0, 1}` (on `--self`, require `qa == qb` and union constraints). |
| **`--full` & Projection** | Run scan (`n=4`) -> `1:1` quota -> liftover (`dist=20`) -> bidirectional 1-track projection (`mcscan --iter=1`, `Nm=10` tip clipping, exact 1D weighted interval DP where `end_A < start_B`) -> strict RBH (`cscore > 0.9999`) recruitment filling `.` slots as `<gene>'`. |
| **Reporting** | Support `screen` (`--ids`, `--seqids`, `--seqpairs`, `--minsize`, `--minspan`, `--intrabound`), `simple` (6-col `StartA EndA StartB EndB Score Orientation` with `int(sqrt(aspan * bspan))` and OLS slope sign), `depth` (sweep-line genome depth + 0.9 peak), and `summary`. |

## 5. Delivery Milestones

1. **M0 — Repo Bootstrap & Golden Fixtures**
   - Initialize `main` and `dev` branches, branch feature work from `dev`, and add compact AOCI-style `DEVELOPMENT.md` (`META`, `STATE`, `LOG`).
   - Scaffold Cargo package `synten` with module skeleton and CI checks (`fmt`, `clippy`, `test`).
   - Freeze small cross-species and self-comparison golden fixtures (inputs, exact reference commands, pinned JCVI & LAST versions, expected `.filtered`, `.anchors`, `.lifted.anchors`).
2. **M1 — Offline Core Slice (Saved Hits -> Liftover)**
   - Implement BED indexing, `BlastTab` parsing, self pre-filter, C-score + tandem filtering, synteny scan, and liftover.
   - Verify byte-exact agreement on deterministic outputs against pinned JCVI; cover 0-anchor, threshold-equality (`0.7`, `1e-10`, `98%`, `0.01`, `dist`), repeated-HSP, equidistant-anchor, score-sync, empty-block, and large-family edge cases.
3. **M2 — Upstream LAST Adapter**
   - Integrate `lastdb` / `lastal` execution for protein and CDS modes.
   - Verify live runs match saved-hit runs on identical inputs; test missing binaries, non-zero child exits, paths with spaces, index reuse, and temp cleanup.
4. **M3 — Quota, `--full`, Projection & Reporting**
   - Select and benchmark a native Rust MILP solver for `QUOTA-ALIGN`; validate feasibility, objective value, and block selection (including tied optima, asymmetric caps, clipping, and `--self`).
   - Implement `--full` pipeline, bidirectional projection, RBH recruitment, and `screen` / `simple` / `depth` / `summary`.
5. **M4 — Packaging & Real-Workload Benchmarks**
   - Ship Cargo install path, standalone archives, and thin npm `synten` launcher with platform-specific optional packages bundling `synten`, `lastdb`, and `lastal` (Linux & macOS first).
   - Complete license compliance review before redistributing GPL binaries.
   - Benchmark on real 50K × 50K plant proteomes: index build, cold/reused search, Rust processing time, peak RSS (including children), temp disk usage, and anchor/block parity vs. JCVI.

## 6. Distribution & Licensing

- **Cargo (`synten`):** Pure-Rust install; discovers LAST via `--last-dir` or `PATH`. Offline saved-hit mode works with zero external binaries.
- **Standalone & npm (`@axonflux/synten`):** Platform bundles shipping `synten`, `lastdb`, and `lastal` via optional platform packages (prefer bundled executables over install-time downloads). Covers Linux (`x64`/`arm64`), macOS (`x64`/`arm64`), and Windows `x64` (`v0.2.0+`, static MSVC CRT + static MSYS2 UCRT64 LAST with minimal `#ifdef _WIN32` patches).
- **Licensing:** Target dual `MIT OR Apache-2.0` for independently written Rust code. Upstream LAST is `GPL-3.0-or-later`. Any redistributed bundle containing LAST binaries must preserve licenses/notices and provide matching corresponding source, build scripts, and patches; keep the external-LAST install path available.

## 7. Settled Design Decisions (Pre-M1)

1. **Native MILP solver strategy (`quota`):** Abstract behind an internal `BipSolver` trait defaulting to a pure-Rust solver (no C++ build toolchain for `cargo install synten`). Benchmark on 50K × 50K plant block graphs in M3; **notify the maintainer before implementing any optional HiGHS Cargo feature**.
2. **JCVI quirk & determinism policy (`docs/adr/0002`):** Default to clean canonical behavior (honoring `-n` and `--liftover_dist` in `--full`, forwarding `--no_strip_names` to `cscore`, fixed `simple` header, clean exit `0` + empty `.anchors` on 0 anchors, failing fast on duplicate BED IDs, stable score sorting in `blastfilter`, deterministic `(block_index, anchor_index)` equidistant $L_1$ tie-breaking in `liftover`). Gate bug-for-bug JCVI quirks behind `--jcvi-compat`.
3. **Windows LAST support:** Shipped Linux and macOS bundles in `v0.1.0`; added native Windows `x64` bundles (`@axonflux/synten-win32-x64` + `.zip`, static MSVC CRT + static MSYS2 UCRT64 LAST with minimal `#ifdef _WIN32` `fileMap.cc`/binary-stdout patches in unified `last-1655-source.tar.gz`) for `v0.2.0+`.
4. **Library API & dependencies:** Treat the Rust crate as an internal-first CLI engine (no semver-stable public library commitment yet) with minimal, high-value dependencies (`clap`, `rayon`, compression, pure-Rust solver).

## 8. Pinned References

- **JCVI:** `tanghaibao/jcvi@90e3811f7c04293689b52be61be31d379806031e` (`src/jcvi/compara/{catalog,blastfilter,synteny,quota,base}.py`, `apps/align.py`, `formats/{bed,blast}.py`, `utils/{cbook,grouper,range}.py`, `algorithms/lpsolve.py`).
- **LAST:** `mcfrith/last` 1655 (`74853097e479949c45736906b87b1ec9b1bd14a2`).
- **Benchmark-only reference:** DIAMOND v2.2.9 (`59dab9c4b2393f7657d0480f36d8f205f5d8cfac`).
- **Originating handoff:** `/data/tmp/opencode/handoff-20261217-mcscan-rust.md`.
