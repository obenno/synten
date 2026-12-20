# `synten` v0.1 Technical Specification

- **Status:** Accepted pre-M1 specification
- **Sources of truth:** [TARGET.md](../../TARGET.md), [GLOSSARY.md](../../GLOSSARY.md), [ADR-0001](../adr/0001-disk-spooled-blasttab-replay.md), [ADR-0002](../adr/0002-canonical-defaults-with-jcvi-compat.md), [ADR-0003](../adr/0003-jcvi-cli-mimicry-and-stage-recompute.md)
- **Pinned oracles:** JCVI `tanghaibao/jcvi@90e3811f7c04293689b52be61be31d379806031e`, LAST `mcfrith/last@74853097e479949c45736906b87b1ec9b1bd14a2` (v1655, `GPL-3.0-or-later`)
- **Language & License:** Rust (`edition = "2024"`, MSRV `1.85`), `MIT OR Apache-2.0`; internal-first library crate (`src/lib.rs`) + CLI binary (`src/main.rs`).

---

## 1. CLI Contract (`src/cli.rs`)

### 1.1 Command Tree (JCVI Mimicry + Flat Aliases)

Both nested JCVI paths and flat top-level aliases dispatch to the same handlers:

| JCVI Nested Command | Flat Alias | Stage / Module | Milestone |
|---|---|---|---|
| `synten catalog ortholog <A> <B>` | `synten ortholog <A> <B>` | End-to-end pairwise pipeline | M1 (saved), M2 (live), M3 (`--quota`/`--full`) |
| `synten blastfilter <blast>` | — | Filter raw hits → `.filtered` | M1 |
| `synten synteny scan <filtered> <anchors>` | `synten scan ...` | 2D single-linkage clustering | M1 |
| `synten synteny liftover <blast> <anchors>` | `synten liftover ...` | Manhattan ($L_1$) rescue & sync | M1 |
| `synten quota <anchors>` | — | `QUOTA-ALIGN` BIP screening | M3 |
| `synten synteny mcscan <bed> <anchors>` | `synten mcscan ...` | Iterative 1D DP track projection | M3 |
| `synten cscore <blast>` | — | Strict RBH extraction (`--cutoff`) | M3 |
| `synten synteny screen <anchors> <out>` | `synten screen ...` | Block filtering & optional `--simple` | M3 |
| `synten synteny simple <anchors>` | `synten simple ...` | 6-col simplified block table | M3 |
| `synten synteny depth <anchors>` | `synten depth ...` | Sweep-line genome depth & 0.9 peak | M3 |
| `synten synteny summary <anchors>` | `synten summary ...` | Block & anchor summary statistics | M3 |

- Non-core/visualization JCVI subcommands (`dotplot`, `synfind`, `ks`, `spa`, `layout`, `omg*`, `reconstruct`) are out of scope.
- `--no_dotplot` / `--no-dotplot` is accepted as a silent no-op on `ortholog` for drop-in script compatibility.
- Every snake_case JCVI flag also accepts its kebab-case alias (e.g., `--no_strip_names` / `--no-strip-names`, `--tandem_Nmax` / `--tandem-nmax`, `--min_size` / `--min-size`, `--liftover_dist` / `--liftover-dist`, `--self_remove` / `--self-remove`, `--ignore_zero_anchor` / `--ignore-zero-anchor`).
- Exit codes: `0` success, `1` runtime/I/O/aligner error, `2` invalid CLI arguments or missing required flags.

### 1.2 Shared Global & Pipeline Flags

- `--out-dir <dir>` (default: CWD): output directory for generated `<A>.<B>.*` artifacts.
- `--compress <auto|zst|gz|none>` (default: `auto`; `none` under `--jcvi-compat`):
  - `auto`: fast streaming `zstd` for bulky alignment tables (`.last` → `.last.zst`, `.last.filtered` → `.last.filtered.zst`); plain text for small synteny outputs (`.anchors`, `.lifted.anchors`, `.simple`, `.blocks`, `.ortholog`, `.rbh`, `.<qa>x<qb>`).
  - `zst` / `gz`: compress bulky alignment tables with the requested codec.
  - `none`: plain text everywhere.
