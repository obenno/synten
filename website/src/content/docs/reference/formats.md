---
title: Input & Output Formats
description: Exact column schemas, coordinate conventions, verbatim examples, provenance JSON fields, and citations for every synten input and output format.
---

Every file consumed or written by `synten` uses standard tab-separated text (or transparent streaming `.zst`/`.gz` compression detected automatically from magic bytes). This reference defines exact column schemas, coordinate conventions, missing-value markers, and verbatim examples.

## Input formats

### Gene BED (`.bed`)

6-column tab-separated genomic intervals representing annotated genes (one primary transcript per gene recommended).

| Col | Field | Convention |
|---:|---|---|
| 1 | `seqid` | Chromosome or scaffold name (sorted naturally: `Chr1`, `Chr2`, ..., `Chr10`). |
| 2 | `start` | 0-based inclusive start coordinate (integer). |
| 3 | `end` | 0-based exclusive end coordinate (integer; genomic span is `end - start`). |
| 4 | `name` | Unique canonical Gene identifier. Duplicate IDs raise an error by default (last entry wins under `--jcvi-compat`). |
| 5 | `score` | Numeric score (typically `0`, preserved/unused by ranking). |
| 6 | `strand` | `+` or `-`. |

Example (`A.bed`):

```text
Chr1	5000	6500	A1g01	0	+
Chr1	10000	11500	A1g02	0	+
Chr1	15000	16500	A1g03	0	+
```

### Sequence FASTA (`.pep` / `.cds`)

Standard FASTA records whose header token (before the first whitespace) matches column 4 of `<species>.bed` (or matches after default ID normalization stripping `|...` and single-character `.N` suffixes unless `--no_strip_names` is set). Protein mode (`--dbtype prot`) reads `.pep`; CDS mode (`--dbtype nucl`) reads `.cds`.

### Raw BlastTab alignments (`.last`, `.last.zst`, `.last.gz`)

Standard 12-column BLAST tabular format (`lastal -f BlastTab`). Comment lines starting with `#` and blank lines are skipped cleanly; arbitrary-length gene identifiers and columns 3–12 are preserved verbatim.

| Col | Field | Description |
|---:|---|---|
| 1 | `qseqid` | Query gene identifier |
| 2 | `sseqid` | Subject gene identifier |
| 3 | `pctid` | Percent sequence identity |
| 4 | `hitlen` | Alignment length |
| 5 | `nmismatch` | Number of mismatches |
| 6 | `ngaps` | Number of gap openings |
| 7 | `qstart` | 1-based query alignment start |
| 8 | `qend` | 1-based query alignment end |
| 9 | `sstart` | 1-based subject alignment start |
| 10 | `send` | 1-based subject alignment end |
| 11 | `evalue` | Expect value (filtered strictly by `< 1e-10`) |
| 12 | `score` | Bit score (floating point) |

Example (`A.B.last`):

```text
# LAST synthetic cross_small fixture
A1g01.1	B1g01.1	92.50	200	15	0	1	200	1	200	1e-60	500
A1g02.1|iso	B1g02.1|iso	93.00	200	14	0	1	200	1	200	1e-62	520
A1g03	B1g03	90.00	190	19	0	1	190	1	190	1e-40	480
```

## Output formats

### Filtered hits (`.last.filtered` / `.last.filtered.zst`)

Same 12-column BlastTab schema after ID normalization, optional self pre-filtering, 2-pass strict C-score filtering (`score / max(best_q, best_s) > cscore`), best-HSP deduplication, and tandem cluster collapse to longest-span Representatives.

### Synteny anchors (`.anchors` and `.lifted.anchors`)

Block-delimited 3-column tab-separated records. Each Synteny Block begins with a `###` separator line followed by one `<query_gene>\t<subject_gene>\t<score>` row per Anchor.

| Field | Semantics |
|---|---|
| `###` | Delimiter starting a new Synteny Block (0-based block index matches `--ids` and `.1x1` output). |
| Col 1 | Query Gene identifier. |
| Col 2 | Subject Gene identifier. |
| Col 3 | Bit score string; an `L` suffix (e.g., `480L`) marks an Anchor rescued during `liftover` (`Lifted`), while unsuffixed scores mark `Scanned` seed anchors. |

Example (`A.B.lifted.anchors`):

```text
###
A1g01	B1g01	500
A1g02	B1g02	520
A1g04	B1g03	490
A1g06	B1g06	530
A1g03	B1g03	480L
A1g09	B1g09	250L
###
A1g01	B2g01	400
A1g06	B2g03	420
```

### QUOTA-ALIGN block index (`.<qa>x<qb>`, e.g. `.1x1`)

Single comma-separated line of sorted 0-based Synteny Block indices retained by `synten quota`:

```text
0,2,3
```

When `--screen` is passed, retained blocks are also written to `<prefix>.<qa>x<qb>.anchors`.

### Projected tracks (`.blocks`) and recruited orthologs (`.ortholog`)

