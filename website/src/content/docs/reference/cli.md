---
title: CLI Reference
description: Complete command synopsis, global options, environment variables, exit codes, and subcommand flags for the synten CLI.
---

This reference lists every global option, environment variable, exit code, and subcommand supported by `synten`. Both JCVI nested forms (`catalog ortholog`, `synteny scan`) and flat aliases (`ortholog`, `scan`) are equivalent, and both `snake_case` and `kebab-case` flag spellings are accepted.

## Global options

Pass these options before or after any subcommand.

| Option | Values / Type | Default | Description |
|---|---|---|---|
| `--out-dir <DIR>` | Directory path | Current or input directory | Output directory for generated artifacts (created only when writing). |
| `--compress <MODE>` | `auto`, `zst`, `gz`, `none` | `auto` (`none` under `--jcvi-compat`) | Output compression policy for bulky `.last` and `.last.filtered` tables. |
| `--self` | Flag | Auto-detected | Explicitly mark a Self Comparison (also detected when `A == B` or `--qbed` and `--sbed` point to the same file). |
| `--jcvi-compat` | Flag | Disabled | Enable bug-for-bug JCVI `90e3811` quirk emulation. See [Migrating from JCVI MCscan](/synten/guides/jcvi-migration/). |
| `-h`, `--help` | Flag | N/A | Print help for `synten` or a subcommand and exit `0`. |
| `-V`, `--version` | Flag | N/A | Print `synten <version>` and exit `0`. |

## Environment variables and exit codes

| Variable | Effect |
|---|---|
| `SYNTEN_LAST_DIR` | Explicit directory containing executable `lastdb` and `lastal` (strict; overridden by `--last-dir`). |
| `SYNTEN_BINARY_PATH` | Used by the `npm` thin launcher (`bin/synten.js`) to point directly to a custom native `synten` executable. |

| Exit code | Meaning |
|---|---|
| `0` | Success (including canonical zero-anchor completion with a `stderr` warning). |
| `1` | Runtime, I/O, malformed input, missing LAST binary, or subprocess failure (e.g., OOM `137`/SIGKILL hint). |
| `2` | Invalid CLI usage, missing required argument, omitted live `--dbtype`/`--mode`, mutually exclusive flags (`--full` with `--quota`), or invalid self `--quota` ratio. |

## `catalog ortholog` / `ortholog`

Run the end-to-end pairwise pipeline: live LAST alignment (or saved `.last[.zst|.gz]` reuse) → `blastfilter` → `scan` → `liftover`, plus optional `--quota` or `--full`.

```bash
synten ortholog [OPTIONS] <A> <B>
synten catalog ortholog [OPTIONS] <A> <B>
```

| Argument / Flag | Type / Values | Default | Description |
|---|---|---|---|
| `<A>`, `<B>` | Species prefix | Required | Query and subject species prefixes resolving `<A>.bed`, `<B>.bed`, and (for live mode) `.pep` or `.cds`. |
| `--dbtype <DBTYPE>` | `prot`, `nucl` | Required for live mode (`nucl` under `--jcvi-compat`) | Molecule type for live LAST alignment (`prot` → `.pep`, `nucl` → `.cds`). Optional when reusing saved `.last`. |
| `--mode <MODE>` | `protein`, `cds` | None | Alias for `--dbtype` (`protein` = `prot`, `cds` = `nucl`). |
| `--cscore <FLOAT>` | Float | `0.7` | Strict minimum C-score ratio (`score / max(best_q, best_s) > cscore`). |
| `--tandem_Nmax <N>` | Integer | `10` | Max same-chromosome rank distance for tandem collapse (`0` disables collapse). |
| `--exclude <ANCHORS>` | File path | None | Optional `.anchors` file whose gene pairs are excluded symmetrically before C-score maxima. |
| `--dist <N>` | Integer | `20` | Max 2D Chebyshev rank gap (`del_x <= dist && |del_y| <= dist`). |
| `-n`, `--min_size <N>` | Integer | `4` | Minimum distinct genes on both query and subject sides per block. |
| `--intrabound <N>` | Integer | `300` | Minimum diagonal distance `min(|qi - si|, |qj - sj|)` for Self Comparison edges. |
| `--ignore_zero_anchor` | Flag | Disabled | Allow zero anchors without failing under `--jcvi-compat`. |
| `--liftover_dist <N>` | Integer | `dist / 2` (`10`) | Strict Manhattan (`L1`) distance cutoff (`0 < d_L1 < dist`) for liftover rescue. |
| `--self_remove <PCT>` | Float | `98` | Percent-identity threshold for inline Self Comparison pre-filtering (`pctid >= pct && evalue <= 0.01`). |
| `--no_strip_names` | Flag | Disabled | Preserve raw gene IDs without stripping `\|...` or single-character `.N` suffixes. |
| `--no_dotplot` | Flag | No-op | Accepted silently for JCVI script compatibility. |
| `--cpus <N>` | Integer | Available CPUs | Thread count passed to `lastal -P`. |
| `--last-dir <DIR>` | Directory | Discovery order | Explicit directory containing `lastdb` and `lastal` (highest precedence, no fallback). |
| `--cache-dir <DIR>` | Directory | Per-user cache dir | Override directory for the content-addressed BLAKE3 LAST index cache. |
| `--provenance <PATH>` | File path | None | Write a JSON provenance sidecar during live LAST alignment. |
| `--force-align` | Flag | Disabled | Re-run live LAST even when a saved `<A>.<B>.last[.zst|.gz]` file exists. |
| `--quota <QA:QB>` | `qa:qb` | None | Apply `QUOTA-ALIGN` screening (`--screen`) post-liftover. Mutually exclusive with `--full`. |
| `--full` | Flag | Disabled | Run full bidirectional 1:1 ortholog projection and strict RBH recruitment. Mutually exclusive with `--quota`. |

