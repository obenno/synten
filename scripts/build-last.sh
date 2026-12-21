#!/usr/bin/env bash
set -euo pipefail

readonly LAST_REPO="https://gitlab.com/mcfrith/last.git"
readonly LAST_VERSION="1655"
readonly LAST_COMMIT="74853097e479949c45736906b87b1ec9b1bd14a2"
readonly CORRESPONDING_SOURCE_URL="https://github.com/obenno/synten/releases"

OUT_DIR=""
SOURCE_TARBALL_OUT=""
SOURCE_TARBALL=""
SOURCE_DIR=""
JOBS=""
VERIFY_ONLY=0

usage() {
  cat <<'EOF'
Usage: scripts/build-last.sh [OPTIONS]

Reproducibly fetches, verifies, and builds upstream LAST (lastdb & lastal)
pinned to v1655 (commit 74853097e479949c45736906b87b1ec9b1bd14a2, GPL-3.0-or-later)
and optionally exports a deterministic GPLv3 Section 6(d) Corresponding Source
tarball with SHA-256 checksum.

Options:
  --out-dir <DIR>              Install bin/lastdb, bin/lastal, COPYING.GPL-3.0,
                               LAST_BUILD_INFO.txt, and (when source is git or tarball)
                               last-1655-source.tar.gz (+ .sha256) into <DIR>
  --source-tarball-out <PATH>  Export deterministic corresponding source tarball
                               to an explicit path (default: <out-dir>/last-1655-source.tar.gz)
                               + <PATH>.sha256
  --source-tarball <PATH>      Build offline from an existing corresponding source tarball
  --source-dir <DIR>           Build offline from an existing LAST checkout/source directory
  --jobs <N>                   Parallel make jobs (default: CPU count)
  --verify-only                Fetch/verify pinned source without compiling binaries
  -h, --help                   Show this help message

Environment overrides:
  CXX                          C++ compiler (default: c++)
  CXXFLAGS                     Compiler flags (default: portable per-arch -O3 -std=c++11 -pthread,
                               with -msse4 on x86_64/amd64)
  CPPFLAGS                     Additional preprocessor flags
  LDFLAGS                      Additional linker flags
  TMPDIR                       Temporary working directory root

Examples:
  scripts/build-last.sh --out-dir dist/last --source-tarball-out dist/last-1655-source.tar.gz
  scripts/build-last.sh --source-tarball dist/last-1655-source.tar.gz --out-dir /tmp/last-check
  scripts/build-last.sh --verify-only
EOF
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

detect_jobs() {
  if command -v nproc >/dev/null 2>&1; then
    nproc
  elif command -v sysctl >/dev/null 2>&1 && sysctl -n hw.ncpu >/dev/null 2>&1; then
    sysctl -n hw.ncpu
  else
    printf '1\n'
  fi
}

sha256_file() {
  local target="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$target" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$target" | awk '{print $1}'
  else
    die "neither sha256sum nor shasum found on PATH"
  fi
}

write_sha256_sidecar() {
  local file_path="$1"
  local digest
  digest="$(sha256_file "$file_path")"
  printf '%s  %s\n' "$digest" "$(basename "$file_path")" > "${file_path}.sha256"
}

resolve_abs_path() {
  local input="$1"
  local dir
  local base
  dir="$(dirname "$input")"
  base="$(basename "$input")"
  mkdir -p "$dir"
  printf '%s/%s\n' "$(cd "$dir" && pwd)" "$base"
}

default_cxxflags_for_arch() {
  local arch
  arch="$(uname -m)"
  case "$arch" in
    x86_64|amd64)
      printf '%s\n' "-msse4 -O3 -std=c++11 -pthread"
      ;;
    *)
      printf '%s\n' "-O3 -std=c++11 -pthread"
      ;;
  esac
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --out-dir)
      [ "$#" -ge 2 ] || die "--out-dir requires a directory argument"
      OUT_DIR="$2"
      shift 2
      ;;
    --source-tarball-out)
      [ "$#" -ge 2 ] || die "--source-tarball-out requires a file path argument"
      SOURCE_TARBALL_OUT="$2"
      shift 2
      ;;
    --source-tarball)
      [ "$#" -ge 2 ] || die "--source-tarball requires a file path argument"
      SOURCE_TARBALL="$2"
      shift 2
      ;;
    --source-dir)
      [ "$#" -ge 2 ] || die "--source-dir requires a directory argument"
      SOURCE_DIR="$2"
      shift 2
      ;;
    --jobs)
      [ "$#" -ge 2 ] || die "--jobs requires a positive integer"
      JOBS="$2"
      shift 2
      ;;
    --verify-only)
      VERIFY_ONLY=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'error: unknown option: %s\n\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [ -n "$SOURCE_TARBALL" ] && [ -n "$SOURCE_DIR" ]; then
  die "specify at most one of --source-tarball or --source-dir"
fi