Tab-separated matrix with one row per pivot-genome Gene (ordered by Gene Rank in the pivot `.bed`). Column 1 is the pivot Gene; columns `2..N` hold each projected Track's Projection Slot: either a matched counterpart Gene identifier or `.` for an empty gap. In `.ortholog` (produced by `ortholog --full`), empty `.` slots are filled with a strict Recruited Ortholog from `.rbh` marked with a trailing prime (`'`, e.g., `B1g25'`) so synteny-backed orthologs and RBH-recruited orthologs remain distinguishable.

Example (`A.B.ortholog`):

```text
A1g01	B1g01
A1g02	B1g02
A1g03	B1g03
A1g05	.
A10g06	B1g25'
```

### Strict reciprocal best hits (`.rbh` / `.cscore`)

3-column tab-separated file (`<query_gene>\t<subject_gene>\t<cscore>` formatted to 2 decimal places) listing pairs satisfying `score / max(best_q, best_s) > cutoff` (default `0.9999`):

```text
A10g01	B10g01	1.00
A1g01	B1g01	1.00
A1g02	B1g02	1.00
```

### Simplified blocks (`.simple`)

6-column tab-separated summary of each Synteny Block, commonly used as input to macrosynteny karyotype and ribbon plotters.

| Col | Canonical header | `--jcvi-compat` header | Value semantics |
|---:|---|---|---|
| 1 | `StartGeneA` | `StartGeneA` | Lowest-rank query gene in the block |
| 2 | `EndGeneA` | `EndGeneA` | Highest-rank query gene in the block |
| 3 | `StartGeneB` | `StartGeneB` | Lowest-rank subject gene in the block |
| 4 | `EndGeneB` | `EndGeneB` | Highest-rank subject gene in the block |
| 5 | `Score` | `Orientation` *(JCVI quirk)* | Block anchor count / span integer |
| 6 | `Orientation` | `Score` *(JCVI quirk)* | `+` (collinear, OLS slope `>= 0`) or `-` (inverted, OLS slope `< 0`) |

Canonical example (`A.B.simple`):

```text
StartGeneA	EndGeneA	StartGeneB	EndGeneB	Score	Orientation
A1g01	A1g17	B1g01	B1g17	17	+
A2g01	A2g05	B2g12	B2g18	5	-
```

### Per-gene syntenic depth (`--depthfile`)

2-column tab-separated table (`<gene_id>\t<depth>`) computed over half-open Gene Rank intervals `[min_rank, max_rank)`. Cross-species runs emit all query genes followed by all subject genes; Self Comparison runs emit each genome gene once.

### Live alignment provenance JSON (`--provenance <PATH>`)

RFC 8259 JSON emitted during live LAST runs recording exact aligner binaries, arguments, BLAKE3 target hash, and cache hit status:

```json
{
  "synten_version": "0.1.0",
  "mode": "prot",
  "query_fasta": "gmax.pep",
  "subject_fasta": "mtru.pep",
  "target_blake3": "a0dbe640dd964160935a6e34787312094e91a0ca5d3c64424fe4506835e50754",
  "lastdb_path": "/path/to/bin/lastdb",
  "lastal_path": "/path/to/bin/lastal",
  "lastdb_version": "lastdb 1655",
  "lastal_version": "lastal 1655",
  "lastdb_args": ["-p", "/cache/key/db", "mtru.pep"],
  "lastal_args": ["-u", "0", "-i3G", "-f", "BlastTab", "-P", "16", "/cache/key/db", "gmax.pep"],
  "cache_key": "...",
  "cache_dir": "/home/user/.cache/synten/last",
  "cache_hit": false,
  "cpus": 16,
  "output_path": "results/gmax.mtru.last.zst"
}
```

## Citations and specifications

When publishing results produced with `synten`, cite the underlying comparative-genomics methods and aligner alongside `synten`:

- **JCVI / MCscan:** Tang, H., Krishnakumar, V., Zeng, X., Xu, Z., Taranto, A., Lomas, J. S., Zhang, Y., Huang, Y., Wang, Y., Yim, W. C., Zhang, J., & Zhang, X. (2024). JCVI: A versatile toolkit for comparative genomics analysis. *iMeta*, 3(4), e211. DOI: [`10.1002/imt2.211`](https://doi.org/10.1002/imt2.211) (pinned reference oracle: [`tanghaibao/jcvi@90e3811`](https://github.com/tanghaibao/jcvi/commit/90e3811f7c04293689b52be61be31d379806031e)).
- **QUOTA-ALIGN:** Tang, H., Lyons, E., Pedersen, B., Schnable, J. C., Paterson, A. H., & Freeling, M. (2011). Screening synteny blocks in pairwise genome comparisons through integer programming. *BMC Bioinformatics*, 12, 102. DOI: [`10.1186/1471-2105-12-102`](https://doi.org/10.1186/1471-2105-12-102).
- **LAST Aligner:** Kiełbasa, S. M., Wan, R., Sato, K., Horton, P., & Frith, M. C. (2011). Adaptive seeds tame genomic sequence comparison. *Genome Research*, 21(3), 487–493. DOI: [`10.1101/gr.113985.110`](https://doi.org/10.1101/gr.113985.110) (pinned upstream source: [`mcfrith/last@7485309`](https://gitlab.com/mcfrith/last/-/commit/74853097e479949c45736906b87b1ec9b1bd14a2), `v1655`).
