#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

usage() {
  cat <<'EOF'
Usage: scripts/package-release.sh [OPTIONS]

Assemble standalone release archive (.tar.gz + .sha256) and npm release tarballs
(platform optional package + thin synten launcher) with strict GPL-3.0+ compliance
verification and optional end-to-end smoke testing.

Required options:
  --target <triple>      Target triple:
                           x86_64-unknown-linux-gnu
                           aarch64-unknown-linux-gnu
                           x86_64-apple-darwin
                           aarch64-apple-darwin
  --synten-bin <path>    Path to compiled native synten binary
  --last-dir <dir>       Directory produced by scripts/build-last.sh containing:
                           bin/lastdb, bin/lastal, COPYING.GPL-3.0, LAST_BUILD_INFO.txt
  --out-dir <dir>        Output directory for archives, checksums, and npm .tgz files

Optional:
  --version <ver>        Release version (defaults to version in Cargo.toml)
  --print-version        Print the default release version from Cargo.toml and exit 0
  --smoke-test           Run standalone + npm tarball smoke tests (version, offline, live LAST)
  -h, --help             Show this help message and exit
EOF
}

die() {
  echo "package-release.sh: error: $*" >&2
  exit 1
}

require_file() {
  local path="$1"
  local label="$2"
  [[ -f "$path" && -s "$path" ]] || die "missing or empty required file (${label}): ${path}"
}

require_exec() {
  local path="$1"
  local label="$2"
  [[ -f "$path" && -x "$path" ]] || die "missing or non-executable binary (${label}): ${path}"
}

sha256_file() {
  local dir="$1"
  local file="$2"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$dir" && sha256sum "$file")
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$dir" && shasum -a 256 "$file")
  else
    die "neither sha256sum nor shasum found on PATH"
  fi
}

default_version_from_cargo() {
  local cargo_toml="${REPO_ROOT}/Cargo.toml"
  [[ -f "$cargo_toml" ]] || die "Cargo.toml not found at ${cargo_toml}"
  awk '
    /^\[package\]/ { in_pkg = 1; next }
    /^\[/ { in_pkg = 0 }
    in_pkg && /^version[[:space:]]*=/ {
      gsub(/^[^"]*"|".*$/, "")
      print
      exit
    }
  ' "$cargo_toml"
}

target_to_platform_slug() {
  case "$1" in
    x86_64-unknown-linux-gnu) echo "linux-x64" ;;
    aarch64-unknown-linux-gnu) echo "linux-arm64" ;;
    x86_64-apple-darwin) echo "darwin-x64" ;;
    aarch64-apple-darwin) echo "darwin-arm64" ;;
    *)
      die "unsupported --target '${1}' (expected x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, x86_64-apple-darwin, or aarch64-apple-darwin)"
      ;;
  esac
}

verify_tarball_entries() {
  local archive="$1"
  shift
  local listing
  listing="$(tar -tzf "$archive" | sed 's|^\./||')"
  local missing=0
  for expected in "$@"; do
    if ! printf '%s\n' "$listing" | grep -Fxq "$expected"; then
      echo "package-release.sh: COMPLIANCE ERROR: missing '${expected}' in ${archive}" >&2
      missing=1
    fi
  done
  if [[ "$missing" -ne 0 ]]; then
    die "compliance check failed for ${archive}"
  fi
}

