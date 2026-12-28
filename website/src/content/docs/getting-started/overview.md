---
title: Overview & Scope
description: Learn what synten does, its validated comparative-genomics scope, execution modes, install channels, and end-to-end synteny pipeline architecture.
---

`synten` is a native Rust reimplementation of JCVI's `MCscan` (`jcvi.compara`) comparative-genomics synteny module—covering pairwise synteny detection, `QUOTA-ALIGN` block screening, and bidirectional ortholog projection. Bioinformatics analysts use `synten` to detect collinear synteny blocks between species or within a polyploid genome, and pipeline authors use `synten` as a drop-in replacement for Python `jcvi.compara` scripts with no Python runtime dependency.

> **Research use notice:** `synten` is intended for comparative-genomics research and genome annotation analysis. `synten` is not validated for clinical diagnostics or medical decision-making.

## Scope and qualification boundaries

The table below defines what `synten` validates and supports versus workflows that remain outside scope.

| Capability | Status | Scope details |
|---|---|---|
| Pairwise cross-species synteny (`prot` and `nucl`/CDS) | Validated | Verified byte-exact against `tanghaibao/jcvi@90e3811` on deterministic fixtures, *Arabidopsis* CDS (`27.6K × 32.7K`), and legume proteomes (`55.9K × 44.5K`). |
| Self-comparison (WGD / paleopolyploidy) | Validated | Supports inline self-hit pre-filtering (`pctid >= 98`, `evalue <= 0.01`), upper-triangle folding, diagonal-40 exclusion, and `--intrabound` filtering. |
| `QUOTA-ALIGN` block screening (`1:1`, `2:1`, `2:2`, `qa:qb`) | Validated | Solved to provable global optimality by an exact pure-Rust binary integer programming solver (`--quota qa:qb`). |
| Bidirectional 1:1 ortholog projection & RBH recruitment | Validated | Iterative weighted interval DP (`mcscan`), strict reciprocal best hits (`cscore`), and merged `.ortholog` tables (`ortholog --full`). |
| Offline saved-hit execution (`.last`, `.last.zst`, `.last.gz`) | Validated | Runs all downstream stages with zero external LAST binaries installed and transparent magic-byte decompression. |
| JCVI `MCscan` drop-in CLI (`catalog ortholog`, `synteny ...`) | Validated | Accepts both nested JCVI subcommands and flat aliases (`ortholog`, `scan`, `liftover`, `simple`), plus snake_case and kebab-case flags. |
| Dotplots, karyotype plots, and graphics rendering | Out of scope | Plotting is intentionally omitted so `synten` stays headless and lightweight. `--no_dotplot` is accepted as a no-op; feed `.simple` and `.anchors` into downstream plotting tools. |
| `MCScanX` algorithm compatibility | Out of scope | `synten` implements JCVI `MCscan` (`jcvi.compara`), not the distinct `MCScanX` scoring/chaining algorithm. |
| Native Windows x64 LAST bundling | Validated (`v0.2.0+`) | Prebuilt `.zip` archives and `@axonflux/synten-win32-x64` bundle statically linked `synten.exe`, `lastdb.exe`, and `lastal.exe` (Windows 10/11 built-in UCRT only; Windows ARM64 via Prism/WSL2/Cargo). |

## Choose an execution mode

`synten` supports two complementary execution modes depending on whether pairwise LAST alignments already exist.

```mermaid
flowchart TD
  Start["Have saved<br/>A.B.last / .zst / .gz?"]
  Start -->|Yes| Offline["Offline saved-hit mode<br/>Zero LAST binaries needed"]
  Start -->|No| Live["Live LAST mode<br/>Requires --dbtype prot or nucl"]
  Offline --> Reuse["synten ortholog A B<br/>Reuses saved alignments"]
  Live --> Align["Runs lastdb + lastal<br/>BLAKE3 index cache"]
  Align --> Filter["blastfilter -> scan -> liftover"]
  Reuse --> Filter
  Filter --> Screen["Optional: --quota qa:qb<br/>or --full orthologs"]
```

- **Live LAST mode** runs when no saved `<A>.<B>.last[.zst|.gz]` file exists (or when `--force-align` is passed). Live mode requires an explicit molecule type (`--dbtype prot|nucl` or `--mode protein|cds`), caches `lastdb` indexes by content-addressed BLAKE3 hash, and streams `lastal` output directly to disk.
- **Offline saved-hit mode** runs whenever `<A>.<B>.last`, `<A>.<B>.last.zst`, or `<A>.<B>.last.gz` is present (or when invoking individual downstream subcommands). Offline mode requires zero LAST executables on the machine and always recomputes Rust downstream stages cleanly.

## Supported platforms and install channels

Choose the distribution channel that matches your operating system and licensing policy. See [Installation](/synten/getting-started/installation/) for step-by-step commands.