- `--jcvi-compat`: opt-in bug-for-bug emulation of pinned JCVI quirks (see §4).
- `--self`: explicitly mark a **Self Comparison** (also auto-detected whenever canonicalized `qbed` and `sbed` paths match, or `A == B` in `ortholog`).
- `--force-align`: regenerate `<A>.<B>.last` even if an existing `.last`/`.last.zst`/`.last.gz` file is present.

### 1.3 Artifact Reuse & Recompute Contract (`ADR-0003`)

- `ortholog <A> <B>` resolves inputs `<A>.bed`, `<B>.bed` (and `<A>.<ext>`, `<B>.<ext>` only if running live LAST) and emits JCVI `<A>.<B>.*` filenames.
- If `<A>.<B>.last`, `<A>.<B>.last.zst`, or `<A>.<B>.last.gz` already exists (and `--force-align` is unset), reuse it without invoking LAST and without requiring `--dbtype`/`--mode`.
- Always recompute downstream Rust stages (`filter` → `scan` → `liftover` → `quota` → `project`) rather than skipping by file mtime (`need_update`), preventing stale outputs on parameter changes.

---

## 2. Module & Data Contracts

### 2.1 `src/io.rs` — BED, Streaming `BlastTab` & Output Formats

- **Transparent Decompression:** Detect `.zst` (magic `28 B5 2F FD`) and `.gz` (magic `1F 8B`) on open for all BED, `BlastTab`, and `.anchors` inputs.
- **BED Indexing (`Gene` & `Gene Rank`):**
  - Parse 4+ tab-delimited columns (`seqid`, `start0`, `end`, `gene_id`, optional score/strand). Convert 0-based half-open `start0` to 1-based closed `[start0 + 1, end]`.
  - Skip blank lines and `#` comment lines. Fail fast with file path and 1-based line number on `< 4` columns or unparseable integer coordinates.
  - Sort genes by `(natsort_key(seqid), start, gene_id)` to assign 0-based genome-wide `GeneRank(u32)`.
  - Duplicate `gene_id` in one BED file: fail fast by default; allow last-wins only under `--jcvi-compat`.
- **Single Streaming `BlastTab` Parser (`RawHit`):**
  - Shared by saved files and live `lastal` stdout.
  - Skip blank and `#` comment lines. Support arbitrary-length IDs (never truncate at 127 bytes).
  - Parse all 12 standard BLAST tabular columns (`query, subject, pctid, hitlen, nmismatch, ngaps, qstart, qstop, sstart, sstop, evalue, score`). Fail fast with file+line context on `< 12` columns or invalid numbers.
  - Preserve raw IDs, input row order, exact numeric precision, and raw columns 3–12 for `.filtered` emission.
- **Anchor / Block / Simple Writers:**
  - `.anchors` / `.lifted.anchors`: `###\n` delimiter followed by `<query>\t<subject>\t<int(score)[L]>\n`.
  - `.simple`: `<StartA>\t<EndA>\t<StartB>\t<EndB>\t<int(sqrt(aspan*bspan))>\t<+|->\n`.
  - `.blocks` / `.ortholog`: `<pivot_gene>\t<track1>[\t<track2>...]\n` (`.` for gap, `<gene>'` for **Recruited Ortholog**).

### 2.2 `src/filter.rs` — Normalization, Self Pre-Filter, C-Score & Tandem Collapse

1. **Exclusion Set:** Read optional `--exclude` `.anchors` file; insert both `(a, b)` and `(b, a)` into `excluded_pairs` before computing C-score maxima.
2. **Inline Self Pre-Filter (on Self Comparison):**
   - Drop `raw_query == raw_subject` *before* ID normalization.
   - Drop hits where `pctid >= self_remove` (default `98.0`) **and** `evalue <= 0.01`.
   - Apply inline during streaming replay; emit a separate `.last.P98L0.inverse` file only under `--jcvi-compat`.
3. **ID Normalization (`strip_names = !no_strip_names`):**
   - Truncate at first `|`.
   - Unless ID starts with `ev`, split on last `.` and strip the suffix iff `suffix.len() == 1` (`.1` stripped, `.10` kept).
4. **BED Lookup & Folding:**
   - Drop hits where normalized query or subject is absent from BED; log summary count and first few examples to stderr.
   - On Self Comparison, fold `qi > si` by swapping `(query, subject)` and `(qi, si)` so `qi <= si`.
   - Drop hits in `excluded_pairs`.