write_synthetic_protein_fixture() {
  local dir="$1"
  mkdir -p "$dir"

  cat >"${dir}/Q.bed" <<'EOF'
chrQ1	100	500	Q1	0	+
chrQ1	1100	1500	Q2	0	+
chrQ1	2100	2500	Q3	0	+
chrQ1	3100	3500	Q4	0	+
chrQ1	4100	4500	Q5	0	+
chrQ1	5100	5500	Q6	0	+
EOF

  cat >"${dir}/S.bed" <<'EOF'
chrS1	100	500	S1	0	+
chrS1	1100	1500	S2	0	+
chrS1	2100	2500	S3	0	+
chrS1	3100	3500	S4	0	+
chrS1	4100	4500	S5	0	+
chrS1	5100	5500	S6	0	+
EOF

  cat >"${dir}/Q.pep" <<'EOF'
>Q1
MKTAYIAKQRQISFVKSHFSRQLEERLGLIEVQAPILSRVGDGTQDNLSGAEKAVQVKVKALPDAQFEVVHSLAKWKRQ
>Q2
MNIFEMLRIDEGLRLKIYKDTEGYYTIGIGHLLTKSPSLNAAKSELDKAIGRNTNGVITKDEAEKLFNQDVDAAVRGI
>Q3
MVLSPADKTNVKAAWGKVGAHAGEYGAEALERMFLSFPTTKTYFPHFDLSHGSAQVKGHGKKVADALTNAVAHVDDMP
>Q4
MAIGTKKVAVIGAGVSGLISLKCCVDEGLEPTCFERTEDIGGVWRFKENVEDGRASIYQSVVTNTSKEMSCFSDFPMP
>Q5
MSHHWGYGKHNGPEHWHKDFPIAKGERQSPVDIDTHTAKYDPSLKPLSVSYDQATSLRILNNGHAFNVEFDDSQDKAV
>Q6
MGKVKVGVNGFGRIGRLVTRAAFNSGKVDIVAINDPFIDLNYMVYMFQYDSTHGKFHGTVKAENGKLVINGNPITIFQ
EOF

  cat >"${dir}/S.pep" <<'EOF'
>S1
MKTAYIAKQRQISFVKSHFSRQLEERLGLIEVQAPILSRVGDGTQDNLSGAEKAVQVKVKALPDAQFEVVHSLAKWKRQ
>S2
MNIFEMLRIDEGLRLKIYKDTEGYYTIGIGHLLTKSPSLNAAKSELDKAIGRNTNGVITKDEAEKLFNQDVDAAVRGI
>S3
MVLSPADKTNVKAAWGKVGAHAGEYGAEALERMFLSFPTTKTYFPHFDLSHGSAQVKGHGKKVADALTNAVAHVDDMP
>S4
MAIGTKKVAVIGAGVSGLISLKCCVDEGLEPTCFERTEDIGGVWRFKENVEDGRASIYQSVVTNTSKEMSCFSDFPMP
>S5
MSHHWGYGKHNGPEHWHKDFPIAKGERQSPVDIDTHTAKYDPSLKPLSVSYDQATSLRILNNGHAFNVEFDDSQDKAV
>S6
MGKVKVGVNGFGRIGRLVTRAAFNSGKVDIVAINDPFIDLNYMVYMFQYDSTHGKFHGTVKAENGKLVINGNPITIFQ
EOF
}

