# `@axonflux/synten-darwin-arm64`

Platform binary package for [`@axonflux/synten`](https://github.com/obenno/synten) on **macOS (`arm64`)**.

This package is installed automatically as an optional dependency of `@axonflux/synten`; you normally do not need to install it directly:

```bash
npm install -g @axonflux/synten
```

## Bundled Binaries & Licensing Boundary

This package is an aggregate distribution containing two independently licensed components invoked strictly as separate OS subprocesses (zero static/dynamic linking or FFI):

- **`bin/synten`** — `synten` native Rust synteny engine, dual-licensed under **`MIT OR Apache-2.0`** (see `LICENSE-MIT` and `LICENSE-APACHE`).
- **`bin/lastdb` & `bin/lastal`** — upstream LAST (`v1655`, `mcfrith/last@74853097e479949c45736906b87b1ec9b1bd14a2`, built from unified source with `#ifdef _WIN32`-only portability patches; zero codegen change on macOS), licensed under **`GPL-3.0-or-later`** (see `COPYING.GPL-3.0`).

## GPLv3 Corresponding Source & Reproducible Build

In accordance with GPLv3 Sections 5(a) and 6(d):

- **`COPYING.GPL-3.0`**, **`NOTICE`**, **`LAST_BUILD_INFO.txt`**, and the reproducible build script **`build-last.sh`** are included directly in this package.
- Matching Corresponding Source (**`last-1655-source.tar.gz`** and `.sha256`) and **`build-last.sh`** are published alongside each release at <https://github.com/obenno/synten/releases>.
- You may always bypass bundled LAST via `--last-dir <DIR>`, `SYNTEN_LAST_DIR`, or a pure-Rust `cargo install --git https://github.com/obenno/synten.git --locked` build.
