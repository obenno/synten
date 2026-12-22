---
title: Migrating from JCVI MCscan
description: Translate Python jcvi.compara commands to synten and understand canonical defaults versus opt-in --jcvi-compat quirk emulation.
---

`synten` mirrors JCVI's `jcvi.compara` CLI command hierarchy and flag names so existing shell, Snakemake, and Nextflow pipelines can migrate with minimal edits while removing Python, `jcvi`, and OR-Tools runtime dependencies.

## Drop-in command mapping

Replace `python -m jcvi.compara.<module> <subcommand>` with the equivalent `synten` nested or flat alias. Both snake_case (`--min_size`, `--tandem_Nmax`, `--no_strip_names`) and kebab-case (`--min-size`, `--tandem-nmax`, `--no-strip-names`) flags are accepted.

| Python JCVI command | `synten` nested alias | `synten` flat alias |
|---|---|---|
| `python -m jcvi.compara.catalog ortholog A B` | `synten catalog ortholog A B` | `synten ortholog A B` |
| `python -m jcvi.compara.blastfilter A.B.last` | `synten blastfilter A.B.last` | `synten blastfilter A.B.last` |
| `python -m jcvi.compara.synteny scan F A` | `synten synteny scan F A` | `synten scan F A` |
| `python -m jcvi.compara.synteny liftover L A` | `synten synteny liftover L A` | `synten liftover L A` |
| `python -m jcvi.compara.quota A --quota=1:1` | `synten quota A --quota=1:1` | `synten quota A --quota=1:1` |
| `python -m jcvi.compara.synteny mcscan BED A` | `synten synteny mcscan BED A` | `synten mcscan BED A` |
| `python -m jcvi.compara.synteny cscore L` | `synten cscore L` | `synten cscore L` |
| `python -m jcvi.compara.synteny screen A OUT` | `synten synteny screen A OUT` | `synten screen A OUT` |
| `python -m jcvi.compara.synteny simple A` | `synten synteny simple A` | `synten simple A` |
| `python -m jcvi.compara.synteny depth A` | `synten synteny depth A` | `synten depth A` |
| `python -m jcvi.compara.synteny summary A` | `synten synteny summary A` | `synten summary A` |

For example, a classic JCVI CDS synteny pipeline translates directly:

```bash
# Before (Python JCVI)
python -m jcvi.compara.catalog ortholog ath aly --dbtype=nucl --cscore=.7 --no_strip_names --no_dotplot
python -m jcvi.compara.synteny screen --minspan=30 --simple ath.aly.anchors ath.aly.anchors.new

# After (synten)
synten catalog ortholog ath aly --dbtype=nucl --cscore=.7 --no_strip_names --no_dotplot
synten synteny screen --minspan=30 --simple ath.aly.anchors ath.aly.anchors.new
```

## Canonical defaults vs `--jcvi-compat`

By default, `synten` matches pinned `tanghaibao/jcvi@90e3811` algorithms and strict inequalities (`cscore > 0.7`, `evalue < 1e-10`, `0 < d_L1 < dist`) while fixing known JCVI defects and footguns. Pass `--jcvi-compat` whenever you need strict byte-for-byte parity with legacy JCVI output quirks.

| Behavior | Canonical default (`synten`) | `--jcvi-compat` (JCVI `90e3811` quirk) |
|---|---|---|
| **Live alignment molecule mode** | Explicit `--dbtype prot\|nucl` or `--mode protein\|cds` required (exit `2` if omitted). | Defaults silently to `nucl` (`.cds`) when omitted. |
| **Output compression** | `--compress auto` writes streaming `.zst` for `.last` and `.last.filtered`, plain text for small outputs. | Plain text everywhere (`--compress none`) unless `--compress` is explicitly overridden. |
| **Self-comparison pre-filter** | Applied inline in memory; no duplicate `.P98L0.inverse` file written. | Emits sibling `.P<self_remove>L0.inverse` file matching JCVI's `blastfilter_s`. |
| **Duplicate gene IDs in BED** | Fails fast with file and 1-based line number so corrupted annotations are caught early. | Silently overwrites earlier entries (last entry wins). |
| **Zero synteny anchors found** | Writes an empty `.anchors` file, prints a warning to `stderr`, and exits `0`. | Exits non-zero with a zero-anchor error unless `--ignore_zero_anchor` is also set. |
| **`ortholog --full` parameter forwarding** | Honors `-n`/`--min_size`, `--liftover_dist`, and `--no_strip_names` throughout `cscore` and `liftover`. | Reproduces JCVI's hardcoded `cscore` name-stripping and ignored `-n`/`--liftover_dist` inside `--full`. |
| **`.simple` header columns 5 and 6** | Correct header: `StartGeneA  EndGeneA  StartGeneB  EndGeneB  Score  Orientation`. | Reproduces JCVI's swapped header: `...  Orientation  Score`. |
| **Stage caching / recompute** | Reuses existing `.last[.zst\|.gz]`, always recomputes Rust downstream stages cleanly so flag changes always take effect. | Same reuse semantics; avoids stale `.filtered` or `.anchors` bugs from skipped recomputation. |
| **Gene identifier length** | Supports arbitrary-length gene IDs (never truncates). | Supports arbitrary-length gene IDs (no 127-byte `cblast` truncation bug). |

## When to use `--jcvi-compat`

- **Use canonical defaults** for all new comparative-genomics analyses. Canonical defaults prevent accidental nucleotide/protein mismatches, save ~66% disk space on alignment tables, avoid dropping `.1`/`.2` transcripts during `--full` RBH recruitment, and emit accurate `.simple` headers.
- **Use `--jcvi-compat`** when validating pipeline migration via `sha256sum` diffs against historical JCVI `90e3811` runs or feeding downstream scripts that parse JCVI's swapped `.simple` header literally.

## Known non-bug differences even under `--jcvi-compat`

Two minor low-level differences are intentionally kept because `synten` preserves exact raw alignment values and numerically stable arithmetic:

1. **Reverse-complement coordinates in `.last.filtered`:** `synten` preserves LAST's raw BlastTab columns 3–12 verbatim (including `qstart > qend` on minus-strand CDS hits), whereas JCVI sorts `qstart, qend` ascending in `.filtered`. Downstream `.anchors` and `.lifted.anchors` are 100% byte-identical.
2. **Tied global optima in `QUOTA-ALIGN`:** When multiple distinct block subsets achieve the exact same maximum integer objective weight under `--quota`, `synten` and OR-Tools SCIP both return valid globally optimal solutions with identical total weight and zero constraint violations.