run_smoke_suite_for_runner() {
  local label="$1"
  local work_sub="$2"
  shift 2
  local runner=("$@")

  echo "==> Smoke test (${label}): --version"
  local ver_out
  ver_out="$(env -u SYNTEN_LAST_DIR -u SYNTEN_BINARY_PATH PATH="" "${runner[@]}" --version)"
  echo "    ${ver_out}"
  [[ "$ver_out" == synten* ]] || die "unexpected --version output for ${label}: ${ver_out}"

  echo "==> Smoke test (${label}): offline saved-hit ortholog (PATH='')"
  local offline_dir="${work_sub}/offline"
  mkdir -p "$offline_dir"
  cp "${REPO_ROOT}/tests/fixtures/cross_small/A.bed" \
     "${REPO_ROOT}/tests/fixtures/cross_small/B.bed" \
     "${REPO_ROOT}/tests/fixtures/cross_small/A.B.last" \
     "$offline_dir/"
  (
    cd "$offline_dir"
    env -u SYNTEN_LAST_DIR -u SYNTEN_BINARY_PATH PATH="" "${runner[@]}" ortholog A B --out-dir out
  )
  require_file "${offline_dir}/out/A.B.anchors" "${label} offline A.B.anchors"
  require_file "${offline_dir}/out/A.B.lifted.anchors" "${label} offline A.B.lifted.anchors"
  grep -q '^###$' "${offline_dir}/out/A.B.anchors" || die "${label} offline anchors missing block header"

  echo "==> Smoke test (${label}): live LAST ortholog --dbtype prot (PATH='', no --last-dir)"
  local live_dir="${work_sub}/live"
  local cache_dir="${work_sub}/cache"
  write_synthetic_protein_fixture "$live_dir"
  mkdir -p "$cache_dir"
  (
    cd "$live_dir"
    env -u SYNTEN_LAST_DIR -u SYNTEN_BINARY_PATH PATH="" \
      "${runner[@]}" ortholog Q S --dbtype prot --cpus 1 --cache-dir "$cache_dir" --out-dir out
  )
  require_file "${live_dir}/out/Q.S.anchors" "${label} live Q.S.anchors"
  require_file "${live_dir}/out/Q.S.lifted.anchors" "${label} live Q.S.lifted.anchors"
  grep -q '^###$' "${live_dir}/out/Q.S.anchors" || die "${label} live anchors missing block header"
}