if [ -z "$OUT_DIR" ] && [ -z "$SOURCE_TARBALL_OUT" ] && [ "$VERIFY_ONLY" -eq 0 ]; then
  printf 'error: specify at least one of --out-dir, --source-tarball-out, or --verify-only\n\n' >&2
  usage >&2
  exit 2
fi

if [ -z "$JOBS" ]; then
  JOBS="$(detect_jobs)"
fi
case "$JOBS" in
  ''|*[!0-9]*|0)
    die "invalid --jobs value: $JOBS (expected positive integer)"
    ;;
esac

WORK_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/synten-build-last.XXXXXX")"
cleanup() {
  rm -rf "$WORK_ROOT"
}
trap cleanup EXIT

SRC_WORK=""
IS_GIT_CHECKOUT=0

verify_source_layout() {
  local dir="$1"
  [ -f "${dir}/COPYING.txt" ] || die "missing COPYING.txt in LAST source directory: $dir"
  [ -f "${dir}/src/makefile" ] || die "missing src/makefile in LAST source directory: $dir"
  [ -f "${dir}/src/lastdb.cc" ] || die "missing src/lastdb.cc in LAST source directory: $dir"
  [ -f "${dir}/src/lastal.cc" ] || die "missing src/lastal.cc in LAST source directory: $dir"
}

verify_git_commit() {
  local dir="$1"
  local actual_commit
  actual_commit="$(git -C "$dir" rev-parse HEAD)"
  if [ "$actual_commit" != "$LAST_COMMIT" ]; then
    die "LAST commit mismatch: expected ${LAST_COMMIT}, got ${actual_commit}"
  fi
}

if [ -n "$SOURCE_TARBALL" ]; then
  [ -f "$SOURCE_TARBALL" ] || die "source tarball not found: $SOURCE_TARBALL"
  if [ -f "${SOURCE_TARBALL}.sha256" ]; then
    expected_sha="$(awk '{print $1}' "${SOURCE_TARBALL}.sha256")"
    actual_sha="$(sha256_file "$SOURCE_TARBALL")"
    if [ "$expected_sha" != "$actual_sha" ]; then
      die "source tarball SHA-256 mismatch: expected ${expected_sha}, got ${actual_sha}"
    fi
  fi
  EXTRACT_DIR="${WORK_ROOT}/extract"
  mkdir -p "$EXTRACT_DIR"
  tar -xzf "$SOURCE_TARBALL" -C "$EXTRACT_DIR"
  if [ -d "${EXTRACT_DIR}/last-${LAST_VERSION}" ]; then
    SRC_WORK="${EXTRACT_DIR}/last-${LAST_VERSION}"
  else
    first_dir="$(find "$EXTRACT_DIR" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
    [ -n "$first_dir" ] || die "could not locate source directory inside tarball: $SOURCE_TARBALL"
    SRC_WORK="$first_dir"
  fi
  verify_source_layout "$SRC_WORK"
elif [ -n "$SOURCE_DIR" ]; then
  [ -d "$SOURCE_DIR" ] || die "source directory not found: $SOURCE_DIR"
  SRC_WORK="${WORK_ROOT}/src-copy"
  cp -R "$SOURCE_DIR" "$SRC_WORK"
  if [ -d "${SRC_WORK}/.git" ]; then
    IS_GIT_CHECKOUT=1
    verify_git_commit "$SRC_WORK"
  fi
  verify_source_layout "$SRC_WORK"
else
  command -v git >/dev/null 2>&1 || die "git is required to fetch upstream LAST"
  SRC_WORK="${WORK_ROOT}/last-git"
  mkdir -p "$SRC_WORK"
  git -C "$SRC_WORK" init -q
  if ! git -C "$SRC_WORK" fetch -q --depth 1 "$LAST_REPO" "$LAST_COMMIT" 2>/dev/null; then
    git -C "$SRC_WORK" fetch -q "$LAST_REPO"
  fi
  git -C "$SRC_WORK" checkout -q "$LAST_COMMIT"
  IS_GIT_CHECKOUT=1
  verify_git_commit "$SRC_WORK"
  verify_source_layout "$SRC_WORK"
fi

EFFECTIVE_TARBALL_OUT="$SOURCE_TARBALL_OUT"
if [ -z "$EFFECTIVE_TARBALL_OUT" ] && [ -n "$OUT_DIR" ] && [ "$VERIFY_ONLY" -eq 0 ]; then
  if [ "$IS_GIT_CHECKOUT" -eq 1 ] || [ -n "$SOURCE_TARBALL" ]; then
    EFFECTIVE_TARBALL_OUT="${OUT_DIR}/last-${LAST_VERSION}-source.tar.gz"
  fi
fi