## `blastfilter`

Filter raw 12-column BlastTab alignments via ID normalization, inline self pre-filtering, 2-pass C-score filtering, best-HSP deduplication, and tandem collapse.

```bash
synten blastfilter [OPTIONS] <BLAST>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<BLAST>` | Required | Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`). |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred from `<q>.<s>.*` | Query and subject BED files. |
| `-o`, `--output <PATH>` | `<blast>.filtered` | Output filtered base path (`.zst`/`.gz` appended per `--compress`). |
| `--cscore <FLOAT>` | `0.7` | Strict minimum C-score ratio (`>`). |
| `--tandem_Nmax <N>` | `10` | Max rank distance for tandem collapse (`0` disables). |
| `--exclude <ANCHORS>` | None | Optional `.anchors` file of gene pairs excluded symmetrically. |
| `--self_remove <PCT>` | `98` | Self Comparison inline pre-filter identity cutoff (`pctid >= pct && evalue <= 0.01`). |
| `--no_strip_names` | Disabled | Keep raw gene IDs without stripping `\|...` or `.N` suffixes. |

## `synteny scan` / `scan`

Cluster filtered hits into collinear synteny blocks using per-chromosome-pair 2D single-linkage union-find.

```bash
synten scan [OPTIONS] <FILTERED> <ANCHORS>
synten synteny scan [OPTIONS] <FILTERED> <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<FILTERED>` | Required | Input `.filtered` BlastTab file (plain, `.zst`, or `.gz`). |
| `<ANCHORS>` | Required | Output `.anchors` file path. |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred from filename | Query and subject BED files. |
| `--dist <N>` | `20` | Max 2D Chebyshev rank gap. |
| `-n`, `--min_size <N>` | `4` | Minimum distinct query and subject genes per block. |
| `--intrabound <N>` | `300` | Self Comparison minimum diagonal distance. |
| `--ignore_zero_anchor` | Disabled | Allow zero anchors without failing under `--jcvi-compat`. |
| `--liftover <BLAST>` | None | Optional raw BlastTab file to run liftover immediately after scanning. |
| `--liftover_dist <N>` | `dist / 2` | Strict Manhattan (`L1`) cutoff for `--liftover`. |
| `--self_remove <PCT>` | `98` | Self Comparison pre-filter threshold (when `--liftover` is set). |
| `--no_strip_names` | Disabled | Keep raw gene IDs without stripping suffixes. |

## `synteny liftover` / `liftover`

Rescue nearby raw hits within strict Manhattan (`L1`) rank distance of existing anchors and synchronize anchor scores.

```bash
synten liftover [OPTIONS] <BLAST> <ANCHORS>
synten synteny liftover [OPTIONS] <BLAST> <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<BLAST>` | Required | Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`). |
| `<ANCHORS>` | Required | Input `.anchors` file to rescue hits into. |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred | Query and subject BED files. |
| `--dist <N>` | `10` | Strict Manhattan (`L1`) distance cutoff (`0 < d_L1 < dist`). |
| `-o`, `--output <PATH>` | `<anchors_stem>.lifted.anchors` | Output lifted anchors path. |
| `--self_remove <PCT>` | `98` | Self Comparison inline pre-filter identity cutoff. |
| `--no_strip_names` | Disabled | Keep raw gene IDs without stripping suffixes. |

## `quota`

Screen synteny blocks under a `QUOTA-ALIGN` depth ratio using the exact pure-Rust binary integer programming solver.

