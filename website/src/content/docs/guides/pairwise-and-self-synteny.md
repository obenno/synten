---
title: Pairwise & Self Synteny
description: Run cross-species protein or CDS synteny, polyploid self-comparisons, QUOTA-ALIGN screening, bidirectional ortholog projection, and stage-by-stage pipelines.
---

This guide covers standard comparative-genomics workflows in `synten`: cross-species protein and CDS synteny, whole-genome duplication (WGD) self-comparison, `QUOTA-ALIGN` depth screening, full bidirectional 1:1 ortholog projection, and manual stage-by-stage execution.

## Prerequisites

- `synten` installed (`synten --version`). See [Installation](/synten/getting-started/installation/).
- For each species `<X>`, a 6-column gene BED file (`<X>.bed`) and, for live alignment, a matching FASTA file (`<X>.pep` for proteins or `<X>.cds` for coding DNA). Keep one primary transcript per gene to minimize redundant isoform hits.

## Run cross-species protein or CDS synteny

Live alignment requires an explicit molecule mode (`--dbtype prot` / `--mode protein` for `.pep`, or `--dbtype nucl` / `--mode cds` for `.cds`). Omitting molecule mode on a live run exits with code `2` so protein and nucleotide inputs are never silently mixed up.

```bash
# Protein mode (recommended for divergent plant and animal proteomes)
synten ortholog gmax mtru --dbtype prot --cpus 16 --out-dir results

# CDS / nucleotide mode (common for closely related species such as Arabidopsis)
synten ortholog ath aly --dbtype nucl --no_strip_names --cpus 16 --out-dir results
```

To force a fresh LAST alignment even when `<A>.<B>.last[.zst|.gz]` already exists in `--out-dir`, pass `--force-align`.

### Record live alignment provenance and manage the index cache

Pass `--provenance <PATH>` on any live alignment run to write a JSON sidecar recording the exact `synten` version, `lastdb`/`lastal` binary paths and versions, CLI arguments, target FASTA BLAKE3 digest, and cache hit status:

```bash
synten ortholog gmax mtru \
  --dbtype prot \
  --cpus 16 \
  --cache-dir ~/.cache/synten-last \
  --provenance results/gmax.mtru.provenance.json \
  --out-dir results
```

Repeated queries against the same subject FASTA reuse the content-addressed `lastdb` index automatically, skipping database indexing on warm runs.

## Detect whole-genome duplications with self-comparison

Comparing a genome against itself detects paralogous synteny blocks from ancient or recent whole-genome duplication (WGD) events while suppressing identical self-hits and near-diagonal tandem noise.

`synten` detects a Self Comparison automatically when `<A>` equals `<B>` or when `--qbed` and `--sbed` resolve to the same file. Pass `--self` explicitly when comparing two copies of the same genome stored under different names.

```bash
# Self-comparison of a polyploid proteome
synten ortholog gmax gmax --dbtype prot --cpus 16 --out-dir self_out

# Inspect paralogous block depth distribution
synten depth self_out/gmax.gmax.lifted.anchors \
  --qbed gmax.bed \
  --sbed gmax.bed \
  --self \
  --depthfile self_out/gmax.depth
```

Self-comparison controls:

- `--self_remove <PCT>` (default `98`): inline pre-filter removing self-hits with `pctid >= self_remove` and `evalue <= 0.01` without writing a duplicate `.P98L0.inverse` file (unless `--jcvi-compat` is passed).
- `--intrabound <N>` (default `300`): minimum same-chromosome rank diagonal distance `min(|qi - si|, |qj - sj|)` required when clustering and screening intra-chromosomal blocks. Set `--intrabound 0` in `synteny screen` to disable intra-chromosomal filtering.

## Isolate 1:1 orthologs (`--cscore 0.99` vs `--quota 1:1` vs `--full`)

When two genomes share an ancient whole-genome duplication or triplication (such as the eudicot gamma triplication giving 3:3 synteny blocks), `synten` offers three complementary ways to isolate primary 1:1 orthologous regions:

| Approach | Command | Best for |
|---|---|---|
| **C-score RBH pre-filter (`--cscore 0.99`)** | `synten ortholog A B --cscore 0.99 --out-dir out` | Fast reciprocal-best-hit filtering before clustering; removes older paleopolyploid paralogs cleanly before block building. |
| **Post-liftover `QUOTA-ALIGN` (`--quota 1:1`)** | `synten ortholog A B --quota 1:1 --out-dir out` | Optimal global block selection after clustering and liftover; also generalizes to asymmetric polyploid ratios like `2:1` or `2:2`. |
| **Full ortholog projection (`--full`)** | `synten ortholog A B --full --out-dir out` | Produces complete 1:1 gene-level `.ortholog` tables in both directions (`A.B.ortholog`, `B.A.ortholog`), filling gaps with strict RBH pairs. |

Unlike Python JCVI—where you must manually delete `A.B.last.filtered` before re-running with a different `--cscore`—`synten` always reuses the saved `A.B.last.zst` alignment while recomputing `blastfilter`, `scan`, and `liftover` cleanly:

```bash
# First run with default --cscore 0.7 (keeps ancient paralogous layers)
synten ortholog grape peach --dbtype nucl --no_strip_names --out-dir out

# Immediately re-run with --cscore 0.99 (reuses out/grape.peach.last.zst; no manual rm needed)
synten ortholog grape peach --no_strip_names --cscore 0.99 --out-dir out
```

## Screen blocks by expected ploidy with QUOTA-ALIGN (`--quota`)

### Why `QUOTA-ALIGN` and `--quota 1:1` exist

Ancient whole-genome duplications (WGDs), genome triplications (such as the eudicot *gamma* event), and segmental duplications leave overlapping layers of older **paralogous** blocks stacked on top of primary **orthologous** blocks. Raising `--cscore` filters individual gene pairs locally before clustering, which helps on clean 1:1 splits, but local sequence similarity alone cannot enforce global ploidy constraints on heavily fractionated polyploid genomes.

