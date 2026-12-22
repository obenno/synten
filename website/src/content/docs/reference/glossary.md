---
title: Glossary
description: Canonical comparative-genomics terminology used consistently across synten commands, output formats, and documentation.
---

This glossary defines the canonical comparative-genomics terms used across `synten` commands, file formats, and documentation.

## Genomes and homology evidence

### Gene

An annotated genomic locus on a chromosome or scaffold, uniquely identified within a genome by its canonical identifier in column 4 of a BED file.

### Gene Rank

The ordinal position of a Gene across its genome when ordered naturally by chromosome (`seqid`) and genomic start coordinate.

### Raw Hit

An individual pairwise sequence alignment between a query identifier and a subject identifier in a `.last` BlastTab table before identifier normalization or filtering.

### Filtered Hit

A normalized, deduplicated, tandem-collapsed gene pair retained by `blastfilter` as candidate homology evidence for synteny detection.

### Tandem Cluster

A set of closely spaced genes on the same chromosome (within `--tandem_Nmax` ranks) sharing a common homologous partner in the compared genome.

### Representative

The single Gene elected from a Tandem Cluster—by longest genomic span (`end - start`)—to stand for all members of that cluster during synteny detection.

## Synteny and projection

### Self Comparison

A comparison of a genome against itself (`A == B` or `--self`) to detect paralogous synteny blocks from whole-genome duplications while excluding self-hits (`--self_remove`) and near-diagonal intra-chromosomal matches (`--intrabound`).

### Quota Ratio

The expected subgenome multiplicity ratio `qa:qb` between query genome A and subject genome B passed to `synten quota`, constraining each locus in A to at most `qb` retained blocks and each locus in B to at most `qa` retained blocks.

### Anchor

A homologous gene pair assigned to a Synteny Block, carrying provenance indicating whether it was found during initial clustering (`Scanned`, plain score) or rescued afterward during `liftover` (`Lifted`, score with `L` suffix).

### Synteny Block

A collinear cluster of Anchors linking a segment of one chromosome to a segment of another chromosome, delimited by `###` in `.anchors` files.

### Track

A non-overlapping one-to-one sequence of syntenic genes projected onto a pivot reference genome by `synten mcscan`.

### Projection Slot

A single reference-gene position within a Track (`.blocks` or `.ortholog`), holding either a syntenic counterpart Gene, a gap (`.`), or a Recruited Ortholog.

### Recruited Ortholog

A strict reciprocal-best-hit Gene (`cscore > 0.9999`) placed into an otherwise empty Projection Slot during `ortholog --full`.
