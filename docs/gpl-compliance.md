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
- **Patches policy:** Bundled `lastdb` and `lastal` binaries are built from
  **unmodified** upstream source at the exact pinned commit above. If any
  portability or build patch is ever required in the future, it **must** be:
  1. Committed under `scripts/patches/last-<version>/` and applied
     deterministically by `scripts/build-last.sh`,
  2. Included inside the published `last-<version>-source.tar.gz`
     Corresponding Source archive (with prominent modification notices per
     GPLv3 §5(a)), and
  3. Recorded in `LAST_BUILD_INFO.txt` shipped inside each bundle.

---

## 2. Corresponding Source (GPLv3 §6(d) Peer-Hosted Access)

Under GPLv3 §6(d), when object code is offered for download from a
designated network server, Corresponding Source must be offered on the same
server (or equivalent access without charge) at no additional barrier.

For every tagged release on `https://github.com/obenno/synten/releases`:

1. Generate the deterministic Corresponding Source tarball and checksum via:
   ```bash
   scripts/build-last.sh --source-tarball-out dist/last-1655-source.tar.gz
   ```
2. Upload **`last-1655-source.tar.gz`** and **`last-1655-source.tar.gz.sha256`**
   as release assets alongside every standalone archive (`synten-<version>-<target>.tar.gz`)
   and platform bundle.
3. Keep `scripts/build-last.sh` (the complete build instructions / scripts
   used to compile `lastdb` and `lastal`) both in the tagged repository tree
   and referenced in every bundle's `NOTICE` and `LAST_BUILD_INFO.txt`.
4. Verify offline reproducibility from the published source tarball:
   ```bash
   scripts/build-last.sh \
     --source-tarball dist/last-1655-source.tar.gz \
     --out-dir /tmp/last-rebuild-verify
   ```

---

## 3. Required Files Inside Every Redistributed Binary Bundle

### A. Standalone Archives (`synten-<version>-<target>.tar.gz`)

Every Linux and macOS standalone archive **must** contain:

- `bin/synten` — `synten` Rust CLI (`MIT OR Apache-2.0`)
- `bin/lastdb` — upstream LAST `v1655` (`GPL-3.0-or-later`)
- `bin/lastal` — upstream LAST `v1655` (`GPL-3.0-or-later`)
- `LICENSE-MIT` — MIT license text for `synten`
- `LICENSE-APACHE` — Apache License 2.0 text for `synten`
- `COPYING.GPL-3.0` — full GNU General Public License v3.0 text copied
  from upstream LAST's `COPYING.txt`
- `NOTICE` — clear license boundary notice and Corresponding Source link
- `LAST_BUILD_INFO.txt` — exact commit SHA (`74853097e479949c45736906b87b1ec9b1bd14a2`),
  `lastdb --version` / `lastal --version` outputs, compiler/flags, and
  Corresponding Source URL

### B. npm Platform Optional Packages (`@synten/<platform>` / `synten-<platform>`)

- **Top-level launcher package (`synten`):** Contains only JS launcher code
  and `MIT OR Apache-2.0` license files (`LICENSE-MIT`, `LICENSE-APACHE`,
  `NOTICE`); contains **no** compiled binaries.
- **Platform optional packages (Linux `x64`/`arm64`, macOS `x64`/`arm64`):**
  Every platform package that ships `bin/lastdb` and `bin/lastal` **must**
  include:
  - `bin/synten`, `bin/lastdb`, `bin/lastal`
  - `LICENSE-MIT`, `LICENSE-APACHE`
  - `COPYING.GPL-3.0` (full GPLv3 text from upstream LAST)
  - `NOTICE` (with Corresponding Source URL pointing to the matching GitHub
    Release asset `last-1655-source.tar.gz`)
  - `LAST_BUILD_INFO.txt`
  - Accurate package metadata (`license` and `README.md` clearly noting
    `MIT OR Apache-2.0` for `synten` and `GPL-3.0-or-later` for bundled
    LAST).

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
- [ ] `last-1655-source.tar.gz` and `.sha256` built and attached to the GitHub Release
- [ ] Every standalone `.tar.gz` contains `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, and `LAST_BUILD_INFO.txt`
- [ ] Every npm platform package contains `LICENSE-MIT`, `LICENSE-APACHE`, `COPYING.GPL-3.0`, `NOTICE`, and `LAST_BUILD_INFO.txt`
- [ ] `cargo package --list` contains only pure-Rust `MIT OR Apache-2.0` files (zero LAST binaries)
- [ ] Offline `PATH=""` smoke test passes on pure-Rust `cargo install` build
- [ ] Live smoke test passes on standalone and npm bundles using bundled sibling `lastdb`/`lastal`
