# Third-Party Licenses & Licensing Inventory

This document summarizes the license boundaries for `synten`, its Rust crate
dependencies, optionally bundled upstream LAST binaries, and offline test
fixture references.

## 1. `synten` Crate & CLI

- **License:** `MIT OR Apache-2.0`
- **Full texts:** [`LICENSE-MIT`](LICENSE-MIT), [`LICENSE-APACHE`](LICENSE-APACHE)
- **Attribution notice:** [`NOTICE`](NOTICE)
- **Scope:** All Rust code in `src/` and `tests/`, plus thin npm launcher
  scripts and repository build/packaging scripts.

## 2. Rust Crate Dependencies (Permissive)

All direct and transitive Rust crate dependencies locked in `Cargo.lock`
are permissively licensed (zero copyleft/GPL crates linked into the
`synten` binary):

| Direct Dependency | Role | License |
|---|---|---|
| `blake3` (`pure`) | Streaming FASTA & index cache hashing | `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception` |
| `clap` (`derive`) | CLI subcommands and argument parsing | `MIT OR Apache-2.0` |
| `flate2` | Transparent `.gz` decompression/compression | `MIT OR Apache-2.0` |
| `rayon` | Parallel per-chromosome-pair synteny & BIP components | `MIT OR Apache-2.0` |
| `thiserror` | Structured error types | `MIT OR Apache-2.0` |
| `zstd` (`0.14`) | Streaming `.zst` decompression/compression | `BSD-3-Clause` (`zstd-sys`: `BSD-3-Clause AND BSD-2-Clause`) |
| `tempfile` (dev-only) | Isolated test directories | `MIT OR Apache-2.0` |

Transitive dependencies in `Cargo.lock` use compatible permissive licenses:
`MIT`, `Apache-2.0` (including `Apache-2.0 WITH LLVM-exception`),
`BSD-2-Clause`, `BSD-3-Clause`, `Zlib`, `CC0-1.0`, `0BSD`, and
`Unicode-3.0` (`unicode-ident` is `(MIT OR Apache-2.0) AND Unicode-3.0`;
`r-efi` is multi-licensed `MIT OR Apache-2.0 OR LGPL-2.1-or-later`, used
under `MIT OR Apache-2.0`).

Verify the exact locked dependency graph at any time with:

```bash
cargo metadata --format-version 1 --locked
```

## 3. Upstream LAST (`lastdb` / `lastal`) — External / Bundled Subprocess

- **Project:** LAST — Genome-scale sequence comparison (Martin C. Frith)
- **Upstream repository:** `https://gitlab.com/mcfrith/last`
- **Pinned version & commit:** `v1655` (`74853097e479949c45736906b87b1ec9b1bd14a2`)
- **License:** `GPL-3.0-or-later` (GNU General Public License v3.0 or later)
- **Integration boundary:** Invoked strictly as external OS subprocesses
  (`lastdb`, `lastal`). `synten` never compiles, links, or embeds LAST
  source or object code via C/C++ FFI.
- **Distribution separation:**
  - **Cargo (`cargo install synten`):** Pure Rust only; contains **no**
    LAST binaries. Users supply external `lastdb`/`lastal` via `PATH`,
    `SYNTEN_LAST_DIR`, or `--last-dir`, or run offline saved-hit workflows
    without LAST installed.
  - **Standalone archives & npm platform packages:** May bundle compiled
    `lastdb` and `lastal` executables (upstream v1655 with minimal
    `#ifdef _WIN32` portability patches under `scripts/patches/last-1655/`,
    zero codegen change on Linux/macOS) alongside `synten` together with
    `COPYING.GPL-3.0`, `NOTICE`, and unified peer-hosted Corresponding Source
    (`last-1655-source.tar.gz`) + `scripts/build-last.sh`. See
    [`docs/gpl-compliance.md`](docs/gpl-compliance.md) for the full
    redistribution checklist.

## 4. Reference Oracle Attribution (Test Fixtures Only)

- **Project:** JCVI utility libraries (`tanghaibao/jcvi`)
- **Pinned commit:** `90e3811f7c04293689b52be61be31d379806031e`
- **License:** `BSD-2-Clause`
- **Scope:** Used solely offline to generate and verify deterministic
  golden parity test outputs under `tests/fixtures/` (documented in
  `tests/fixtures/MANIFEST.toml`). `synten` is an independent clean-room
  Rust implementation and does not include JCVI source code or require
  Python/JCVI at runtime.
