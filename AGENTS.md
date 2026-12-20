# AGENTS.md

`synten` is a native Rust comparative-genomics synteny engine reproducing JCVI's Python `MCscan` (`jcvi.compara`) workflow using upstream LAST (`lastdb` / `lastal`) as external native executables.

## Start Here

- **`DEVELOPMENT.md`** — Read `## STATE` and recent `## LOG` first for current implementation state, active invariants, and open limits.
- **`GLOSSARY.md`** — Canonical domain vocabulary (`Gene`, `Gene Rank`, `Raw Hit`, `Filtered Hit`, `Tandem Cluster`, `Representative`, `Self Comparison`, `Quota Ratio`, `Anchor`, `Synteny Block`, `Track`, `Projection Slot`, `Recruited Ortholog`); use these terms in code and docs.
- **`docs/adr/`** — Architectural decision records (`0001` disk-spooled replay, `0002` canonical defaults + `--jcvi-compat`, `0003` JCVI CLI mimicry + stage recompute).
- **`TARGET.md`** — Consult before designing or modifying pipeline stages:
  - §2 Architecture, CLI mimicry, streaming/replay, and compression contracts
  - §3 Upstream LAST CLI flags, discovery, process hygiene, provenance, and index cache keying
  - §4 Pinned JCVI parity specification (exact thresholds, tie-breakers, edge cases)
  - §5–§7 Milestones (`M0`–`M4`), distribution/licensing, and settled pre-M1 decisions

## Tech Stack

- **Language & MSRV:** Rust (`edition = "2024"`, `rust-version = "1.85"`), dual-licensed `MIT OR Apache-2.0`.
- **Targets:** Internal-first library crate (`src/lib.rs`) + CLI binary (`src/main.rs`); minimal pragmatic dependencies allowed (`clap`, `rayon`, compression, pure-Rust `quota` solver; notify user before adding any optional HiGHS feature).
- **External aligner (live mode only):** Upstream LAST (`mcfrith/last@7485309`, v1655, `GPL-3.0-or-later`), invoked via subprocesses (`lastdb`, `lastal`).
- **Reference oracle:** JCVI `tanghaibao/jcvi@90e3811`.

## Directory & Module Layout

```text
Cargo.toml          Crate manifest & lints
DEVELOPMENT.md      Compact engineering state & reverse-chronological log
TARGET.md           Parity specification, LAST contract, milestones
README.md           Project overview
src/
  main.rs           Thin entry point delegating std::env::args_os() to cli::run
  lib.rs            Crate root exposing the 9 public pipeline modules
  cli.rs            Subcommands, argv parsing, exit codes (exit 2 on invalid args)
  io.rs             BED gene-rank indexing, streaming BlastTab parser, .anchors/.simple/.blocks I/O
  align.rs          lastdb/lastal subprocess adapter, index cache keying, provenance
  filter.rs         ID normalization, self pre-filter, 2-pass C-score, best-HSP dedup, tandem collapse
  scan.rs           Per-chromosome-pair 2D single-linkage union-find synteny clustering
  liftover.rs       Manhattan (L1) nearest-anchor rescue and anchor-block score sync
  quota.rs          1D sweep-line overlap constraints and BIP block screening (QUOTA-ALIGN)
  project.rs        Iterative 1D weighted interval DP track projection and strict RBH recruitment
  report.rs         screen, simple, depth, and summary outputs
```

## Build, Lint & Test Commands

Run before committing any Rust change:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- Format in place: `cargo fmt --all`
- Build / run CLI: `cargo build`, `cargo run -- --help`, `cargo run -- --version`

## Architectural Invariants

- **Offline-first mode:** Saved-hit workflows (`A.B.last`, `.last.zst`, `.last.gz`) must execute with zero LAST binaries installed.
- **Disk-spooled replay & compression:** Share one streaming `BlastTab` parser between saved files and `lastal` stdout with transparent `.zst`/`.gz` decompression. Skip blank/`#` lines, support arbitrary-length IDs, preserve raw IDs/input order/all 12 columns, apply self pre-filtering inline (no `.last.P98L0.inverse` duplicate unless `--jcvi-compat`), and default `--compress auto` to fast streaming `zstd` for bulky `.last`/`.last.filtered` (plain text for small outputs and `--jcvi-compat`).
- **JCVI `MCscan` parity (not `MCScanX`):** Match `TARGET.md` §4 algorithms and strict inequalities (`cscore > 0.7`, `evalue < 1e-10`, `0 < d_L1 < dist`, raw `query == subject` before ID normalization), with clean canonical defaults and `--jcvi-compat` for known JCVI quirks (`docs/adr/0002`). Validate deterministic outputs against pinned JCVI golden fixtures.
- **Licensing boundary:** Keep all Rust code independently written under `MIT OR Apache-2.0`. Invoke `GPL-3.0-or-later` LAST strictly as external subprocesses (never link LAST via C++ FFI).

## Repository Conventions

- **Branching:** `main` is the release branch; `dev` is the shared integration branch. Branch feature work from `dev`, target PRs at `dev`, and merge to `main` only from tested `dev`.
- **Commits:** Use conventional prefixes (`feat:`, `fix:`, `chore:`, `test:`, `docs:`).
- **`DEVELOPMENT.md` updates:** Update `## STATE` and prepend a single-line UTC ISO-8601 `## LOG` entry (following `## META`) in the same change whenever behavior, schemas, contracts, packaging, testing, or workflow changes. Keep under 150 lines; rotate older entries to `docs/dev-log/`.
