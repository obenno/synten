---
title: Quickstart
description: Run your first pairwise synteny analysis with synten in under five minutes using either live LAST alignment or offline saved-hit mode.
---

Run your first synteny workflow using either **live LAST alignment** (starting from FASTA + BED files) or **offline saved-hit mode** (starting from an existing `.last`, `.last.zst`, or `.last.gz` alignment table with zero aligner binaries required).

## Prerequisites

- `synten` available via either published distribution channel (see [Installation](/synten/getting-started/installation/)):
  - **Standalone CLI (from GitHub Releases):** `synten` extracted from `synten-<version>-<target>.tar.gz` (run `synten ...` or `./synten-<version>-<target>/bin/synten ...`).
  - **npm package:** installed globally (`npm install -g @axonflux/synten` → run `synten ...`) or invoked directly without global install (`npx @axonflux/synten ...`). Every command below accepts `npx @axonflux/synten` in place of `synten` and produces byte-identical outputs.
- For **live LAST alignment**: bundled or external `lastdb`/`lastal`, plus paired 6-column BED (`<species>.bed`) and FASTA (`<species>.pep` for proteins or `<species>.cds` for coding sequences) files whose gene IDs match column 4 of the BED files.
- For **offline saved-hit mode**: `<A>.bed`, `<B>.bed`, and `<A>.<B>.last` (plain text, `.zst`, or `.gz`).

## Mode A: Live LAST pairwise synteny (protein mode)

This minimal self-contained example creates two tiny 6-gene synthetic proteomes (`Q` and `S`), runs live LAST alignment, filters hits, clusters synteny blocks, and lifts nearby anchors.

1. Create a working directory with sample BED and protein FASTA files:

   ```bash
   mkdir -p synten-quickstart && cd synten-quickstart

   cat > Q.bed <<'EOF'
   chrQ1	100	500	Q1	0	+
   chrQ1	1100	1500	Q2	0	+
   chrQ1	2100	2500	Q3	0	+
   chrQ1	3100	3500	Q4	0	+
   chrQ1	4100	4500	Q5	0	+
   chrQ1	5100	5500	Q6	0	+
   EOF

   cat > S.bed <<'EOF'
   chrS1	100	500	S1	0	+
   chrS1	1100	1500	S2	0	+
   chrS1	2100	2500	S3	0	+
   chrS1	3100	3500	S4	0	+
   chrS1	4100	4500	S5	0	+
   chrS1	5100	5500	S6	0	+
   EOF

   cat > Q.pep <<'EOF'
   >Q1
   MKTAYIAKQRQISFVKSHFSRQLEERLGLIEVQAPILSRVGDGTQDNLSGAEKAVQVKVKALPDAQFEVVHSLAKWKRQ
   >Q2
   MNIFEMLRIDEGLRLKIYKDTEGYYTIGIGHLLTKSPSLNAAKSELDKAIGRNTNGVITKDEAEKLFNQDVDAAVRGI
   >Q3
   MVLSPADKTNVKAAWGKVGAHAGEYGAEALERMFLSFPTTKTYFPHFDLSHGSAQVKGHGKKVADALTNAVAHVDDMP
   >Q4
   MAIGTKKVAVIGAGVSGLISLKCCVDEGLEPTCFERTEDIGGVWRFKENVEDGRASIYQSVVTNTSKEMSCFSDFPMP
   >Q5
   MSHHWGYGKHNGPEHWHKDFPIAKGERQSPVDIDTHTAKYDPSLKPLSVSYDQATSLRILNNGHAFNVEFDDSQDKAV
   >Q6
   MGKVKVGVNGFGRIGRLVTRAAFNSGKVDIVAINDPFIDLNYMVYMFQYDSTHGKFHGTVKAENGKLVINGNPITIFQ
   EOF

   cat > S.pep <<'EOF'
   >S1
   MKTAYIAKQRQISFVKSHFSRQLEERLGLIEVQAPILSRVGDGTQDNLSGAEKAVQVKVKALPDAQFEVVHSLAKWKRQ
   >S2
   MNIFEMLRIDEGLRLKIYKDTEGYYTIGIGHLLTKSPSLNAAKSELDKAIGRNTNGVITKDEAEKLFNQDVDAAVRGI
   >S3
   MVLSPADKTNVKAAWGKVGAHAGEYGAEALERMFLSFPTTKTYFPHFDLSHGSAQVKGHGKKVADALTNAVAHVDDMP
   >S4
   MAIGTKKVAVIGAGVSGLISLKCCVDEGLEPTCFERTEDIGGVWRFKENVEDGRASIYQSVVTNTSKEMSCFSDFPMP
   >S5
   MSHHWGYGKHNGPEHWHKDFPIAKGERQSPVDIDTHTAKYDPSLKPLSVSYDQATSLRILNNGHAFNVEFDDSQDKAV
   >S6
   MGKVKVGVNGFGRIGRLVTRAAFNSGKVDIVAINDPFIDLNYMVYMFQYDSTHGKFHGTVKAENGKLVINGNPITIFQ
   EOF
   ```

2. Run `synten ortholog` in protein mode:

   ```bash
   synten ortholog Q S --dbtype prot --cpus 2 --out-dir out
   ```

   For coding DNA sequences (`.cds`), pass `--dbtype nucl` (or `--mode cds`) instead of `--dbtype prot`.

3. Inspect the generated outputs and summary statistics:

   ```bash
   ls -lh out/
   synten summary out/Q.S.lifted.anchors
   ```

   `out/` contains `Q.S.last.zst` (raw alignments), `Q.S.last.filtered.zst` (filtered hits), `Q.S.anchors` (seed synteny blocks), and `Q.S.lifted.anchors` (rescued synteny blocks).

4. Generate a 6-column simplified block table and per-genome syntenic depth:

   ```bash
   synten simple out/Q.S.lifted.anchors --qbed Q.bed --sbed S.bed
   synten depth out/Q.S.lifted.anchors --qbed Q.bed --sbed S.bed
   ```

   Expected `out/Q.S.lifted.anchors.simple` content (canonical header):

   ```text
   StartGeneA	EndGeneA	StartGeneB	EndGeneB	Score	Orientation
   Q1	Q6	S1	S6	6	+
   ```

## Mode B: Offline saved-hit mode (zero LAST required)

If `<A>.<B>.last`, `<A>.<B>.last.zst`, or `<A>.<B>.last.gz` already exists in the working directory or `--out-dir`, `synten ortholog` reuses that alignment file automatically without calling `lastdb` or `lastal` and without requiring `--dbtype`.

```bash
# Reuses existing A.B.last, A.B.last.zst, or A.B.last.gz automatically
synten ortholog A B --out-dir out

# Add 1:1 QUOTA-ALIGN screening on the same saved alignments
synten ortholog A B --quota 1:1 --out-dir out

# Or run the full bidirectional 1:1 ortholog + RBH pipeline
synten ortholog A B --full --out-dir out
```

To verify that offline mode never invokes external binaries, run with an empty `PATH`:

```bash
PATH="" /path/to/synten ortholog A B --out-dir out
```

## Common next steps

- Run self-comparisons, polyploid `QUOTA-ALIGN` screening, and full ortholog projection in [Pairwise & Self Synteny](/synten/guides/pairwise-and-self-synteny/).
- Translate existing Python JCVI scripts in [Migrating from JCVI MCscan](/synten/guides/jcvi-migration/).
- Inspect every flag and default value in [CLI Reference](/synten/reference/cli/) and every output column in [Input & Output Formats](/synten/reference/formats/).
