# `@axonflux/synten-win32-x64`

Platform binary package for [`@axonflux/synten`](https://github.com/obenno/synten) on **Windows (`x64`)**.

This package is installed automatically as an optional dependency of `@axonflux/synten`; you normally do not need to install it directly:

```powershell
npm install -g @axonflux/synten
```

## Bundled Binaries & Licensing Boundary

This package is an aggregate distribution containing two independently licensed components invoked strictly as separate OS subprocesses (zero static/dynamic linking or FFI):

- **`bin/synten.exe`** — `synten` native Rust synteny engine, dual-licensed under **`MIT OR Apache-2.0`** (see `LICENSE-MIT` and `LICENSE-APACHE`), built with static MSVC CRT.
- **`bin/lastdb.exe` & `bin/lastal.exe`** — upstream LAST (`v1655`, `mcfrith/last@74853097e479949c45736906b87b1ec9b1bd14a2`) with minimal `#ifdef _WIN32` portability and binary-stdout patches, licensed under **`GPL-3.0-or-later`** (see `COPYING.GPL-3.0`), statically linked against MSYS2 UCRT64 runtime libraries (Windows 10/11 built-in UCRT only).

## GPLv3 Corresponding Source & Reproducible Build

In accordance with GPLv3 Sections 5(a) and 6(d):

- **`COPYING.GPL-3.0`**, **`NOTICE`**, **`LAST_BUILD_INFO.txt`**, and the reproducible build script **`build-last.sh`** are included directly in this package.
- Matching unified Corresponding Source (**`last-1655-source.tar.gz`** and `.sha256`, including the applied `#ifdef _WIN32` patches and GPLv3 Section 5(a) notices) and **`build-last.sh`** are published alongside each release at <https://github.com/obenno/synten/releases>.
- You may always bypass bundled LAST via `--last-dir <DIR>`, `SYNTEN_LAST_DIR`, or a pure-Rust `cargo install --git https://github.com/obenno/synten.git --locked` build.
