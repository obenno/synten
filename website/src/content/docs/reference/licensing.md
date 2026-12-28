---
title: Licensing & GPL Compliance
description: Understand the MIT OR Apache-2.0 and GPL-3.0-or-later aggregate license boundary, pure-Rust builds, and GPLv3 Corresponding Source distribution.
---

`synten` maintains a strict licensing boundary between its independently written Rust engine (`MIT OR Apache-2.0`) and external upstream LAST executables (`GPL-3.0-or-later`), allowing permissive source builds alongside compliant turnkey binary distributions.

## License boundary by distribution channel

| Distribution | Included components | License | GPL binaries included |
|---|---|---|---|
| **Packaged Cargo crate** | `synten` Rust engine, CLI, permissive Rust crates | `MIT OR Apache-2.0` | None (`0` GPL files; audited via `cargo package --list`) |
| **Top-level npm package (`@axonflux/synten`)** | Thin JavaScript launcher (`bin/synten.js`, `lib/resolve.js`), `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` | `MIT OR Apache-2.0` | None |
| **Standalone release archives** (`synten-<ver>-<target>.(tar.gz\|zip)`) | `bin/synten[.exe]` + `bin/lastdb[.exe]`, `bin/lastal[.exe]` (LAST `v1655` + minimal `#ifdef _WIN32` patches) + full compliance bundle | Aggregate: `(MIT OR Apache-2.0) AND GPL-3.0-or-later` | Yes (invoked strictly as external OS subprocesses) |
| **npm platform packages** (`@axonflux/synten-linux-*`, `@axonflux/synten-darwin-*`, `@axonflux/synten-win32-x64`) | `bin/synten[.exe]` + `bin/lastdb[.exe]`, `bin/lastal[.exe]` (LAST `v1655` + minimal `#ifdef _WIN32` patches) + full compliance bundle | Aggregate: `(MIT OR Apache-2.0) AND GPL-3.0-or-later` | Yes (invoked strictly as external OS subprocesses) |

The repository includes `GPL-3.0-or-later` patches and resources under `scripts/patches/last-1655/`. Cargo excludes them from the packaged crate.

`synten` invokes `lastdb` and `lastal` solely as separate external OS subprocesses over standard CLI arguments and stdout/stderr pipes. `synten` never links against LAST statically, dynamically, or via C/C++ FFI.

## GPLv3 Section 6(d) Corresponding Source

Whenever compiled `lastdb` and `lastal` binaries are redistributed in GitHub Release archives or npm platform packages, every release satisfies GPLv3 Section 6 redistribution obligations:

1. **Exact pinned source + auditable Win32 patches:** Built from upstream [`mcfrith/last`](https://gitlab.com/mcfrith/last) `v1655` (commit `74853097e479949c45736906b87b1ec9b1bd14a2`) plus two minimal `#ifdef _WIN32`-guarded patches under `scripts/patches/last-1655/` (`0001-win32-filemap.patch`, `0002-win32-binary-stdout.patch`, zero codegen change on Linux/macOS) with GPLv3 Section 5(a) notices.
2. **Unified peer-hosted Corresponding Source:** Every GitHub Release attaches `last-1655-source.tar.gz` (unified source for all 5 platforms including `synten-patches/`), `last-1655-source.tar.gz.sha256`, and `build-last.sh` alongside the binary archives, all verified inside `SHA256SUMS.txt` and covered by SLSA build provenance attestations.
3. **In-bundle compliance files:** Every standalone `.tar.gz`/`.zip` and every npm platform `.tgz` ships `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, `LAST_BUILD_INFO.txt`, `build-last.sh`, and `README.md`.
4. **Offline source rebuild verification:** Any user can rebuild `lastdb` and `lastal` offline directly from the published source tarball:

   ```bash
   ./build-last.sh \
     --source-tarball last-1655-source.tar.gz \
     --out-dir ./last-rebuild
   ```

## Permissive Rust crate dependencies

All direct and transitive Rust dependencies locked in `Cargo.lock` use permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `Zlib`, `CC0-1.0`, `0BSD`, `Unicode-3.0`). Zero copyleft crates are linked into the `synten` binary.

| Direct crate | Role | License |
|---|---|---|
| `blake3` (`pure`) | Streaming FASTA and index cache hashing | `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception` |
| `clap` (`derive`) | CLI subcommand and argument parsing | `MIT OR Apache-2.0` |
| `flate2` | Transparent `.gz` streaming I/O | `MIT OR Apache-2.0` |
| `rayon` | Parallel per-chromosome-pair synteny and BIP solving | `MIT OR Apache-2.0` |
| `thiserror` | Structured error definitions | `MIT OR Apache-2.0` |
| `zstd` (`0.14`) | Transparent `.zst` streaming I/O | `BSD-3-Clause` |

## Reference oracle attribution

Offline golden parity test fixtures in the repository were generated using JCVI (`tanghaibao/jcvi@90e3811`, `BSD-2-Clause`) strictly as a behavioral oracle. `synten` contains no code copied from JCVI and requires no Python or JCVI installation at runtime.
