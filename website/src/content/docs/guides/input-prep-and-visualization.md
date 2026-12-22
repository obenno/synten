---
title: Input Prep, Multi-Species & Visualization
description: Prepare primary-isoform BED and FASTA files from GFF3, project multi-species blocks with mcscan, and visualize synten outputs in JBrowse2 or JCVI.
---

This guide covers three workflows surrounding core synteny detection: preparing clean primary-isoform BED and FASTA inputs from GFF3 annotations, projecting three or more genomes onto a shared pivot with `synten mcscan`, and handing off headless `synten` outputs to downstream visualization tools.

## Prepare primary-isoform BED and FASTA inputs

`synten` requires paired `<species>.bed` and `<species>.pep` (or `<species>.cds`) files whose gene identifiers match between BED column 4 and the first whitespace-delimited token of each FASTA header.

### Why primary-isoform filtering matters

Genome annotations from Ensembl Plants, NCBI RefSeq, or Phytozome frequently contain multiple alternative splice isoforms per locus. Because `synten` (like JCVI `MCscan`) operates on ordered gene ranks rather than locus models, extra isoforms at the same genomic locus look like local tandem duplicates. A few isoforms are harmlessly collapsed by `--tandem_Nmax` (default `10`), but heavily alternatively spliced loci can inflate local rank counts and break the default 20-gene synteny clustering window (`--dist 20`).

Keep **one primary (longest) transcript per gene** before running `synten`.

### Convert GFF3 to 6-column BED

If `jcvi` is already installed for format conversion, extract one primary isoform per gene directly:

```bash
python -m jcvi.formats.gff bed --type=mRNA --key=Name --primary_only genome.gff3.gz -o species.bed
python -m jcvi.formats.fasta format genome.cds.fa.gz species.cds
```

Without `jcvi`, extract `mRNA` (or `gene`) features from GFF3 with standard `awk` (converting GFF3 1-based inclusive start coordinates to BED 0-based half-open coordinates) and verify that every FASTA header exists in the BED file:

```bash
# Convert GFF3 mRNA records to 6-column BED (adjust key=ID or Name to match FASTA headers)
zcat genome.gff3.gz | awk -F'\t' '
  !/^#/ && $3 == "mRNA" {
    if (match($9, /ID=([^;]+)/, m)) {
      start = ($4 > 0 ? $4 - 1 : 0)
      print $1 "\t" start "\t" $5 "\t" m[1] "\t0\t" $7
    }
  }
' > species.bed

# Sanity check: count matching IDs between FASTA headers and BED column 4
comm -12 \
  <(awk '{print $4}' species.bed | sort -u) \
  <(grep '^>' species.pep | sed 's/^>//; s/[[:space:]].*//' | sort -u) \
  | wc -l
```

If gene IDs contain transcript suffixes such as `.1` or `.2` (for example `AT1G01010.1`) that appear in both the BED and FASTA files, pass `--no_strip_names` when running `synten` so those suffixes are preserved consistently across all stages.

## Project multiple genomes onto a shared pivot (`mcscan`)

To compare three or more species in a single microsynteny table anchored to one reference genome (for example, projecting both `peach` and `cacao` onto `grape`), run pairwise `synten ortholog` against the pivot genome, then project each `.lifted.anchors` file onto the pivot `.bed` with `synten mcscan`:

```bash
# 1. Run pairwise synteny against the shared pivot genome (grape)
synten ortholog grape peach --dbtype nucl --no_strip_names --cscore 0.99 --out-dir multi
synten ortholog grape cacao --dbtype nucl --no_strip_names --cscore 0.99 --out-dir multi

# 2. Project each pair onto grape.bed (--iter=1 keeps 1:1 best track; use --iter=2 for 2:1 polyploids)
synten mcscan grape.bed multi/grape.peach.lifted.anchors --iter 1 -o multi/grape.peach.i1.blocks
synten mcscan grape.bed multi/grape.cacao.lifted.anchors --iter 1 -o multi/grape.cacao.i1.blocks

# 3. Combine projected tracks into one multi-species block table anchored on grape
paste multi/grape.peach.i1.blocks <(cut -f2- multi/grape.cacao.i1.blocks) > multi/grape.peach.cacao.blocks
```

Each row in `grape.peach.cacao.blocks` lists `<grape_gene>\t<peach_gene_or_.>\t<cacao_gene_or_.>` ordered by pivot Gene Rank. Use `--iter 2` (or higher) whenever the subject genome experienced a whole-genome duplication relative to the pivot genome and you want both paralogous subgenome tracks preserved as separate columns.

## Visualize `synten` outputs

`synten` intentionally omits plotting so it stays headless, fast, and dependency-free (`--no_dotplot` is accepted as a silent no-op). All `synten` output files use standard JCVI formats that load directly into external visualization tools:

| Plot / Viewer | Input file from `synten` | Command to produce input | Downstream visualization step |
|---|---|---|---|
| **JBrowse2** (interactive synteny browser) | `.anchors` or `.lifted.anchors` | `synten ortholog A B --dbtype prot` | Load `A.B.lifted.anchors` directly as a JBrowse2 MCScan `.anchors` synteny track alongside `A.bed` and `B.bed`. |
| **Macrosynteny karyotype** (`jcvi.graphics.karyotype` or `ShinySyn`) | `.anchors.simple` + `.bed` | `synten screen A.B.anchors A.B.anchors.new --minspan 30 --simple` | Reference `A.B.anchors.simple` in your `layout` file (`e, 0, 1, A.B.anchors.simple`) and run `python -m jcvi.graphics.karyotype seqids layout` (or import into ShinySyn). |
| **Pairwise dot plot** (`jcvi.graphics.dotplot`) | `.anchors` or `.lifted.anchors` | `synten ortholog A B --dbtype prot` | Run `python -m jcvi.graphics.dotplot A.B.anchors` (requires `A.bed` and `B.bed` alongside `A.B.anchors`). |
| **Microsynteny region plot** (`jcvi.graphics.synteny`) | `.blocks` + merged `.bed` | `synten mcscan pivot.bed A.B.lifted.anchors --iter 1` | Slice the region of interest from `.blocks` and pass it to `python -m jcvi.graphics.synteny blocks.subset merged.bed layout`. |