5. **Two-Pass C-Score Filter:**
   - Pass 1: compute shared `best_score[g] = max(score)` across all surviving hits where `g` is query or subject.
   - Pass 2 (replay): retain hits satisfying strict `score / max(best_score[q], best_score[s]) > cscore` (default `0.7`).
6. **Best-HSP Deduplication:**
   - Stable-sort surviving hits by `score` descending (matching Python Timsort on ties) and retain the first hit per `(q, s)`.
7. **Tandem Collapse (`tandem_Nmax`, default `10`):**
   - Consider deduplicated hits with strict `evalue < 1e-10`.
   - Group same-chromosome query genes within rank spacing `<= tandem_Nmax` sharing a subject partner; symmetrically group subject genes sharing a query partner (merge both sets on Self Comparison).
   - Elect one **Representative** per **Tandem Cluster** by `(-abs(end - start), gene_id)` (longest genomic span, alphabetical tie-break).
   - Remap query/subject IDs to representatives, drop `q == s`, stable-sort by `score` descending, deduplicate `(q, s)`, and emit 12-column `.filtered` rows.

### 2.3 `src/scan.rs` — 2D Single-Linkage Synteny Clustering

- Partition deduplicated `(qi, si, score)` hits by `(qseqid, sseqid)` in sorted chromosome-pair order.
- On Self Comparison, exclude same-chromosome hits with `si - qi < 40` before clustering.
- Within each chromosome pair, sort points by `(qi, si, score)` and run union-find joining pairs with `del_x <= dist` (default `20`) and `|del_y| <= dist` (on Self Comparison, also skip union if `min(|qi - si|, |qj - sj|) < intrabound`, default `300`).
- Keep components where `min(|{qi}|, |{si}|) >= n` (default `4`). Sort anchors inside each **Synteny Block** by `(qi, si, score)`.
- Zero anchors found: write empty `.anchors`, warn on stderr, and exit `0` (error only under `--jcvi-compat` unless `--ignore_zero_anchor`).

### 2.4 `src/liftover.rs` — Manhattan ($L_1$) Nearest-Anchor Rescue & Sync

- Replay raw hits (applying self pre-filter inline on Self Comparison, ID normalization, BED lookup, and `si - qi >= 40` on self).
- Keep the **first** raw alignment per `(qi, si)` in input order on chromosome pairs that already contain anchors.
- For each candidate hit, find nearest existing **Anchor** under Manhattan ($L_1$) rank distance `|qi - aq| + |si - as|`.
- Retain strict `0 < d_L1 < dist` (default `10` standalone / from `scan`; `20` in `--full`). Break equidistant $L_1$ ties deterministically by `(block_index, anchor_index)`.
- Append rescued anchors with `<int(score)>L` to the nearest anchor's block (preserving existing order; do not re-sort).
- Sync existing anchor scores against raw hits (preserving `L` suffix), drop anchors missing from raw hits, drop empty blocks, and emit `.lifted.anchors`.

### 2.5 `src/align.rs` — Upstream LAST Subprocess Adapter (M2)

- Query is `A`, database/subject is `B`:
  - Protein (`--dbtype prot` / `--mode protein`): `lastdb -p <prefix> B.pep` + `lastal -u 0 -i1M -f BlastTab -P <cpus> <prefix> A.pep`
  - CDS (`--dbtype nucl` / `--mode cds`): `lastdb <prefix> B.cds` + `lastal -u 0 -i1M -f BlastTab -P <cpus> <prefix> A.cds`
- Explicit molecule mode required when invoking live LAST (exit `2` with hint if omitted; `--jcvi-compat` restores `nucl` default).
- Discovery: `--last-dir` override, then `PATH`. Offline saved-hit workflows require zero LAST binaries.
- Content-addressed index cache in platform cache dir (`--cache-dir` override) keyed by `(target_blake3, mode, last_version, lastdb_args)`.
- Spool `lastal` stdout directly to `<A>.<B>.last[.zst|.gz]` via atomic temp file + rename.
- Fail fast on any non-zero `lastdb`/`lastal` exit (no silent `-P 1` retry), clean up partial/temp files, and emit child stderr + actionable hint (e.g., lower `--cpus` on exit 137/OOM).
- Log provenance (LAST version, args, target hash, cache hit/miss) to stderr; write JSON sidecar only when `--provenance <path>` is passed.

