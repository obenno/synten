# `@axonflux/synten`

Native Rust comparative-genomics synteny engine reproducing JCVI's Python `MCscan` (`jcvi.compara`) workflow using upstream LAST (`lastdb` / `lastal`) as external native executables.

**Documentation:** <https://obenno.github.io/synten/> · **Releases:** <https://github.com/obenno/synten/releases>

## Installation

```bash
npm install -g @axonflux/synten
# or run via npx
npx @axonflux/synten --help
```

On supported **Linux (`x64`, `arm64`)**, **macOS (`x64`, `arm64`)**, and **Windows (`x64`)** systems, npm installs the matching optional platform package (`@axonflux/synten-<os>-<cpu>`) containing prebuilt native `synten`, `lastdb`, and `lastal` binaries — no postinstall network downloads, no Python runtime, and no separate LAST installation required.

> Do not pass `--no-optional` / `--omit=optional` if you want the bundled native binaries.

## Usage

```bash
# Live alignment + synteny pipeline (uses bundled lastdb/lastal automatically)
synten catalog ortholog A B --dbtype prot

# Saved-hit offline mode (reuses existing A.B.last / .last.zst / .last.gz)
synten ortholog A B --out-dir out

# Full bidirectional projection + RBH ortholog recruitment
synten ortholog A B --dbtype prot --full
```

### Environment Overrides

- `SYNTEN_BINARY_PATH`: override the native `synten` executable path directly.
- `SYNTEN_LAST_DIR`: override the directory containing `lastdb` and `lastal` (passed through to `synten`; `--last-dir` on the CLI takes highest precedence).

## Other Platforms & Fallbacks

Prebuilt npm platform packages with bundled LAST are shipped for Linux (`x64`, `arm64`), macOS (`x64`, `arm64`), and Windows (`x64`). On Windows ARM64 or other unsupported targets:

1. **Windows ARM64:** run the `x64` bundle via Prism emulation, or run inside WSL2 (Linux).
2. **Native Cargo + external LAST:** install `synten` via `cargo install --git https://github.com/obenno/synten.git --locked` (pure Rust, `MIT OR Apache-2.0`) and provide external `lastdb`/`lastal` on `PATH` or via `--last-dir`. Saved-hit workflows (`A.B.last[.zst|.gz]`) run offline with zero LAST binaries installed.

The npm launcher automatically falls back to a native `synten` (`synten.exe` on Windows) found on `PATH` if no platform optional package is installed.

## Licensing

- **`synten` (Rust engine & this npm launcher):** dual-licensed under `MIT OR Apache-2.0`.
- **Bundled upstream LAST (`lastdb` / `lastal`, v1655, `mcfrith/last@7485309`, with minimal `#ifdef _WIN32` portability patches)** in the optional platform packages (`@axonflux/synten-linux-*`, `@axonflux/synten-darwin-*`, `@axonflux/synten-win32-x64`): licensed under `GPL-3.0-or-later`. Platform packages carry SPDX license `(MIT OR Apache-2.0) AND GPL-3.0-or-later` and include `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, `LAST_BUILD_INFO.txt`, `build-last.sh`, and `README.md`. Matching unified corresponding source (`last-1655-source.tar.gz`) and `build-last.sh` are published alongside each [GitHub Release](https://github.com/obenno/synten/releases).
