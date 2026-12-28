# synten

A native Rust reimplementation of JCVI's `MCscan` (`jcvi.compara`) comparative-genomics synteny module, using upstream LAST (`lastdb` / `lastal`) as external native executables.

- **Single native engine:** Pure-Rust downstream stages (`blastfilter`, `scan`, `liftover`, `quota`, `mcscan`, `cscore`, `screen`, `simple`, `depth`, `summary`) with streaming `.zst`/`.gz` compression and zero Python runtime.
- **Offline-first:** Saved-hit workflows (`A.B.last`, `.last.zst`, `.last.gz`) run with zero external LAST binaries installed.
- **JCVI `MCscan` parity:** Verified byte-for-byte on deterministic golden fixtures against pinned `tanghaibao/jcvi@90e3811`, with clean canonical defaults and `--jcvi-compat` for bug-for-bug JCVI quirks.

---

## Installation

`synten` is published via **npm** and **GitHub Releases** (standalone CLI archives) for Linux (`x64`, `arm64`), macOS (`x64`, `arm64`), and Windows (`x64`, starting in `v0.2.0`), and can also be built pure-Rust from source via Cargo.

### 1. npm (Linux, macOS & Windows x64)

Run directly via `npx` or install globally:

```bash
npx @axonflux/synten --version
# or
npm install -g @axonflux/synten
synten --version
```

The top-level `@axonflux/synten` npm package is a thin launcher that delegates to a platform-specific optional package (`@axonflux/synten-<os>-<cpu>`) bundling `synten`, `lastdb`, and `lastal` for Linux (`x64`, `arm64`), macOS (`x64`, `arm64`), and Windows (`x64`) with zero install-time network downloads.

### 2. Standalone CLI Archives (GitHub Releases — Linux, macOS & Windows x64)