TARGET=""
SYNTEN_BIN=""
LAST_DIR=""
OUT_DIR=""
VERSION=""
SMOKE_TEST=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      [[ $# -ge 2 ]] || die "--target requires a value"
      TARGET="$2"
      shift 2
      ;;
    --synten-bin)
      [[ $# -ge 2 ]] || die "--synten-bin requires a value"
      SYNTEN_BIN="$2"
      shift 2
      ;;
    --last-dir)
      [[ $# -ge 2 ]] || die "--last-dir requires a value"
      LAST_DIR="$2"
      shift 2
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || die "--out-dir requires a value"
      OUT_DIR="$2"
      shift 2
      ;;
    --version)
      [[ $# -ge 2 ]] || die "--version requires a value"
      VERSION="$2"
      shift 2
      ;;
    --print-version)
      default_version_from_cargo
      exit 0
      ;;
    --smoke-test)
      SMOKE_TEST=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1 (run with --help for usage)"
      ;;
  esac
done

[[ -n "$TARGET" ]] || die "--target is required"
[[ -n "$SYNTEN_BIN" ]] || die "--synten-bin is required"
[[ -n "$LAST_DIR" ]] || die "--last-dir is required"
[[ -n "$OUT_DIR" ]] || die "--out-dir is required"

if [[ -z "$VERSION" ]]; then
  VERSION="$(default_version_from_cargo)"
fi
[[ -n "$VERSION" ]] || die "failed to determine package version"

PLATFORM_SLUG="$(target_to_platform_slug "$TARGET")"
PLATFORM_PKG_NAME="synten-${PLATFORM_SLUG}"
PLATFORM_TEMPLATE="${REPO_ROOT}/npm/platforms/${PLATFORM_SLUG}/package.json"
PLATFORM_README="${REPO_ROOT}/npm/platforms/${PLATFORM_SLUG}/README.md"
BUILD_LAST_SCRIPT="${REPO_ROOT}/scripts/build-last.sh"

command -v tar >/dev/null 2>&1 || die "tar is required"
command -v node >/dev/null 2>&1 || die "node is required"
command -v npm >/dev/null 2>&1 || die "npm is required"

# Pre-flight validation of all binaries and license/compliance files
require_exec "$SYNTEN_BIN" "synten"
require_exec "${LAST_DIR}/bin/lastdb" "lastdb"
require_exec "${LAST_DIR}/bin/lastal" "lastal"
require_file "${LAST_DIR}/COPYING.GPL-3.0" "COPYING.GPL-3.0"
require_file "${LAST_DIR}/LAST_BUILD_INFO.txt" "LAST_BUILD_INFO.txt"
require_file "$BUILD_LAST_SCRIPT" "scripts/build-last.sh"
require_file "${REPO_ROOT}/LICENSE-MIT" "LICENSE-MIT"
require_file "${REPO_ROOT}/LICENSE-APACHE" "LICENSE-APACHE"
require_file "${REPO_ROOT}/NOTICE" "NOTICE"
require_file "${REPO_ROOT}/LICENSES.md" "LICENSES.md"
require_file "${REPO_ROOT}/README.md" "README.md"
require_file "$PLATFORM_TEMPLATE" "platform package.json template"
require_file "$PLATFORM_README" "platform README.md"
require_file "${REPO_ROOT}/npm/synten/package.json" "npm/synten/package.json"
require_exec "${REPO_ROOT}/npm/synten/bin/synten.js" "npm/synten/bin/synten.js"
require_file "${REPO_ROOT}/npm/synten/lib/resolve.js" "npm/synten/lib/resolve.js"
require_file "${REPO_ROOT}/npm/synten/README.md" "npm/synten/README.md"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/synten-package-XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

# ---------------------------------------------------------------------------
# 1. Assemble standalone archive: synten-<ver>-<target>.tar.gz + .sha256
# ---------------------------------------------------------------------------
ARCHIVE_ROOT="synten-${VERSION}-${TARGET}"
STANDALONE_STAGE="${WORK_DIR}/standalone/${ARCHIVE_ROOT}"
mkdir -p "${STANDALONE_STAGE}/bin"

cp "$SYNTEN_BIN" "${STANDALONE_STAGE}/bin/synten"
cp "${LAST_DIR}/bin/lastdb" "${STANDALONE_STAGE}/bin/lastdb"
cp "${LAST_DIR}/bin/lastal" "${STANDALONE_STAGE}/bin/lastal"
chmod 0755 "${STANDALONE_STAGE}/bin/synten" "${STANDALONE_STAGE}/bin/lastdb" "${STANDALONE_STAGE}/bin/lastal"

cp "${REPO_ROOT}/LICENSE-MIT" "${STANDALONE_STAGE}/LICENSE-MIT"
cp "${REPO_ROOT}/LICENSE-APACHE" "${STANDALONE_STAGE}/LICENSE-APACHE"
cp "${LAST_DIR}/COPYING.GPL-3.0" "${STANDALONE_STAGE}/COPYING.GPL-3.0"
cp "${REPO_ROOT}/NOTICE" "${STANDALONE_STAGE}/NOTICE"
cp "${REPO_ROOT}/LICENSES.md" "${STANDALONE_STAGE}/LICENSES.md"
cp "${LAST_DIR}/LAST_BUILD_INFO.txt" "${STANDALONE_STAGE}/LAST_BUILD_INFO.txt"
cp "$BUILD_LAST_SCRIPT" "${STANDALONE_STAGE}/build-last.sh"
chmod 0755 "${STANDALONE_STAGE}/build-last.sh"
cp "${REPO_ROOT}/README.md" "${STANDALONE_STAGE}/README.md"

STANDALONE_ARCHIVE="${OUT_DIR}/${ARCHIVE_ROOT}.tar.gz"
COPYFILE_DISABLE=1 tar -C "${WORK_DIR}/standalone" -czf "$STANDALONE_ARCHIVE" "$ARCHIVE_ROOT"
sha256_file "$OUT_DIR" "${ARCHIVE_ROOT}.tar.gz" > "${STANDALONE_ARCHIVE}.sha256"

# ---------------------------------------------------------------------------
# 2. Assemble npm platform package tarball + thin synten launcher tarball
#    (staged purely inside $WORK_DIR; never mutates git-tracked npm/ files)
# ---------------------------------------------------------------------------
NPM_PLATFORM_STAGE="${WORK_DIR}/npm-platform"
mkdir -p "${NPM_PLATFORM_STAGE}/bin"
cp "$PLATFORM_TEMPLATE" "${NPM_PLATFORM_STAGE}/package.json"
cp "$SYNTEN_BIN" "${NPM_PLATFORM_STAGE}/bin/synten"
cp "${LAST_DIR}/bin/lastdb" "${NPM_PLATFORM_STAGE}/bin/lastdb"
cp "${LAST_DIR}/bin/lastal" "${NPM_PLATFORM_STAGE}/bin/lastal"
chmod 0755 "${NPM_PLATFORM_STAGE}/bin/synten" "${NPM_PLATFORM_STAGE}/bin/lastdb" "${NPM_PLATFORM_STAGE}/bin/lastal"

cp "${REPO_ROOT}/LICENSE-MIT" "${NPM_PLATFORM_STAGE}/LICENSE-MIT"
cp "${REPO_ROOT}/LICENSE-APACHE" "${NPM_PLATFORM_STAGE}/LICENSE-APACHE"
cp "${LAST_DIR}/COPYING.GPL-3.0" "${NPM_PLATFORM_STAGE}/COPYING.GPL-3.0"
cp "${REPO_ROOT}/NOTICE" "${NPM_PLATFORM_STAGE}/NOTICE"
cp "${LAST_DIR}/LAST_BUILD_INFO.txt" "${NPM_PLATFORM_STAGE}/LAST_BUILD_INFO.txt"
cp "$BUILD_LAST_SCRIPT" "${NPM_PLATFORM_STAGE}/build-last.sh"
chmod 0755 "${NPM_PLATFORM_STAGE}/build-last.sh"
cp "$PLATFORM_README" "${NPM_PLATFORM_STAGE}/README.md"

node -e '
const fs = require("node:fs");
const [pkgPath, ver] = process.argv.slice(1);
const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
pkg.version = ver;
fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n");
' "${NPM_PLATFORM_STAGE}/package.json" "$VERSION"

(cd "$NPM_PLATFORM_STAGE" && npm pack --silent --pack-destination "$OUT_DIR" >/dev/null)
PLATFORM_TGZ="${OUT_DIR}/${PLATFORM_PKG_NAME}-${VERSION}.tgz"
require_file "$PLATFORM_TGZ" "npm platform tarball"

NPM_MAIN_STAGE="${WORK_DIR}/npm-main"
mkdir -p "${NPM_MAIN_STAGE}/bin" "${NPM_MAIN_STAGE}/lib"
cp "${REPO_ROOT}/npm/synten/package.json" "${NPM_MAIN_STAGE}/package.json"
cp "${REPO_ROOT}/npm/synten/README.md" "${NPM_MAIN_STAGE}/README.md"
cp "${REPO_ROOT}/npm/synten/bin/synten.js" "${NPM_MAIN_STAGE}/bin/synten.js"
cp "${REPO_ROOT}/npm/synten/lib/resolve.js" "${NPM_MAIN_STAGE}/lib/resolve.js"
chmod 0755 "${NPM_MAIN_STAGE}/bin/synten.js"

cp "${REPO_ROOT}/LICENSE-MIT" "${NPM_MAIN_STAGE}/LICENSE-MIT"
cp "${REPO_ROOT}/LICENSE-APACHE" "${NPM_MAIN_STAGE}/LICENSE-APACHE"
cp "${REPO_ROOT}/NOTICE" "${NPM_MAIN_STAGE}/NOTICE"

node -e '
const fs = require("node:fs");
const [pkgPath, ver] = process.argv.slice(1);
const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
pkg.version = ver;
if (pkg.optionalDependencies) {
  for (const key of Object.keys(pkg.optionalDependencies)) {
    pkg.optionalDependencies[key] = ver;
  }
}
fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n");
' "${NPM_MAIN_STAGE}/package.json" "$VERSION"

(cd "$NPM_MAIN_STAGE" && npm pack --silent --pack-destination "$OUT_DIR" >/dev/null)
MAIN_TGZ="${OUT_DIR}/synten-${VERSION}.tgz"
require_file "$MAIN_TGZ" "npm main launcher tarball"

# ---------------------------------------------------------------------------
# 3. Strict GPL-3.0+ & license compliance verification on packed artifacts
# ---------------------------------------------------------------------------
echo "==> Verifying GPL-3.0+ & license compliance in packed artifacts"
verify_tarball_entries "$STANDALONE_ARCHIVE" \
  "${ARCHIVE_ROOT}/bin/synten" \
  "${ARCHIVE_ROOT}/bin/lastdb" \
  "${ARCHIVE_ROOT}/bin/lastal" \
  "${ARCHIVE_ROOT}/LICENSE-MIT" \
  "${ARCHIVE_ROOT}/LICENSE-APACHE" \
  "${ARCHIVE_ROOT}/COPYING.GPL-3.0" \
  "${ARCHIVE_ROOT}/NOTICE" \
  "${ARCHIVE_ROOT}/LICENSES.md" \
  "${ARCHIVE_ROOT}/LAST_BUILD_INFO.txt" \
  "${ARCHIVE_ROOT}/build-last.sh" \
  "${ARCHIVE_ROOT}/README.md"

verify_tarball_entries "$PLATFORM_TGZ" \
  "package/package.json" \
  "package/bin/synten" \
  "package/bin/lastdb" \
  "package/bin/lastal" \
  "package/LICENSE-MIT" \
  "package/LICENSE-APACHE" \
  "package/COPYING.GPL-3.0" \
  "package/NOTICE" \
  "package/LAST_BUILD_INFO.txt" \
  "package/build-last.sh" \
  "package/README.md"

verify_tarball_entries "$MAIN_TGZ" \
  "package/package.json" \
  "package/bin/synten.js" \
  "package/lib/resolve.js" \
  "package/README.md" \
  "package/LICENSE-MIT" \
  "package/LICENSE-APACHE" \
  "package/NOTICE"

echo "==> Compliance verification passed:"
echo "    Standalone: ${STANDALONE_ARCHIVE}"
echo "    SHA256:     ${STANDALONE_ARCHIVE}.sha256"
echo "    NPM plat:   ${PLATFORM_TGZ}"
echo "    NPM main:   ${MAIN_TGZ}"

# ---------------------------------------------------------------------------
# 4. Optional end-to-end smoke test (standalone archive + packed npm tarballs)
# ---------------------------------------------------------------------------
if [[ "$SMOKE_TEST" -eq 1 ]]; then
  SMOKE_STANDALONE="${WORK_DIR}/smoke-standalone"
  mkdir -p "$SMOKE_STANDALONE"
  tar -xzf "$STANDALONE_ARCHIVE" -C "$SMOKE_STANDALONE"
  STANDALONE_BIN="${SMOKE_STANDALONE}/${ARCHIVE_ROOT}/bin/synten"
  run_smoke_suite_for_runner "standalone" "$SMOKE_STANDALONE" "$STANDALONE_BIN"

  SMOKE_NPM="${WORK_DIR}/smoke-npm"
  mkdir -p "$SMOKE_NPM"
  cat >"${SMOKE_NPM}/package.json" <<'EOF'
{
  "name": "synten-smoke-test",
  "version": "0.0.0",
  "private": true
}
EOF
  (
    cd "$SMOKE_NPM"
    npm install --offline --no-audit --no-fund --omit=optional "$PLATFORM_TGZ" "$MAIN_TGZ" >/dev/null
  )
  NODE_BIN="$(command -v node)"
  NPM_BIN="${SMOKE_NPM}/node_modules/.bin/synten"
  require_exec "$NPM_BIN" "installed npm synten bin"
  run_smoke_suite_for_runner "npm" "$SMOKE_NPM" "$NODE_BIN" "$NPM_BIN"

  echo "==> All smoke tests passed!"
fi
