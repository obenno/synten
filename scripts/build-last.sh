#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

readonly LAST_REPO="https://gitlab.com/mcfrith/last.git"
readonly LAST_VERSION="1655"
readonly LAST_COMMIT="74853097e479949c45736906b87b1ec9b1bd14a2"
readonly CORRESPONDING_SOURCE_URL="https://github.com/obenno/synten/releases"
readonly PATCH_FILES=(
  "0001-win32-filemap.patch"
  "0002-win32-binary-stdout.patch"
)
readonly PATCH_ASSETS=(PATCHES.txt "${PATCH_FILES[@]}" win32-utf8.manifest win32-lastdb.rc win32-lastal.rc)
readonly PATCH_TARGETS=(src/fileMap.cc src/lastdb.cc src/lastal.cc)
readonly PATCH_LIST="0001-win32-filemap.patch,0002-win32-binary-stdout.patch"

OUT_DIR=""
SOURCE_TARBALL_OUT=""
SOURCE_TARBALL=""
SOURCE_DIR=""
JOBS=""
VERIFY_ONLY=0

usage() {
  cat <<'EOF'
Usage: scripts/build-last.sh [OPTIONS]

Reproducibly fetches, verifies, patches (minimal #ifdef _WIN32 portability),
and builds upstream LAST (lastdb & lastal) pinned to v1655
(commit 74853097e479949c45736906b87b1ec9b1bd14a2, GPL-3.0-or-later) and
optionally exports a single unified deterministic GPLv3 Section 6(d)
Corresponding Source tarball with SHA-256 checksum for Linux, macOS, and Windows.

Options:
  --out-dir <DIR>              Install bin/lastdb[.exe], bin/lastal[.exe],
                               COPYING.GPL-3.0, LAST_BUILD_INFO.txt, and
                               (for git or an already-patched tarball)
                               last-1655-source.tar.gz (+ .sha256) into <DIR>
  --source-tarball-out <PATH>  Export deterministic corresponding source tarball
                               to an explicit path (default: <out-dir>/last-1655-source.tar.gz)
                               + <PATH>.sha256
  --source-tarball <PATH>      Build offline from an existing corresponding source tarball
                               (requires patch to verify applied changes).
                               Legacy unpatched input requires repository patches;
                               it can be built but cannot be re-exported.
  --source-dir <DIR>           Build offline from an existing LAST checkout/source directory
                               Git inputs use the pinned commit, ignoring local changes.
  --jobs <N>                   Parallel make jobs (default: CPU count)
  --verify-only                Fetch/verify pinned source and patches without compiling
  -h, --help                   Show this help message

Environment overrides:
  CXX                          C++ compiler (default: c++)
  WINDRES                      Windows resource compiler (default: windres, Windows only)
  CXXFLAGS                     Compiler flags (default: portable per-arch -O3 -std=c++11 -pthread,
                               with -msse4 on x86_64/amd64)
  CPPFLAGS                     Additional preprocessor flags
  LDFLAGS                      Additional linker flags (default on Windows: -static -static-libgcc -static-libstdc++)
  TMPDIR                       Temporary working directory root

Examples:
  # From a synten git clone (fetches pinned upstream LAST + applies Win32 patches):
  scripts/build-last.sh --out-dir dist/last --source-tarball-out dist/last-1655-source.tar.gz

  # From an extracted release archive or npm package (rebuild offline from peer-hosted source):
  ./build-last.sh --source-tarball last-1655-source.tar.gz --out-dir ./last-rebuild

  scripts/build-last.sh --verify-only
EOF
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

is_windows_host() {
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) return 0 ;;
    *) return 1 ;;
  esac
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

locate_patch_dir() {
  local candidate
  for candidate in \
    "${SCRIPT_DIR}/patches/last-${LAST_VERSION}" \
    "${SCRIPT_DIR}/../scripts/patches/last-${LAST_VERSION}"; do
    if [ -d "$candidate" ] && [ -f "${candidate}/PATCHES.txt" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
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

default_ldflags_for_host() {
  if is_windows_host; then
    printf '%s\n' "-static -static-libgcc -static-libstdc++"
  else
    printf '%s\n' ""
  fi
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
PATCHED_FROM_TARBALL=0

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

verify_patch_assets() {
  local dir="$1" fname
  for fname in "${PATCH_ASSETS[@]}"; do
    if [ ! -f "$dir/$fname" ] || [ ! -s "$dir/$fname" ]; then
      die "missing or empty patch asset: $dir/$fname"
    fi
  done
}

apply_synten_patches_if_needed() {
  local dir="$1" patch_dir="$1/synten-patches" fname
  command -v patch >/dev/null 2>&1 || die "patch is required to apply or verify Win32 portability patches"
  if [ -d "$patch_dir" ]; then
    verify_patch_assets "$patch_dir"
    # Reverse in a disposable copy. -f disables automatic direction guessing:
    # pristine sources must never pass this check by applying a patch forward.
    local check_dir="${WORK_ROOT}/check-patches"
    mkdir -p "$check_dir/src"
    for fname in "${PATCH_TARGETS[@]}"; do
      cp "$dir/$fname" "$check_dir/$fname"
    done
    for fname in "${PATCH_FILES[@]}"; do
      patch -d "$check_dir" -p1 -s -f -R -F 0 < "$patch_dir/$fname" || die "patch not applied: $fname"
    done
    return 0
  fi

  patch_dir="$(locate_patch_dir)" || die "could not locate scripts/patches/last-${LAST_VERSION}; if running bundled build-last.sh outside a synten clone, download last-${LAST_VERSION}-source.tar.gz from ${CORRESPONDING_SOURCE_URL} and pass --source-tarball last-${LAST_VERSION}-source.tar.gz"
  verify_patch_assets "$patch_dir"
  for fname in "${PATCH_FILES[@]}"; do
    patch -d "$dir" -p1 -s -f -F 0 < "$patch_dir/$fname"
  done

  mkdir -p "${dir}/synten-patches"
  for fname in "${PATCH_ASSETS[@]}"; do
    cp "$patch_dir/$fname" "${dir}/synten-patches/"
  done
  if [ -n "$SOURCE_TARBALL" ]; then
    PATCHED_FROM_TARBALL=1
  fi
}

compute_patch_sha256_list() {
  local res_dir="$1"
  local out=""
  local fname p digest
  for fname in "${PATCH_FILES[@]}"; do
    p="${res_dir}/${fname}"
    [ -f "$p" ] || die "missing patch file for digest recording: ${p}"
    digest="$(sha256_file "$p")"
    if [ -n "$out" ]; then
      out="${out},${fname}:${digest}"
    else
      out="${fname}:${digest}"
    fi
  done
  printf '%s\n' "$out"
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
elif [ -n "$SOURCE_DIR" ]; then
  [ -d "$SOURCE_DIR" ] || die "source directory not found: $SOURCE_DIR"
  SRC_WORK="${WORK_ROOT}/src-copy"
  if [ -e "${SOURCE_DIR}/.git" ]; then
    export GIT_ALLOW_PROTOCOL="file" GIT_NO_LAZY_FETCH=1
    verify_git_commit "$SOURCE_DIR"
    # Copy only Git objects, never the caller's index, edits or untracked files.
    git clone -q --local --no-hardlinks --no-checkout -- "$SOURCE_DIR" "$SRC_WORK"
    IS_GIT_CHECKOUT=1
  else
    # Follow a symlink at the source root so patches only touch our copy.
    cp -RH "$SOURCE_DIR" "$SRC_WORK"
  fi
else
  command -v git >/dev/null 2>&1 || die "git is required to fetch upstream LAST"
  SRC_WORK="${WORK_ROOT}/last-git"
  mkdir -p "$SRC_WORK"
  git -C "$SRC_WORK" init -q
  if ! git -C "$SRC_WORK" fetch -q --depth 1 "$LAST_REPO" "$LAST_COMMIT" 2>/dev/null; then
    git -C "$SRC_WORK" fetch -q "$LAST_REPO"
  fi
  IS_GIT_CHECKOUT=1
fi
if [ "$IS_GIT_CHECKOUT" -eq 1 ]; then
  git -C "$SRC_WORK" config core.autocrlf false
  git -C "$SRC_WORK" config core.eol lf
  git -C "$SRC_WORK" -c core.hooksPath=/dev/null checkout -q --detach "$LAST_COMMIT"
  verify_git_commit "$SRC_WORK"
fi
verify_source_layout "$SRC_WORK"
apply_synten_patches_if_needed "$SRC_WORK"

EFFECTIVE_TARBALL_OUT="$SOURCE_TARBALL_OUT"
if [ -n "$OUT_DIR" ] && [ "$VERIFY_ONLY" -eq 0 ]; then
  default_tarball="${OUT_DIR}/last-${LAST_VERSION}-source.tar.gz"
  if [ "$PATCHED_FROM_TARBALL" -eq 1 ]; then
    # Legacy builds cannot export matching source. Never leave stale assets beside them.
    for asset in "$default_tarball" "${default_tarball}.sha256"; do
      if [ -e "$asset" ] || [ -L "$asset" ]; then
        die "refusing to build from unpatched --source-tarball with existing source asset: $asset; choose a clean --out-dir"
      fi
    done
  elif [ -z "$EFFECTIVE_TARBALL_OUT" ] && { [ "$IS_GIT_CHECKOUT" -eq 1 ] || [ -n "$SOURCE_TARBALL" ]; }; then
    EFFECTIVE_TARBALL_OUT="$default_tarball"
  fi
fi

if [ -n "$EFFECTIVE_TARBALL_OUT" ]; then
  ABS_TARBALL_OUT="$(resolve_abs_path "$EFFECTIVE_TARBALL_OUT")"
  TMP_TARBALL="${WORK_ROOT}/export.tar.gz"
  if [ "$IS_GIT_CHECKOUT" -eq 1 ]; then
    COMMIT_DATE="$(git -C "$SRC_WORK" show -s --format=%cI "$LAST_COMMIT")"
    git -C "$SRC_WORK" add -f -- "${PATCH_TARGETS[@]}" "${PATCH_ASSETS[@]/#/synten-patches/}"
    ARCHIVE_COMMIT="$LAST_COMMIT"
    if ! git -C "$SRC_WORK" diff --cached --quiet; then
      # Archive a dated commit object without moving HEAD or invoking hooks.
      PATCHED_TREE="$(git -C "$SRC_WORK" write-tree)"
      ARCHIVE_COMMIT="$(
        GIT_AUTHOR_NAME="synten release" \
        GIT_AUTHOR_EMAIL="noreply@obenno.github.io" \
        GIT_AUTHOR_DATE="$COMMIT_DATE" \
        GIT_COMMITTER_NAME="synten release" \
        GIT_COMMITTER_EMAIL="noreply@obenno.github.io" \
        GIT_COMMITTER_DATE="$COMMIT_DATE" \
          git -C "$SRC_WORK" -c commit.gpgsign=false commit-tree "$PATCHED_TREE" \
            -p "$LAST_COMMIT" -m "Apply synten Win32 #ifdef _WIN32 portability patches"
      )"
    fi
    git -C "$SRC_WORK" archive --format=tar --prefix="last-${LAST_VERSION}/" "$ARCHIVE_COMMIT" \
      | gzip -n -9 > "$TMP_TARBALL"
  elif [ -n "$SOURCE_TARBALL" ]; then
    if [ "$PATCHED_FROM_TARBALL" -eq 1 ]; then
      die "refusing to re-export unpatched --source-tarball after applying patches; export corresponding source from a git checkout or pass an already-patched last-${LAST_VERSION}-source.tar.gz"
    fi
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
  printf 'Verified upstream LAST v%s (commit %s) + Win32 portability patches successfully.\n' \
    "$LAST_VERSION" "$LAST_COMMIT"
  exit 0
fi

if [ -z "$OUT_DIR" ]; then
  exit 0
fi

CXX_BIN="${CXX:-c++}"
BUILD_CXXFLAGS="${CXXFLAGS:-$(default_cxxflags_for_arch)}"
BUILD_CPPFLAGS="${CPPFLAGS:-}"
BUILD_LDFLAGS="${LDFLAGS:-$(default_ldflags_for_host)}"

command -v make >/dev/null 2>&1 || die "make is required to build upstream LAST"
command -v "$CXX_BIN" >/dev/null 2>&1 || die "C++ compiler '$CXX_BIN' not found on PATH"

mkdir -p "${SRC_WORK}/bin"
EXE_EXT=""

if is_windows_host; then
  EXE_EXT=".exe"
  WINDRES_BIN="${WINDRES:-windres}"
  command -v "$WINDRES_BIN" >/dev/null 2>&1 || die "Windows resource compiler '$WINDRES_BIN' not found on PATH"

  RES_DIR="${SRC_WORK}/synten-patches"

  "$WINDRES_BIN" -O coff -c 65001 -I "$RES_DIR" "${RES_DIR}/win32-lastdb.rc" -o "${SRC_WORK}/src/win32-lastdb.o"
  "$WINDRES_BIN" -O coff -c 65001 -I "$RES_DIR" "${RES_DIR}/win32-lastal.rc" -o "${SRC_WORK}/src/win32-lastal.o"

  make -C "${SRC_WORK}/src" -j "$JOBS" \
    CXX="$CXX_BIN" \
    CXXFLAGS="$BUILD_CXXFLAGS" \
    CPPFLAGS="$BUILD_CPPFLAGS" \
    LDFLAGS="${BUILD_LDFLAGS} win32-lastdb.o" \
    VERSION="\\\"${LAST_VERSION}\\\"" \
    ../bin/lastdb

  make -C "${SRC_WORK}/src" -j "$JOBS" \
    CXX="$CXX_BIN" \
    CXXFLAGS="$BUILD_CXXFLAGS" \
    CPPFLAGS="$BUILD_CPPFLAGS" \
    LDFLAGS="${BUILD_LDFLAGS} win32-lastal.o" \
    VERSION="\\\"${LAST_VERSION}\\\"" \
    ../bin/lastal
else
  make -C "${SRC_WORK}/src" -j "$JOBS" \
    CXX="$CXX_BIN" \
    CXXFLAGS="$BUILD_CXXFLAGS" \
    CPPFLAGS="$BUILD_CPPFLAGS" \
    LDFLAGS="$BUILD_LDFLAGS" \
    VERSION="\\\"${LAST_VERSION}\\\"" \
    ../bin/lastdb ../bin/lastal
fi

BUILT_LASTDB="${SRC_WORK}/bin/lastdb${EXE_EXT}"
BUILT_LASTAL="${SRC_WORK}/bin/lastal${EXE_EXT}"
[ -x "$BUILT_LASTDB" ] || die "expected built executable not found: $BUILT_LASTDB"
[ -x "$BUILT_LASTAL" ] || die "expected built executable not found: $BUILT_LASTAL"

LASTDB_VER="$("$BUILT_LASTDB" --version | head -n 1 | tr -d '\r')"
LASTAL_VER="$("$BUILT_LASTAL" --version | head -n 1 | tr -d '\r')"
case "$LASTDB_VER" in
  *"${LAST_VERSION}"*) ;;
  *) die "unexpected lastdb --version output: $LASTDB_VER" ;;
esac
case "$LASTAL_VER" in
  *"${LAST_VERSION}"*) ;;
  *) die "unexpected lastal --version output: $LASTAL_VER" ;;
