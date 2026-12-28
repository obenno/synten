# GPL-3.0-or-Later Binary Redistribution Compliance Checklist

`synten` itself is dual-licensed `MIT OR Apache-2.0`, while upstream LAST
(`lastdb` and `lastal`) is licensed under the GNU General Public License
v3.0 or later (`GPL-3.0-or-later`).

Because standalone release archives and platform-specific npm packages
bundle compiled `lastdb` and `lastal` executables alongside the `synten`
binary (as an aggregate distribution, invoked strictly as external
subprocesses with zero static/dynamic linking or FFI), every binary release
must satisfy the GPLv3 Section 6 redistribution obligations below.

---

## 1. Pinned Upstream Source & Patches Policy

- **Upstream repository:** `https://gitlab.com/mcfrith/last.git`
- **Pinned version:** `v1655`
- **Pinned commit SHA:** `74853097e479949c45736906b87b1ec9b1bd14a2`
- **Build script:** [`scripts/build-last.sh`](../scripts/build-last.sh)
- **Patches policy:** Bundled `lastdb`/`lastal` binaries are built from
  upstream `v1655` (`74853097e479949c45736906b87b1ec9b1bd14a2`) plus two
  minimal `#ifdef _WIN32`-guarded portability patches under
  `scripts/patches/last-1655/` (`0001-win32-filemap.patch` for Win32 file
  mapping and `0002-win32-binary-stdout.patch` for LF binary stdout parity,
  plus `win32-utf8.manifest` / `win32-last{db,al}.rc` resources linked only
  on Windows). On Linux and macOS all patched code is compiled out (zero
  codegen change vs unmodified upstream). Every patch is:
  1. Committed under `scripts/patches/last-1655/` and applied
     deterministically by `scripts/build-last.sh`,
  2. Included (both applied and raw under `synten-patches/`) inside the
     single unified `last-1655-source.tar.gz` Corresponding Source archive
     with prominent GPLv3 §5(a) modification notices, and
  3. Recorded in `LAST_BUILD_INFO.txt` shipped inside each bundle.

---

## 2. Corresponding Source (GPLv3 §6(d) Peer-Hosted Access)

Under GPLv3 §6(d), when object code is offered for download from a
designated network server, Corresponding Source must be offered on the same
server (or equivalent access without charge) at no additional barrier.

For live tags, the [release workflow](../.github/workflows/release.yml) runs
`prepare` → `build` → `stage` (draft) → `publish-release` (GitHub) → `publish-npm`
(platform packages, then launcher). `skip_npm` stops after GitHub publication.
Dry runs publish nothing and skip the public release asset checks.

Before publishing any npm package, `publish-npm` checks `SHA256SUMS.txt` against
the digest from `stage`, then anonymously downloads the three source assets
listed below from that exact tag. Each download must match its own staged
SHA-256. Inaccessible assets, including those in private repositories, block npm.

For every tagged release on `https://github.com/obenno/synten/releases`:

1. Generate the deterministic Corresponding Source tarball and checksum via:
   ```bash
   scripts/build-last.sh --source-tarball-out dist/last-1655-source.tar.gz
   ```
2. Upload **`last-1655-source.tar.gz`**, **`last-1655-source.tar.gz.sha256`**,
   and **`build-last.sh`** (copied from `scripts/build-last.sh`) as release
   assets alongside every standalone archive (`synten-<version>-<target>.tar.gz`
   or `.zip`) and platform bundle, and include them in `SHA256SUMS.txt`.
3. Include `build-last.sh` (copied from `scripts/build-last.sh`) directly
   inside every standalone archive and npm platform package, as well as in the
   tagged repository tree and referenced in `NOTICE` and `LAST_BUILD_INFO.txt`.
4. The primary Linux release job verifies the checksum and builds LAST once,
   offline, using the exported archive and a copy of `build-last.sh` outside
   the checkout. It compares the build's archive and checksum to the release
   assets before upload. To repeat this check with the three downloaded assets:
   ```bash
   (cd dist && sha256sum -c last-1655-source.tar.gz.sha256)
   bash dist/build-last.sh \
     --source-tarball dist/last-1655-source.tar.gz \
     --out-dir /tmp/last-rebuild-verify
   cmp dist/last-1655-source.tar.gz /tmp/last-rebuild-verify/last-1655-source.tar.gz
   cmp dist/last-1655-source.tar.gz.sha256 /tmp/last-rebuild-verify/last-1655-source.tar.gz.sha256
   ```

---

## 3. Required Files Inside Every Redistributed Binary Bundle

### A. Standalone Archives (`synten-<version>-<target>.(tar.gz|zip)`)

Every Linux/macOS `.tar.gz` and Windows `.zip` standalone archive **must** contain:

- `bin/synten[.exe]` — `synten` Rust CLI (`MIT OR Apache-2.0`)
- `bin/lastdb[.exe]` — upstream LAST `v1655` (`GPL-3.0-or-later`)
- `bin/lastal[.exe]` — upstream LAST `v1655` (`GPL-3.0-or-later`)
- `LICENSE-MIT` — MIT license text for `synten`
- `LICENSE-APACHE` — Apache License 2.0 text for `synten`
- `COPYING.GPL-3.0` — full GNU General Public License v3.0 text copied
  from upstream LAST's `COPYING.txt`
- `NOTICE` — clear license boundary notice and Corresponding Source link
- `LICENSES.md` — concise summary of `synten`, crate, and LAST licenses
- `LAST_BUILD_INFO.txt` — exact commit SHA (`74853097e479949c45736906b87b1ec9b1bd14a2`),
  `lastdb --version` / `lastal --version` outputs, compiler/flags, and
  Corresponding Source URL
- `build-last.sh` — reproducible LAST build script copied from `scripts/build-last.sh`
- `README.md` — project overview and usage documentation

### B. npm Platform Optional Packages (`@axonflux/synten-<platform>`)

- **Top-level launcher package (`@axonflux/synten`):** Contains only JS launcher code,
  `README.md`, and `MIT OR Apache-2.0` license files (`LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`); contains **no** compiled binaries.
- **Platform optional packages (Linux `x64`/`arm64`, macOS `x64`/`arm64`, Windows `x64`):**
  Every platform package that ships `bin/lastdb[.exe]` and `bin/lastal[.exe]` **must**
  include:
  - `bin/synten[.exe]`, `bin/lastdb[.exe]`, `bin/lastal[.exe]`
  - `LICENSE-MIT`, `LICENSE-APACHE`
  - `COPYING.GPL-3.0` (full GPLv3 text from upstream LAST)
  - `NOTICE` (with Corresponding Source URL pointing to the matching GitHub
    Release asset `last-1655-source.tar.gz`)
  - `LAST_BUILD_INFO.txt`
  - `build-last.sh` (reproducible LAST build script copied from `scripts/build-last.sh`)
  - `README.md` (documenting the `MIT OR Apache-2.0` / `GPL-3.0-or-later`
    boundary and Corresponding Source location)
  - Accurate package metadata (`license: "(MIT OR Apache-2.0) AND GPL-3.0-or-later"`).

---

## 4. Pure-Rust / External-LAST Install Path (Zero GPL Binaries)

To ensure downstream consumers who cannot redistribute GPL binaries can
always use `synten` cleanly:

1. **Cargo crate (`cargo install synten`):**
   - `Cargo.toml` excludes `npm/`, `scripts/`, `docs/benchmarks/`,
     `docs/dev-log/`, and `.github/`.
   - `cargo package --list` must be audited on every release to confirm
     zero compiled binaries and zero GPL-licensed files are packaged.
2. **Runtime binary discovery precedence (`src/align.rs`):**
   1. Explicit `--last-dir <DIR>` (strict; no fallback)
   2. `SYNTEN_LAST_DIR` environment variable when non-empty (strict; no fallback)
   3. Sibling directory of the `synten` executable (only if both executable
      `lastdb` and `lastal` exist there)
   4. System `PATH` lookup
3. **Offline saved-hit mode:** All downstream synteny stages (`blastfilter`,
   `scan`, `liftover`, `quota`, `mcscan`, `cscore`, `screen`, `simple`,
   `depth`, `summary`, and `ortholog` with existing `.last`/`.last.zst`/`.last.gz`)
   run with zero LAST binaries installed.

---

## 5. Pre-Release Sign-Off Checklist

Before publishing any release containing `lastdb`/`lastal` binaries:

- [ ] `scripts/build-last.sh` verified exact commit `74853097e479949c45736906b87b1ec9b1bd14a2`
- [ ] `last-1655-source.tar.gz`, `last-1655-source.tar.gz.sha256`, and `build-last.sh` built/staged and attached to the GitHub Release (and listed in `SHA256SUMS.txt`)
- [ ] Every standalone `.tar.gz`/`.zip` contains `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, `LICENSES.md`, `LAST_BUILD_INFO.txt`, `build-last.sh`, and `README.md`
- [ ] Every npm platform package contains `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, `LAST_BUILD_INFO.txt`, `build-last.sh`, and `README.md`
- [ ] `cargo package --list` contains only pure-Rust `MIT OR Apache-2.0` files (zero LAST binaries)
- [ ] Offline `PATH=""` smoke test passes on pure-Rust `cargo install` build
- [ ] Live smoke test passes on standalone and npm bundles using bundled sibling `lastdb`/`lastal`

If `publish-npm` fails after GitHub publication, use **Re-run failed jobs**
in the original Actions run before the staged bundle expires (seven days from
staging). Only `publish-npm` should rerun. It reuses the original bundle and
digest, repeats the public source checks, and skips package versions already
on npm. Never restage or replace a published release.