`QUOTA-ALIGN` (Tang et al., *BMC Bioinformatics* 2011, [`10.1186/1471-2105-12-102`](https://doi.org/10.1186/1471-2105-12-102); original JCVI implementation in [`jcvi/compara/quota.py`](https://github.com/tanghaibao/jcvi/blob/main/src/jcvi/compara/quota.py)) treats block screening as a **global Binary Integer Programming (BIP)** optimization problem:

- Each candidate block is weighted by `min(|query_genes|, |subject_genes|)`.
- After trimming each block's upper rank bound by `--Nm` (default `10`) to tolerate minor overlaps at block tips, a 1D sweep finds every set of overlapping blocks along each chromosome.
- The solver picks the highest-weight non-conflicting subset satisfying your expected subgenome multiplicity ratio `qa:qb`: each gene locus in genome A is covered by at most `qb` retained blocks, and each locus in genome B is covered by at most `qa` retained blocks.

**When to choose `--quota 1:1` vs asymmetric ratios:**

- **`--quota 1:1`** enforces a strict non-overlapping one-to-one mapping between genomes. Use `1:1` when neither lineage underwent an independent WGD after speciation (or when you want to strip away weaker ancient WGD layers and isolate the single dominant orthologous backbone). On a Self Comparison (`--self`), `1:1` isolates a non-overlapping paralogous pairing.
- **Asymmetric ratios (such as `--quota 2:1`)** preserve expected polyploid depth. For example, *Glycine max* underwent a lineage-specific WGD after diverging from *Medicago truncatula*, so `--quota 2:1` retains both primary soybean subgenome copies per *Medicago* region.

```bash
# Run ortholog pipeline + post-liftover 2:1 QUOTA-ALIGN screening
synten ortholog gmax mtru --quota 2:1 --out-dir results

# Or run standalone 1:1 quota screening on an existing .lifted.anchors file
synten quota results/gmax.mtru.lifted.anchors \
  --qbed gmax.bed \
  --sbed mtru.bed \
  --quota 1:1 \
  --screen
```

On a Self Comparison (`--self`), `qa` must equal `qb` (such as `1:1` or `2:2`); asymmetric ratios exit with code `2`.

## Generate bidirectional 1:1 orthologs with `--full`

### Why `--full` combines `1:1` synteny with RBH recruitment

Synteny-only ortholog calling separates true orthologs from WGD paralogs with high precision by relying on conserved gene order, but it misses genuine single-gene orthologs that were transposed, sit on short unplaced scaffolds, or fall outside collinear blocks. Conversely, pure sequence-based Reciprocal Best Hits (RBH) recover transposed genes, but can misclassify "hidden paralogs" left behind by differential gene loss after a WGD.

Following JCVI's `catalog ortholog --full` design ([`jcvi/compara/catalog.py`](https://github.com/tanghaibao/jcvi/blob/main/src/jcvi/compara/catalog.py) and the [JCVI MCscan wiki](https://github.com/tanghaibao/jcvi/wiki/MCscan-%28Python-version%29)), `--full` uses **1:1 `QUOTA-ALIGN` synteny blocks as the primary backbone and recruits missing orthologs from strict RBH**:

1. Screens seed `.anchors` with `quota 1:1` to lock down a strict non-overlapping orthologous synteny backbone (`A.B.1x1.anchors`).
2. Runs `liftover` (`dist=20` by default in `--full`) to rescue nearby syntenic anchors within those screened 1:1 blocks (`A.B.1x1.lifted.anchors`).
3. Projects that 1:1 backbone bidirectionally with `mcscan --iter=1` onto every gene in genome A (`A.B.1x1.blocks`) and genome B (`B.A.1x1.blocks`), marking unassigned genes with `.`.
4. Extracts strict Reciprocal Best Hits (`cscore > 0.9999`) from raw alignments (`A.B.rbh`).
5. Fills remaining `.` gaps in `.1x1.blocks` with their strict RBH partner to produce `A.B.ortholog` and `B.A.ortholog`, appending a trailing prime (`'`, e.g., `B1g25'`) to RBH-recruited genes so downstream scripts can always distinguish syntenic orthologs from sequence-recruited orthologs.

**When not to use `--full`:** Because `--full` assumes a **1:1** syntenic backbone, use `--quota 2:1` (or `2:2`) paired with `synten mcscan --iter 2` instead when comparing a recent polyploid against a diploid and you want to retain both co-orthologous subgenome copies.

```bash
synten ortholog ath aly --dbtype nucl --no_strip_names --full --cpus 16 --out-dir full_out
```

`--full` and `--quota` are mutually exclusive (exit code `2` if combined).

```mermaid
flowchart TD
  Seed["A.B.anchors<br/>Seed synteny blocks"] --> Q1["quota 1:1 --screen<br/>A.B.1x1.anchors"]
  Q1 --> L1["synteny liftover<br/>A.B.1x1.lifted.anchors"]
  L1 --> P1["mcscan (A & B)<br/>A.B & B.A 1x1.blocks"]
  RBH["cscore (> 0.9999)<br/>A.B.rbh"] --> Out["make_ortholog<br/>A.B & B.A .ortholog"]
  P1 --> Out
```

## Run individual stages and control compression

Every stage of `synten ortholog` can be invoked directly for parameter sweeps or custom bioinformatics pipelines. All readers detect plain text, `.zst`, and `.gz` automatically by magic bytes.

```bash
# 1. Filter raw hits with stricter C-score and disabled tandem collapse
synten blastfilter results/ath.aly.last.zst \
  --qbed ath.bed \
  --sbed aly.bed \
  --cscore 0.8 \
  --tandem_Nmax 0 \
  --no_strip_names \
  --out-dir sweep

# 2. Cluster synteny blocks with minimum 10 genes per block
synten scan sweep/ath.aly.last.filtered.zst sweep/ath.aly.anchors \
  --qbed ath.bed \
  --sbed aly.bed \
  -n 10 \
  --dist 20

# 3. Rescue nearby raw hits within strict Manhattan distance < 10
synten liftover results/ath.aly.last.zst sweep/ath.aly.anchors \
  --qbed ath.bed \
  --sbed aly.bed \
  --dist 10

# 4. Filter blocks by minimum gene span and emit a .simple table for plotting
synten screen sweep/ath.aly.lifted.anchors sweep/ath.aly.screened.anchors \
  --qbed ath.bed \
  --sbed aly.bed \
  --minspan 30 \
  --simple
```

Control output compression with `--compress`:

| Mode | `.last` and `.last.filtered` | `.anchors`, `.simple`, `.blocks`, `.ortholog`, `.rbh` |
|---|---|---|
| `auto` (default) | Streaming `zstd` (`.zst`, ~3× smaller) | Plain text |
| `zst` | Streaming `zstd` (`.zst`) | Plain text |
| `gz` | Streaming `gzip` (`.gz`) | Plain text |
| `none` (default under `--jcvi-compat`) | Plain text | Plain text |