esac

mkdir -p "${OUT_DIR}/bin"
cp "$BUILT_LASTDB" "${OUT_DIR}/bin/lastdb${EXE_EXT}"
cp "$BUILT_LASTAL" "${OUT_DIR}/bin/lastal${EXE_EXT}"
chmod 755 "${OUT_DIR}/bin/lastdb${EXE_EXT}" "${OUT_DIR}/bin/lastal${EXE_EXT}"
cp "${SRC_WORK}/COPYING.txt" "${OUT_DIR}/COPYING.GPL-3.0"

LASTDB_SHA="$(sha256_file "${OUT_DIR}/bin/lastdb${EXE_EXT}")"
LASTAL_SHA="$(sha256_file "${OUT_DIR}/bin/lastal${EXE_EXT}")"
PATCH_SHA_LIST="$(compute_patch_sha256_list "${SRC_WORK}/synten-patches")"

cat > "${OUT_DIR}/LAST_BUILD_INFO.txt" <<EOF
upstream_project=LAST (Martin C. Frith)
upstream_repo=${LAST_REPO}
last_version=${LAST_VERSION}
last_commit=${LAST_COMMIT}
license=GPL-3.0-or-later
patches=${PATCH_LIST} (#ifdef _WIN32 portability & binary stdout; zero codegen change on Linux/macOS)
patch_sha256=${PATCH_SHA_LIST}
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