if [ -n "$EFFECTIVE_TARBALL_OUT" ]; then
  ABS_TARBALL_OUT="$(resolve_abs_path "$EFFECTIVE_TARBALL_OUT")"
  TMP_TARBALL="${WORK_ROOT}/export.tar.gz"
  if [ "$IS_GIT_CHECKOUT" -eq 1 ]; then
    git -C "$SRC_WORK" archive --format=tar --prefix="last-${LAST_VERSION}/" "$LAST_COMMIT" \
      | gzip -n -9 > "$TMP_TARBALL"
  elif [ -n "$SOURCE_TARBALL" ]; then
    cp "$SOURCE_TARBALL" "$TMP_TARBALL"
  else
    die "--source-tarball-out requires a git checkout or --source-tarball for deterministic export"
  fi
  mv "$TMP_TARBALL" "$ABS_TARBALL_OUT"
  write_sha256_sidecar "$ABS_TARBALL_OUT"
  printf 'Exported corresponding source: %s (sha256: %s)\n' \
    "$ABS_TARBALL_OUT" "$(sha256_file "$ABS_TARBALL_OUT")"
fi

if [ "$VERIFY_ONLY" -eq 1 ]; then
  printf 'Verified upstream LAST v%s (commit %s) source layout successfully.\n' \
    "$LAST_VERSION" "$LAST_COMMIT"
  exit 0
fi

if [ -z "$OUT_DIR" ]; then
  exit 0
fi

CXX_BIN="${CXX:-c++}"
BUILD_CXXFLAGS="${CXXFLAGS:-$(default_cxxflags_for_arch)}"
BUILD_CPPFLAGS="${CPPFLAGS:-}"
BUILD_LDFLAGS="${LDFLAGS:-}"

command -v make >/dev/null 2>&1 || die "make is required to build upstream LAST"
command -v "$CXX_BIN" >/dev/null 2>&1 || die "C++ compiler '$CXX_BIN' not found on PATH"

mkdir -p "${SRC_WORK}/bin"
make -C "${SRC_WORK}/src" -j "$JOBS" \
  CXX="$CXX_BIN" \
  CXXFLAGS="$BUILD_CXXFLAGS" \
  CPPFLAGS="$BUILD_CPPFLAGS" \
  LDFLAGS="$BUILD_LDFLAGS" \
  VERSION="\\\"${LAST_VERSION}\\\"" \
  ../bin/lastdb ../bin/lastal

BUILT_LASTDB="${SRC_WORK}/bin/lastdb"
BUILT_LASTAL="${SRC_WORK}/bin/lastal"
[ -x "$BUILT_LASTDB" ] || die "expected built executable not found: $BUILT_LASTDB"
[ -x "$BUILT_LASTAL" ] || die "expected built executable not found: $BUILT_LASTAL"

LASTDB_VER="$("$BUILT_LASTDB" --version | head -n 1)"
LASTAL_VER="$("$BUILT_LASTAL" --version | head -n 1)"
case "$LASTDB_VER" in
  *"${LAST_VERSION}"*) ;;
  *) die "unexpected lastdb --version output: $LASTDB_VER" ;;
esac
case "$LASTAL_VER" in
  *"${LAST_VERSION}"*) ;;
  *) die "unexpected lastal --version output: $LASTAL_VER" ;;
esac

mkdir -p "${OUT_DIR}/bin"
cp "$BUILT_LASTDB" "${OUT_DIR}/bin/lastdb"
cp "$BUILT_LASTAL" "${OUT_DIR}/bin/lastal"
chmod 755 "${OUT_DIR}/bin/lastdb" "${OUT_DIR}/bin/lastal"
cp "${SRC_WORK}/COPYING.txt" "${OUT_DIR}/COPYING.GPL-3.0"

LASTDB_SHA="$(sha256_file "${OUT_DIR}/bin/lastdb")"
LASTAL_SHA="$(sha256_file "${OUT_DIR}/bin/lastal")"

cat > "${OUT_DIR}/LAST_BUILD_INFO.txt" <<EOF
upstream_project=LAST (Martin C. Frith)
upstream_repo=${LAST_REPO}
last_version=${LAST_VERSION}
last_commit=${LAST_COMMIT}
license=GPL-3.0-or-later
patches=none (unmodified upstream source)
build_script=scripts/build-last.sh
corresponding_source_tarball=last-${LAST_VERSION}-source.tar.gz
corresponding_source_url=${CORRESPONDING_SOURCE_URL}
host_os=$(uname -s)
host_arch=$(uname -m)
cxx=${CXX_BIN}
cxxflags=${BUILD_CXXFLAGS}
cppflags=${BUILD_CPPFLAGS}
ldflags=${BUILD_LDFLAGS}
lastdb_version=${LASTDB_VER}
lastal_version=${LASTAL_VER}
lastdb_sha256=${LASTDB_SHA}
lastal_sha256=${LASTAL_SHA}
EOF

printf 'Built upstream LAST v%s into %s (%s, %s)\n' \
  "$LAST_VERSION" "$OUT_DIR" "$LASTDB_VER" "$LASTAL_VER"