Download the archive for your platform from [GitHub Releases](https://github.com/obenno/synten/releases) and extract it:

```bash
# Linux / macOS
tar -xzf synten-<version>-<target>.tar.gz
./synten-<version>-<target>/bin/synten --version
```

```powershell
# Windows x64 (PowerShell)
Expand-Archive synten-<version>-x86_64-pc-windows-msvc.zip -DestinationPath .
.\synten-<version>-x86_64-pc-windows-msvc\bin\synten.exe --version
```

Each archive ships `bin/synten[.exe]` alongside bundled `bin/lastdb[.exe]` and `bin/lastal[.exe]` (LAST v1655, `GPL-3.0-or-later`) with zero external runtime dependencies. `synten` automatically discovers sibling `lastdb`/`lastal` executables beside the `synten` binary without modifying `PATH`.

### 3. Build from Source with Cargo (Pure Rust — External LAST)

Build the pure-Rust `synten` binary directly from Git (Rust `>= 1.85`, `MIT OR Apache-2.0`, zero GPL binaries included):

```bash
cargo install --git https://github.com/obenno/synten.git --locked
```

For **live alignment mode**, install upstream LAST (`lastdb` and `lastal`, e.g., v1655) and make it discoverable via `PATH`, `SYNTEN_LAST_DIR`, or `--last-dir <DIR>`. **Offline saved-hit mode** works immediately with zero external binaries.

### Windows SmartScreen & ARM64 Note

- **Windows x64 native bundles** ship unsigned `.exe` binaries verified via `SHA256SUMS.txt` and SLSA provenance (`gh release verify`). If a browser-downloaded `.zip` triggers Windows SmartScreen, unblock the extracted folder in PowerShell (`Get-ChildItem -Recurse .\synten-<version>-x86_64-pc-windows-msvc | Unblock-File`).
- **Windows ARM64** can run the `x64` bundle via Prism emulation, run the Linux archive inside WSL2, or compile pure-Rust `synten` via Cargo.

---

## Quickstart

### Live LAST Pairwise Synteny

Requires `A.bed`, `B.bed`, and `A.pep` / `B.pep` (or `.cds` for `--dbtype nucl`):

```bash
# Protein mode (recommended for plant proteomes)
synten catalog ortholog A B --dbtype prot --cpus 8

# Equivalent flat alias with 1:1 QUOTA-ALIGN screening
synten ortholog A B --mode protein --quota 1:1 --cpus 8

# Full ortholog pipeline (1:1 quota -> liftover -> bidirectional projection -> RBH)
synten ortholog A B --mode protein --full --cpus 8

# Self-comparison (paleopolyploidy / WGD)
synten ortholog A A --mode protein --cpus 8
```

### Offline Saved-Hit Mode (Zero LAST Required)

If `<A>.<B>.last`, `<A>.<B>.last.zst`, or `<A>.<B>.last.gz` is already present in the working directory (or `--out-dir`), `synten` reuses it automatically without invoking LAST or requiring `--dbtype`:

```bash
# Reuses existing A.B.last[.zst|.gz] and runs filter -> scan -> liftover
synten ortholog A B

# Individual downstream stages
synten blastfilter A.B.last --qbed A.bed --sbed B.bed
synten synteny scan A.B.last.filtered A.B.anchors --qbed A.bed --sbed B.bed
synten synteny liftover A.B.last A.B.anchors --qbed A.bed --sbed B.bed
synten quota A.B.lifted.anchors --quota 1:1 --screen
synten synteny simple A.B.lifted.anchors --qbed A.bed --sbed B.bed
synten synteny depth A.B.lifted.anchors --qbed A.bed --sbed B.bed
synten synteny summary A.B.lifted.anchors
```

### LAST Binary Discovery Precedence

When running live alignment, `synten` resolves `lastdb` and `lastal` in strict order:

1. `--last-dir <DIR>` (explicit CLI override; no fallback)
2. `SYNTEN_LAST_DIR` environment variable when set and non-empty (no fallback)
3. Sibling directory of the `synten` executable (only if both executable `lastdb` and `lastal` exist there)
4. System `PATH` lookup

---

## Documentation

- **Documentation website:** [https://obenno.github.io/synten/](https://obenno.github.io/synten/) (includes [CLI Reference](https://obenno.github.io/synten/reference/cli/), [Input & Output Formats](https://obenno.github.io/synten/reference/formats/), [Migrating from JCVI MCscan](https://obenno.github.io/synten/guides/jcvi-migration/), and AI agent endpoints [`/llms.txt`](https://obenno.github.io/synten/llms.txt) / [`/llms-full.txt`](https://obenno.github.io/synten/llms-full.txt))
- Development target & parity specification: [`TARGET.md`](TARGET.md)
- Technical specification: [`docs/spec/synten-v0.1-spec.md`](docs/spec/synten-v0.1-spec.md)
- Domain glossary: [`GLOSSARY.md`](GLOSSARY.md)
- Implementation state & engineering log: [`DEVELOPMENT.md`](DEVELOPMENT.md)

---

## Licensing

- **`synten` Rust engine, CLI, and launcher scripts:** Dual-licensed under [`LICENSE-MIT`](LICENSE-MIT) or [`LICENSE-APACHE`](LICENSE-APACHE) (`MIT OR Apache-2.0`) at your option.
- **Attribution & third-party inventory:** See [`NOTICE`](NOTICE) and [`LICENSES.md`](LICENSES.md).
- **Upstream LAST (`lastdb` / `lastal`):** Licensed under `GPL-3.0-or-later` (`mcfrith/last` v1655, commit `74853097e479949c45736906b87b1ec9b1bd14a2`), invoked solely as external OS subprocesses. Standalone archives and npm platform packages that bundle `lastdb`/`lastal` include `COPYING.GPL-3.0`, `NOTICE`, and peer-hosted Corresponding Source (`last-1655-source.tar.gz`) built via [`scripts/build-last.sh`](scripts/build-last.sh). See [`docs/gpl-compliance.md`](docs/gpl-compliance.md) for the full compliance checklist.