| Channel | Targets | Bundles LAST `v1655` | License scope | Best for |
|---|---|---|---|---|
| **npm** (`npx @axonflux/synten` / `npm i -g @axonflux/synten`) | Linux `x64`/`arm64`, macOS `x64`/`arm64`, Windows `x64` (`v0.2.0+`) | Yes (via platform `optionalDependencies`) | `MIT OR Apache-2.0` + `GPL-3.0-or-later` aggregate | Turnkey CLI install on workstations and Node-based workflows |
| **Standalone CLI archives** (GitHub Releases) | Linux `x64`/`arm64`, macOS `x64`/`arm64` (`.tar.gz`), Windows `x64` (`.zip`, `v0.2.0+`) | Yes (`bin/lastdb[.exe]`, `bin/lastal[.exe]`) | `MIT OR Apache-2.0` + `GPL-3.0-or-later` aggregate | HPC clusters, containers, air-gapped servers, no Node/Rust required |
| **Cargo Git build** (`cargo install --git ...`) | Linux, macOS, Windows (Rust `>= 1.85`) | No (external LAST or offline mode) | Pure `MIT OR Apache-2.0` (0 GPL files) | Pure-Rust environments, Windows native offline mode, custom LAST versions |

## End-to-end synteny pipeline architecture

Every stage reads standard JCVI-compatible plain text or transparently compressed `.zst`/`.gz` files, keeping disk usage small while preserving full intermediate reproducibility.

```mermaid
flowchart TD
  Inputs["FASTA (.pep / .cds)<br/>+ Gene BED (.bed)"] --> Last["External LAST v1655<br/>lastdb + lastal"]
  Last --> Raw["Raw Hits<br/>A.B.last.zst"]
  Raw --> Flt["blastfilter<br/>C-score + tandem collapse"]
  Flt --> Scn["synteny scan<br/>2D union-find blocks"]
  Scn --> Lft["synteny liftover<br/>L1 nearest-anchor rescue"]
  Raw -.-> Lft
  Lft --> Down["Downstream Stages<br/>quota / mcscan / cscore<br/>screen / simple / depth"]
  Raw -.-> Down
```

## Core design principles

- **Clean canonical defaults with opt-in compatibility:** By default, `synten` fixes known JCVI quirks (such as `--full` ignoring `-n` and `--liftover_dist`, swapped `.simple` column headers, and crashing on zero anchors). Passing `--jcvi-compat` reproduces JCVI `90e3811` behavior byte-for-byte when diffing against legacy outputs. See [Migrating from JCVI MCscan](/synten/guides/jcvi-migration/).
- **Streaming disk-spooled replay:** Raw BlastTab alignments are streamed in O(max line) memory with arbitrary-length gene identifiers and transparent `.zst`/`.gz` decompression. The default `--compress auto` writes fast streaming `zstd` for bulky `.last` and `.last.filtered` tables (saving ~66% disk space) while leaving compact `.anchors`, `.simple`, `.blocks`, and `.ortholog` files as plain text.
- **Strict subprocess licensing boundary:** All `synten` Rust code is independently written under `MIT OR Apache-2.0`. Upstream LAST (`GPL-3.0-or-later`) is invoked solely as external OS subprocesses (`lastdb` and `lastal`) with zero C/C++ FFI or linking. See [Licensing & GPL Compliance](/synten/reference/licensing/).

## Attribution and upstream credits

`synten` builds directly on the algorithms, CLI conventions, and reference behavior of open-source comparative-genomics tools:

- **JCVI / MCscan (`tanghaibao/jcvi`, `BSD-2-Clause`):** `synten`'s synteny detection, liftover rescue, `QUOTA-ALIGN` screening, track projection, and CLI surface are modeled on and validated against [JCVI (`jcvi.compara`)](https://github.com/tanghaibao/jcvi) (pinned reference commit [`90e3811`](https://github.com/tanghaibao/jcvi/commit/90e3811f7c04293689b52be61be31d379806031e); Tang et al., *iMeta* 2024, [`10.1002/imt2.211`](https://doi.org/10.1002/imt2.211)) and `QUOTA-ALIGN` (Tang et al., *BMC Bioinformatics* 2011, [`10.1186/1471-2105-12-102`](https://doi.org/10.1186/1471-2105-12-102)). `synten` is an independent Rust implementation and is not endorsed by or affiliated with the JCVI authors.
- **LAST (`mcfrith/last`, `GPL-3.0-or-later`):** Live sequence alignment invokes upstream [LAST](https://gitlab.com/mcfrith/last) (`lastdb` and `lastal`, pinned `v1655` commit [`7485309`](https://gitlab.com/mcfrith/last/-/commit/74853097e479949c45736906b87b1ec9b1bd14a2), with minimal `#ifdef _WIN32` portability patches for Windows builds; Kiełbasa et al., *Genome Research* 2011, [`10.1101/gr.113985.110`](https://doi.org/10.1101/gr.113985.110)).

See [Citations and specifications](/synten/reference/formats/#citations-and-specifications) for complete citation entries and [Licensing & GPL Compliance](/synten/reference/licensing/) for redistribution details.
