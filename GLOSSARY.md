# Synten

Comparative genomics synteny detection, block screening, and ortholog projection between pairs of genomes.

## Language

### Genomes & Homology Evidence

**Gene**:
An annotated genomic locus on a chromosome or scaffold, uniquely identified within a genome by its canonical identifier.
_Avoid_: `accn`, `accession`, `feature`

**Gene Rank**:
The ordinal position of a gene across its genome when ordered by chromosome and genomic start coordinate.
_Avoid_: `index`, `ordinal`

**Raw Hit**:
An individual pairwise sequence alignment between a query identifier and a subject identifier before identifier normalization or filtering.
_Avoid_: `blastline`, `match`

**Filtered Hit**:
A normalized, deduplicated, tandem-collapsed gene pair retained as candidate homology evidence for synteny detection.
_Avoid_: `seed`

**Tandem Cluster**:
A set of closely spaced genes on the same chromosome sharing a common homologous partner in the compared genome.
_Avoid_: `tandem array`, `gene group`

**Representative**:
The single gene elected from a tandem cluster—by longest genomic span—to stand for all members of that cluster during synteny detection.
_Avoid_: `mother`, `exemplar`

### Synteny & Projection

**Self Comparison**:
A comparison of a genome against itself to detect paralogous synteny blocks while excluding self-hits and near-diagonal intra-chromosomal matches.
_Avoid_: `self-blast`, `intra-species mode`

**Quota Ratio**:
The expected subgenome multiplicity ratio `qa:qb` between query genome A and subject genome B, constraining each locus in A to at most `qb` retained blocks and each locus in B to at most `qa` retained blocks.
_Avoid_: `depth cap`, `ploidy filter`

**Anchor**:
A homologous gene pair assigned to a synteny block, carrying provenance indicating whether it was found during initial clustering (`Scanned`) or rescued afterward (`Lifted`).
_Avoid_: `lifted pair`, `seed pair`

**Synteny Block**:
A collinear cluster of anchors linking a segment of one chromosome to a segment of another chromosome.
_Avoid_: `cluster`, `collinear block`

**Track**:
A non-overlapping one-to-one sequence of syntenic genes projected onto a reference genome.
_Avoid_: `column`, `alignment track`

**Projection Slot**:
A single reference-gene position within a track, holding either a syntenic counterpart, a gap, or a recruited ortholog.
_Avoid_: `cell`, `block row`

**Recruited Ortholog**:
A strict reciprocal-best-hit gene placed into an otherwise empty projection slot.
_Avoid_: `rescued anchor`, `lifted gene`