### 2.6 `src/quota.rs` — `QUOTA-ALIGN` BIP Screening (M3)

- Block weight `w_j = min(|{q}|, |{s}|)`. Shrink upper rank bounds by `Nm` (default `10`), swapping if `max < min`.
- Build 1D sweep-line overlap cliques per chromosome; solve BIP `max sum w_j x_j` with flipped **Quota Ratio** caps `sum_{j in C_x} x_j <= qb`, `sum_{j in C_y} x_j <= qa`, `x_j in {0, 1}` (on `--self`, require `qa == qb` and union constraint sets).
- Abstract solver behind an internal `BipSolver` trait defaulting to a **pure-Rust solver**. Benchmark on 50K × 50K plant block graphs in M3; **notify maintainer before adding any optional HiGHS Cargo feature**.
- Emit 0-based selected block IDs (`<prefix>.<qa>x<qb>`) and, with `--screen`, `<prefix>.<qa>x<qb>.anchors`.

### 2.7 `src/project.rs` & `src/report.rs` — Projection, `--full` & Reporting (M3)

- **`mcscan` (`Track` projection):** Clip block tips by `Nm = 10`, iteratively solve exact 1D maximum-weight non-overlapping interval DP (`end_A < start_B`) up to `--iter`, emit `1 + K` column **Projection Slot** table.
- **`cscore` (strict RBH):** Retain `cscore > 0.9999` pairs (honoring `--no_strip_names` by default).
- **`--full` pipeline:** `scan` (honoring `-n` by default) → `1:1` `quota` → `liftover` (honoring `--liftover_dist` if given, else `--dist`) → bidirectional `mcscan --iter=1` → strict RBH recruitment filling `.` slots as `<gene>'` → `.ortholog`.
- **`report`:** `screen` (`--ids`, `--seqids`, `--seqpairs`, `--minsize`, `--minspan`, `--intrabound`, `--simple`), `simple` (6-col table, OLS slope orientation, fixed header default), `depth` (sweep-line genome depth + 0.9 peak + `--depthfile`), and `summary`.

---

## 3. Canonical vs. `--jcvi-compat` Parity Matrix (`ADR-0002`)

| Behavior | Default (Canonical) | `--jcvi-compat` |
|---|---|---|
| `BlastTab` ID length | Arbitrary length (never truncated) | Arbitrary length (never truncated) |
| Live LAST missing `--dbtype`/`--mode` | Exit `2` with actionable hint | Default to `nucl` (`.cds`) |
| Self pre-filter file | Inline stream (no `.P98L0.inverse`) | Emit `.last.P98L0.inverse` |
| Default `--compress` | `auto` (`zstd` on `.last`/`.filtered`) | `none` (plain text) |
| Duplicate BED `gene_id` | Fail fast with file+line error | Last-wins overwrite |
| 0 anchors in `scan` | Empty `.anchors`, stderr warn, exit `0` | Non-zero error unless `--ignore_zero_anchor` |
| `--full` with `-n` / `--liftover_dist` | Honor user flags | Ignore `-n` (`4`) and `--liftover_dist` (`dist`) |
| `--full` RBH `cscore` `--no_strip_names` | Forwarded | Not forwarded |
| `simple` optional header order | `...\|Score\|Orientation` (matches data) | `...\|Orientation\|Score` (JCVI swapped quirk) |

---

## 4. Verification & Milestone Tickets

- **Quality gates:** Every PR targets `dev` and passes `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- **Golden fixture verification (M0–M3):** Deterministic offline outputs verified byte-for-byte against pinned `jcvi@90e3811` golden fixtures under `tests/fixtures/` (cross-species + self-comparison, boundary inequalities `0.7`, `1e-10`, `98%`, `0.01`, `dist`, `si - qi == 40`, `intrabound == 300`, 0-anchor, equidistant anchors, repeated HSPs, empty blocks, asymmetric/self quotas, tied optima).
- **Tickets:** Tracked as GitHub Milestones `M0`–`M4` and Issues `#1`–`#12` on `obenno/synten`.
