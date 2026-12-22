---
title: Installation
description: Install synten via standalone Linux and macOS archives, npm packages, or Cargo source builds, and configure LAST binary discovery.
---

Install `synten` using a prebuilt standalone archive, npm, or Cargo. Linux and macOS standalone archives and npm packages bundle compiled upstream LAST `v1655` executables (`lastdb` and `lastal`) so live alignment works immediately without modifying `PATH`.

## Prerequisites by install channel

Verify the prerequisites for your chosen channel before running install commands.

| Channel | Required tools | Network needed | External LAST needed |
|---|---|---|---|
| **Standalone archive** | `curl`, `tar`, `sha256sum` (or `shasum`) | Download archive only | No (bundled) |
| **npm** | Node.js `>= 18` and `npm` | Registry install only (zero postinstall downloads) | No (bundled for Linux/macOS) |
| **Cargo from source** | Rust toolchain `>= 1.85` (`cargo`) | Git/crate fetch | Only for live alignment; zero needed for offline mode |

## Install from standalone release archives (Linux and macOS)

Prebuilt archives are published on [GitHub Releases](https://github.com/obenno/synten/releases) for four native targets:

- `x86_64-unknown-linux-gnu` (Linux x64, `glibc >= 2.35`)
- `aarch64-unknown-linux-gnu` (Linux ARM64, `glibc >= 2.35`)
- `x86_64-apple-darwin` (macOS Intel x64)
- `aarch64-apple-darwin` (macOS Apple Silicon ARM64)

1. Download the archive and `SHA256SUMS.txt` for your target (replace `<version>` and `<target>` with the release version and target triple):

   ```bash
   VERSION="0.1.0"
   TARGET="x86_64-unknown-linux-gnu"
   BASE_URL="https://github.com/obenno/synten/releases/download/v${VERSION}"

   curl -fsSLO "${BASE_URL}/synten-${VERSION}-${TARGET}.tar.gz"
   curl -fsSLO "${BASE_URL}/SHA256SUMS.txt"
   ```

2. Verify the archive checksum before extraction:

   ```bash
   grep "synten-${VERSION}-${TARGET}.tar.gz" SHA256SUMS.txt | sha256sum -c -
   ```

   On macOS without GNU `sha256sum`, run `grep "synten-${VERSION}-${TARGET}.tar.gz" SHA256SUMS.txt | shasum -a 256 -c -`.

3. Extract the archive and verify the binary:

   ```bash
   tar -xzf "synten-${VERSION}-${TARGET}.tar.gz"
   "./synten-${VERSION}-${TARGET}/bin/synten" --version
   ```

   Expected output:

   ```text
   synten 0.1.0
   ```

4. Optionally link `bin/synten` onto your `PATH`. Because `synten` checks the canonical target directory of its own executable first, symlinking `bin/synten` into `~/.local/bin/synten` still discovers the bundled sibling `bin/lastdb` and `bin/lastal` automatically:

   ```bash
   mkdir -p ~/.local/bin
   ln -sf "$(pwd)/synten-${VERSION}-${TARGET}/bin/synten" ~/.local/bin/synten
   synten --version
   ```

> **macOS Gatekeeper note:** If macOS blocks a directly downloaded unsigned binary with a quarantine prompt, clear the quarantine attribute on the extracted directory (`xattr -dr com.apple.quarantine "./synten-${VERSION}-${TARGET}"`) or verify the GitHub Release provenance attestation via `gh release verify "v${VERSION}"`.

## Install via npm (Linux and macOS)

The `synten` npm package is a thin JavaScript CLI launcher published to the npm registry alongside four platform-specific optional dependencies (`synten-linux-x64`, `synten-linux-arm64`, `synten-darwin-x64`, `synten-darwin-arm64`) bundling `synten`, `lastdb`, and `lastal` with zero `postinstall` network downloads.

### Option 1: Run on demand with `npx`

```bash
npx synten --version
npx synten ortholog A B --dbtype prot --cpus 8 --out-dir out
```

### Option 2: Install globally as a CLI command

```bash
npm install -g synten
synten --version
```

### Option 3: Install in a Node.js project

Add `synten` to a project's `package.json` to pin the exact version in `package-lock.json` and invoke `synten` from npm scripts or Node subprocesses:

```bash
npm install synten
npx synten --version
```

```js
import { execFileSync } from "node:child_process";

const version = execFileSync("npx", ["--no-install", "synten", "--version"], {
  encoding: "utf8",
});
console.log(version.trim());
```

> **Do not disable optional dependencies:** Passing `--omit=optional` or `--no-optional` prevents npm from installing the native platform package. If you encounter an npm lockfile mismatch across OSes, remove `node_modules` and `package-lock.json` and reinstall cleanly.

> **Custom binary override (`SYNTEN_BINARY_PATH`):** Set `SYNTEN_BINARY_PATH=/path/to/synten` to make the npm launcher delegate to a custom-built `synten` binary instead of the bundled platform package.

## Build pure-Rust synten from source with Cargo

Building with Cargo produces a pure-Rust `MIT OR Apache-2.0` binary with zero GPL-licensed files.

```bash
cargo install --git https://github.com/obenno/synten.git --locked
synten --version
```

- **Offline saved-hit mode** works immediately with zero external aligner installed.
- **Live alignment mode** requires upstream LAST (`lastdb` and `lastal`, recommended `v1655`) accessible via `PATH`, `SYNTEN_LAST_DIR`, or `--last-dir`. To build pinned LAST `v1655` reproducibly from a local clone of the repository, run:

  ```bash
  scripts/build-last.sh --out-dir ~/.local/share/synten-last
  export SYNTEN_LAST_DIR="$HOME/.local/share/synten-last/bin"
  ```

## Run on Windows

Native bundled `lastdb` and `lastal` executables target Linux and macOS. Windows users have two supported options:

- **WSL (recommended for live alignment):** Install the Linux `x86_64-unknown-linux-gnu` standalone archive or npm package inside Windows Subsystem for Linux (Ubuntu/Debian).
- **Native Windows (offline or external LAST):** Compile `synten` from source with Cargo (`rustup` + `cargo install --git https://github.com/obenno/synten.git --locked`) to run all offline saved-hit stages natively, or supply external `lastdb`/`lastal` binaries via `--last-dir` or `SYNTEN_LAST_DIR`.

## LAST binary discovery precedence

When executing live alignment (`catalog ortholog` / `ortholog` without an existing `.last` file, or with `--force-align`), `synten` resolves `lastdb` and `lastal` in strict priority order:

| Priority | Source | Fallback behavior |
|---|---|---|
| 1 | `--last-dir <DIR>` CLI flag | Strict: fails with an error if `lastdb` or `lastal` is missing in `<DIR>` (no fallback). |
| 2 | `SYNTEN_LAST_DIR` environment variable (when non-empty) | Strict: fails with an error if either binary is missing (no fallback). |
| 3 | Sibling directory of the `synten` executable (canonical target parent checked first) | Used only when **both** executable `lastdb` and `lastal` exist there; otherwise falls through. |
| 4 | System `PATH` lookup | Uses `lastdb` and `lastal` found on `PATH`; fails with actionable instructions if absent. |