```bash
synten quota [OPTIONS] --quota <QA:QB> <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<ANCHORS>` | Required | Input `.anchors` or `.lifted.anchors` file. |
| `--quota <QA:QB>` | Required | Subgenome multiplicity ratio (`qa:qb`, e.g., `1:1`, `2:1`, `2:2`; must satisfy `qa == qb` on Self Comparison). |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred | Query and subject BED files. |
| `--Nm <N>` | `10` | Rank shrinkage subtracted from each block's upper bound before 1D overlap clique detection. |
| `--screen` | Disabled | Also write retained blocks to `<prefix>.<qa>x<qb>.anchors`. |

## `synteny mcscan` / `mcscan`

Project synteny blocks onto non-overlapping one-to-one tracks anchored to a pivot reference genome using iterative 1D weighted interval dynamic programming.

```bash
synten mcscan [OPTIONS] <BED> <ANCHORS>
synten synteny mcscan [OPTIONS] <BED> <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<BED>` | Required | Pivot reference genome BED file (plain, `.zst`, or `.gz`). |
| `<ANCHORS>` | Required | Input `.anchors` or `.lifted.anchors` file. |
| `--iter <N>` | `100` | Maximum number of non-overlapping projected tracks (`>= 1`). |
| `--Nm <N>` | `10` | Tip-clipping threshold (`qmax - qmin >= 2 * Nm` clips `Nm / 2` from each end). |
| `-o`, `--output <PATH>` | `<anchors_stem>.blocks` | Output `.blocks` file path. |

## `cscore`

Extract strict reciprocal-best-hit (RBH) gene pairs from raw BlastTab alignments.

```bash
synten cscore [OPTIONS] <BLAST>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<BLAST>` | Required | Input raw BlastTab file (`.last`, `.last.zst`, or `.last.gz`). |
| `--cutoff <FLOAT>` | `0.9999` | Strict minimum C-score cutoff (`score / max(best_q, best_s) > cutoff`). |
| `--no_strip_names` | Disabled | Preserve raw gene IDs without stripping `\|...` or `.N` suffixes. |
| `-o`, `--output <PATH>` | `<blast>.cscore` | Output `.cscore` / `.rbh` file path. |

## `synteny screen` / `screen`

Filter synteny anchor blocks by block IDs, chromosomes, anchor count, gene-rank span, or self-comparison intrabound, and optionally emit a `.simple` table.

```bash
synten screen [OPTIONS] <ANCHORS> <OUTPUT>
synten synteny screen [OPTIONS] <ANCHORS> <OUTPUT>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<ANCHORS>` | Required | Input `.anchors` or `.lifted.anchors` file. |
| `<OUTPUT>` | Required | Output screened `.anchors` path. |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred | Query and subject BED files. |
| `--ids <PATH>` | None | File of comma- or whitespace-separated 0-based block IDs to retain. |
| `--seqids <LIST>` | None | Comma-separated allowed chromosome/seqid names (both query and subject must match). |
| `--seqpairs <LIST>` | None | Comma-separated allowed `chrA:chrB` chromosome pairs. |
| `--minsize <N>` | `0` | Minimum number of anchors per block (`anchors >= minsize`). |
| `--minspan <N>` | `0` | Minimum gene-rank span on both query and subject sides (`aspan >= minspan && bspan >= minspan`). |
| `--intrabound <N>` | `300` | Minimum same-chromosome range distance on Self Comparison (`0` disables). |
| `--simple` | Disabled | Also emit `<output_no_ext>.simple` (no header). |

## `synteny simple` / `simple`

Emit a 6-column simplified synteny block table with OLS-estimated block orientation (`+` or `-`).

```bash
synten simple [OPTIONS] <ANCHORS>
synten synteny simple [OPTIONS] <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<ANCHORS>` | Required | Input `.anchors` or `.lifted.anchors` file. |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred | Query and subject BED files. |
| `--noheader` | Disabled | Omit the header line. |
| `-o`, `--output <PATH>` | `<anchors_stem>.simple` | Output `.simple` file path. |

## `synteny depth` / `depth`

Compute sweep-line genome coverage depth histograms and 0.9 cumulative peak depth across query and subject genomes.

```bash
synten depth [OPTIONS] <ANCHORS>
synten synteny depth [OPTIONS] <ANCHORS>
```

| Argument / Flag | Default | Description |
|---|---|---|
| `<ANCHORS>` | Required | Input `.anchors` or `.lifted.anchors` file. |
| `--qbed <QBED>`, `--sbed <SBED>` | Inferred | Query and subject BED files. |
| `--depthfile <PATH>` | None | Optional path to write per-gene syntenic depth (`<gene_id>\t<depth>`). |

## `synteny summary` / `summary`

Print block counts, raw anchor counts, and non-redundant gene pair statistics for an `.anchors` file (requires no BED files).

```bash
synten summary [OPTIONS] <ANCHORS>
synten synteny summary [OPTIONS] <ANCHORS>
```
