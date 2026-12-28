#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

usage() {
  cat <<'EOF'
Usage: scripts/bench/run-plant-benchmark.sh [OPTIONS]

Run reproducible local-only 50K x 50K plant proteome (G. max x M. truncatula) end-to-end
synteny parity & benchmark suite (NOT run in CI) comparing:
  1. Cargo release synten (cold live, warm reused-index live, saved-hit, stage breakdown,
     plain vs zstd, quota 1:1 / 2:1 / 2:2, and --full)
  2. Packed npm synten bundle (warm live + saved-hit with bundled sibling LAST, no system LAST on PATH)
  3. Pinned JCVI (tanghaibao/jcvi@90e3811) using the exact same pinned LAST v1655 binaries

All paths default to cached subdirectories inside --work-dir and are auto-bootstrapped if absent.

Options:
  --work-dir <DIR>       Scratch & cache workspace (default: /data/tmp/synten-plant-benchmark)
  --data-dir <DIR>       Directory with gmax.{bed,pep}, mtru.{bed,pep} (default: <work-dir>/data; auto-fetched)
  --synten-bin <PATH>    Path to release synten binary (default: builds into <work-dir>/target)
  --last-dir <DIR>       Pinned LAST v1655 install dir w/ bin/{lastdb,lastal} (default: builds into <work-dir>/last-1655)
  --dist-dir <DIR>       Dir w/ axonflux-synten-<ver>.tgz + platform .tgz (default: packages into <work-dir>/dist)
  --jcvi-python <PATH>   Python executable w/ pinned jcvi@90e3811 + ortools (default: creates <work-dir>/venv-jcvi)
  --cpus <N>             Thread count for LAST / Rayon (default: 16)
  --out-json <PATH>      Output JSON summary path (default: <work-dir>/benchmark-results.json)
  --no-assert-parity     Record parity JSON without exiting non-zero on parity mismatches
  -h, --help             Show this help message
EOF
}

die() {
  printf 'run-plant-benchmark.sh: error: %s\n' "$*" >&2
  exit 1
}

host_platform_slug() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "${os}:${arch}" in
    Linux:x86_64|Linux:amd64) echo "linux-x64" ;;
    Linux:aarch64|Linux:arm64) echo "linux-arm64" ;;
    Darwin:x86_64) echo "darwin-x64" ;;
    Darwin:arm64|Darwin:aarch64) echo "darwin-arm64" ;;
    *) die "unsupported host platform for npm bundle selection: ${os}/${arch}" ;;
  esac
}

host_target_triple() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "${os}:${arch}" in
    Linux:x86_64|Linux:amd64) echo "x86_64-unknown-linux-gnu" ;;
    Linux:aarch64|Linux:arm64) echo "aarch64-unknown-linux-gnu" ;;
    Darwin:x86_64) echo "x86_64-apple-darwin" ;;
    Darwin:arm64|Darwin:aarch64) echo "aarch64-apple-darwin" ;;
    *) die "unsupported host target triple: ${os}/${arch}" ;;
  esac
}

DATA_DIR=""
WORK_DIR="/data/tmp/synten-plant-benchmark"
SYNTEN_BIN=""
LAST_DIR=""
DIST_DIR=""
JCVI_PYTHON=""
CPUS="16"
OUT_JSON=""
ASSERT_PARITY="1"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --data-dir)
      [[ $# -ge 2 ]] || die "--data-dir requires a value"
      DATA_DIR="$2"
      shift 2
      ;;
    --work-dir)
      [[ $# -ge 2 ]] || die "--work-dir requires a value"
      WORK_DIR="$2"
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
    --dist-dir)
      [[ $# -ge 2 ]] || die "--dist-dir requires a value"
      DIST_DIR="$2"
      shift 2
      ;;
    --jcvi-python)
      [[ $# -ge 2 ]] || die "--jcvi-python requires a value"
      JCVI_PYTHON="$2"
      shift 2
      ;;
    --cpus)
      [[ $# -ge 2 ]] || die "--cpus requires a value"
      CPUS="$2"
      shift 2
      ;;
    --out-json)
      [[ $# -ge 2 ]] || die "--out-json requires a value"
      OUT_JSON="$2"
      shift 2
      ;;
    --no-assert-parity)
      ASSERT_PARITY="0"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1"
      ;;
  esac
done

mkdir -p "$WORK_DIR"
WORK_DIR="$(cd "$WORK_DIR" && pwd)"
if [[ -z "$OUT_JSON" ]]; then
  OUT_JSON="${WORK_DIR}/benchmark-results.json"
fi

# 1. Auto-prepare real G. max x M. truncatula proteomes if --data-dir omitted or empty
if [[ -z "$DATA_DIR" ]]; then
  DATA_DIR="${WORK_DIR}/data"
fi
if [[ ! -f "${DATA_DIR}/gmax.bed" || ! -f "${DATA_DIR}/gmax.pep" || ! -f "${DATA_DIR}/mtru.bed" || ! -f "${DATA_DIR}/mtru.pep" ]]; then
  python3 "${SCRIPT_DIR}/prepare-plant-proteomes.py" --out-dir "$DATA_DIR"
else
  echo "==> Reusing cached G. max x M. truncatula proteomes in ${DATA_DIR}"
fi
DATA_DIR="$(cd "$DATA_DIR" && pwd)"

# 2. Auto-build pinned LAST v1655 if --last-dir omitted
if [[ -z "$LAST_DIR" ]]; then
  LAST_DIR="${WORK_DIR}/last-1655"
  if [[ ! -x "${LAST_DIR}/bin/lastdb" || ! -x "${LAST_DIR}/bin/lastal" ]]; then
    echo "==> Building pinned LAST v1655 into ${LAST_DIR}"
    "${REPO_ROOT}/scripts/build-last.sh" --out-dir "$LAST_DIR" --jobs "$CPUS"
  else
    echo "==> Reusing cached LAST v1655 in ${LAST_DIR}"
  fi
fi
LAST_DIR="$(cd "$LAST_DIR" && pwd)"

# 3. Auto-build release synten binary if --synten-bin omitted
if [[ -z "$SYNTEN_BIN" ]]; then
  echo "==> Building release synten binary (CARGO_TARGET_DIR=${WORK_DIR}/target)"
  CARGO_TARGET_DIR="${WORK_DIR}/target" cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml"
  SYNTEN_BIN="${WORK_DIR}/target/release/synten"
fi
SYNTEN_BIN="$(cd "$(dirname "$SYNTEN_BIN")" && pwd)/$(basename "$SYNTEN_BIN")"

# 4. Auto-package local npm bundle if --dist-dir omitted
HOST_SLUG="$(host_platform_slug)"
if [[ -z "$DIST_DIR" ]]; then
  DIST_DIR="${WORK_DIR}/dist"
  mkdir -p "$DIST_DIR"
  shopt -s nullglob
  _pm=("${DIST_DIR}/axonflux-synten-${HOST_SLUG}-"*.tgz)
  _mm=("${DIST_DIR}/axonflux-synten-"[0-9]*.tgz)
  shopt -u nullglob
  if [[ ${#_pm[@]} -eq 0 || ${#_mm[@]} -eq 0 ]]; then
    echo "==> Packaging local standalone + npm tarballs into ${DIST_DIR}"
    "${REPO_ROOT}/scripts/package-release.sh" \
      --target "$(host_target_triple)" \
      --synten-bin "$SYNTEN_BIN" \
      --last-dir "$LAST_DIR" \
      --out-dir "$DIST_DIR"
  else
    echo "==> Reusing cached npm tarballs in ${DIST_DIR}"
  fi
fi
DIST_DIR="$(cd "$DIST_DIR" && pwd)"

# 5. Auto-provision pinned jcvi@90e3811 + ortools venv if --jcvi-python omitted
if [[ -z "$JCVI_PYTHON" ]]; then
  VENV_DIR="${WORK_DIR}/venv-jcvi"
  if [[ ! -x "${VENV_DIR}/bin/python" ]]; then
    echo "==> Creating pinned jcvi@90e3811 venv in ${VENV_DIR}"
    uv venv --python 3.12 "$VENV_DIR"
    uv pip install --python "${VENV_DIR}/bin/python" --offline \
      "jcvi @ git+https://github.com/tanghaibao/jcvi.git@90e3811f7c04293689b52be61be31d379806031e" \
      ortools >/dev/null 2>&1 || \
      uv pip install --python "${VENV_DIR}/bin/python" \
        "jcvi @ git+https://github.com/tanghaibao/jcvi.git@90e3811f7c04293689b52be61be31d379806031e" \
        ortools
  else
    echo "==> Reusing cached jcvi@90e3811 venv in ${VENV_DIR}"
  fi
  JCVI_PYTHON="${VENV_DIR}/bin/python"
fi
JCVI_PYTHON="$(cd "$(dirname "$JCVI_PYTHON")" && pwd)/$(basename "$JCVI_PYTHON")"

for req in \
  "${DATA_DIR}/gmax.bed" "${DATA_DIR}/gmax.pep" \
  "${DATA_DIR}/mtru.bed" "${DATA_DIR}/mtru.pep" \
  "$SYNTEN_BIN" "${LAST_DIR}/bin/lastdb" "${LAST_DIR}/bin/lastal" "$JCVI_PYTHON"; do
  [[ -e "$req" ]] || die "required input not found: ${req}"
done

command -v /usr/bin/time >/dev/null 2>&1 || die "/usr/bin/time is required"
command -v zstd >/dev/null 2>&1 || die "zstd is required"
command -v node >/dev/null 2>&1 || die "node is required"
command -v npm >/dev/null 2>&1 || die "npm is required"
command -v python3 >/dev/null 2>&1 || die "python3 is required"

shopt -s nullglob
PLATFORM_MATCHES=("${DIST_DIR}/axonflux-synten-${HOST_SLUG}-"*.tgz)
MAIN_MATCHES=("${DIST_DIR}/axonflux-synten-"[0-9]*.tgz)
shopt -u nullglob
[[ ${#PLATFORM_MATCHES[@]} -gt 0 ]] || die "npm platform tarball for ${HOST_SLUG} not found in ${DIST_DIR}"
[[ ${#MAIN_MATCHES[@]} -gt 0 ]] || die "npm main tarball not found in ${DIST_DIR}"
PLATFORM_TGZ="${PLATFORM_MATCHES[0]}"
MAIN_TGZ="${MAIN_MATCHES[0]}"

echo "==> Installing packed npm bundle into ${WORK_DIR}/npm-prefix"
NPM_PREFIX="${WORK_DIR}/npm-prefix"
rm -rf "$NPM_PREFIX"
mkdir -p "$NPM_PREFIX"
cat >"${NPM_PREFIX}/package.json" <<'EOF'
{
  "name": "synten-bench-npm",
  "version": "0.0.0",
  "private": true
}
EOF
(
  cd "$NPM_PREFIX"
  npm install --offline --no-audit --no-fund --omit=optional "$PLATFORM_TGZ" "$MAIN_TGZ" >/dev/null
)
NPM_SYNTEN_BIN="${NPM_PREFIX}/node_modules/.bin/synten"
[[ -x "$NPM_SYNTEN_BIN" ]] || die "installed npm synten executable missing: ${NPM_SYNTEN_BIN}"

echo "==> Running full 50K x 50K plant benchmark suite (cpus=${CPUS})"
python3 - \
  "$SCRIPT_DIR" "$DATA_DIR" "$WORK_DIR" "$SYNTEN_BIN" "$LAST_DIR" "$NPM_SYNTEN_BIN" \
  "$JCVI_PYTHON" "$CPUS" "$OUT_JSON" "$ASSERT_PARITY" <<'PYEOF'
from __future__ import annotations

import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
from collections import defaultdict
from pathlib import Path
from typing import Any

(
    script_dir_s,
    data_dir_s,
    work_dir_s,
    synten_bin_s,
    last_dir_s,
    npm_synten_s,
    jcvi_python_s,
    cpus_s,
    out_json_s,
    assert_parity_s,
) = sys.argv[1:11]
ASSERT_PARITY = assert_parity_s == "1"

if script_dir_s not in sys.path:
    sys.path.insert(0, script_dir_s)

from bench_utils import (  # noqa: E402
    classify_filtered_diffs,
    compare_raw_last_data,
    natsort_key,
    sha256_file,
)

DATA_DIR = Path(data_dir_s)
WORK_DIR = Path(work_dir_s)
SYNTEN_BIN = Path(synten_bin_s)
LAST_DIR = Path(last_dir_s)
LAST_BIN_DIR = LAST_DIR / "bin"
NPM_SYNTEN_BIN = Path(npm_synten_s)
JCVI_PYTHON = Path(jcvi_python_s)
CPUS = int(cpus_s)
OUT_JSON = Path(out_json_s)
NODE_BIN = Path(shutil.which("node") or "")
ZSTD_BIN = Path(shutil.which("zstd") or "")

TIME_RSS_RE = re.compile(r"Maximum resident set size \(kbytes\):\s*(\d+)")
TIME_USER_RE = re.compile(r"User time \(seconds\):\s*([0-9.]+)")
TIME_SYS_RE = re.compile(r"System time \(seconds\):\s*([0-9.]+)")


def dir_bytes(path: Path) -> int:
    total = 0
    for root, _dirs, files in os.walk(path):
        for fname in files:
            total += (Path(root) / fname).stat().st_size
    return total


def link_inputs(dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    for name in ("gmax.bed", "gmax.pep", "mtru.bed", "mtru.pep"):
        dst = dest / name
        if dst.exists() or dst.is_symlink():
            dst.unlink()
        dst.symlink_to(DATA_DIR / name)


def run_timed(
    label: str,
    cmd: list[str],
    cwd: Path,
    env: dict[str, str],
) -> dict[str, Any]:
    log_dir = WORK_DIR / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    time_file = log_dir / f"{label}.time"
    stdout_file = log_dir / f"{label}.stdout"
    stderr_file = log_dir / f"{label}.stderr"

    full_cmd = ["/usr/bin/time", "-v", "-o", str(time_file), *cmd]
    print(f"  [run] {label}: {' '.join(cmd)}", flush=True)
    t0 = time.perf_counter()
    with stdout_file.open("wb") as out_fh, stderr_file.open("wb") as err_fh:
        proc = subprocess.run(
            full_cmd,
            cwd=str(cwd),
            env=env,
            stdout=out_fh,
            stderr=err_fh,
            check=False,
        )
    wall = time.perf_counter() - t0
    if proc.returncode != 0:
        err_tail = stderr_file.read_text(errors="replace")[-2000:]
        raise RuntimeError(
            f"step '{label}' failed with exit {proc.returncode}:\n{err_tail}"
        )

    time_txt = time_file.read_text(errors="replace")
    rss_kb = int(TIME_RSS_RE.search(time_txt).group(1))
    user_s = float(TIME_USER_RE.search(time_txt).group(1))
    sys_s = float(TIME_SYS_RE.search(time_txt).group(1))
    rec = {
        "wall_s": round(wall, 4),
        "user_s": round(user_s, 2),
        "sys_s": round(sys_s, 2),
        "peak_rss_kb": rss_kb,
        "peak_rss_mib": round(rss_kb / 1024.0, 2),
        "cmd": cmd,
    }
    print(
        f"        -> wall={rec['wall_s']:.3f}s  user={rec['user_s']:.2f}s  "
        f"sys={rec['sys_s']:.2f}s  peak_rss={rec['peak_rss_mib']:.2f} MiB",
        flush=True,
    )
    return rec


def clean_env_base() -> dict[str, str]:
    env = dict(os.environ)
    env.pop("SYNTEN_LAST_DIR", None)
    env.pop("SYNTEN_BINARY_PATH", None)
    return env


def env_no_last() -> dict[str, str]:
    env = clean_env_base()
    env["PATH"] = ""
    return env


def env_npm_no_system_last() -> dict[str, str]:
    env = clean_env_base()
    env["PATH"] = str(NODE_BIN.parent)
    return env


def env_with_pinned_last() -> dict[str, str]:
    env = clean_env_base()
    env["PATH"] = f"{LAST_BIN_DIR}:{env.get('PATH', '')}"
    return env


def count_lines(path: Path) -> int:
    n = 0
    with path.open("rb") as fh:
        for _ in fh:
            n += 1
    return n


def parse_anchors(path: Path) -> list[list[tuple[str, str, str]]]:
    blocks: list[list[tuple[str, str, str]]] = []
    cur: list[tuple[str, str, str]] = []
    with path.open("r", encoding="utf-8") as fh:
        for raw in fh:
            line = raw.strip()
            if not line:
                continue
            if line.startswith("#"):
                if cur:
                    blocks.append(cur)
                    cur = []
                continue
            parts = line.split("\t")
            cur.append((parts[0], parts[1], parts[2]))
    if cur:
        blocks.append(cur)
    return blocks


def load_bed_ranks(path: Path) -> dict[str, tuple[str, int]]:
    rows = []
    with path.open("r", encoding="utf-8") as fh:
        for line in fh:
            if not line.strip():
                continue
            p = line.rstrip("\n").split("\t")
            rows.append((p[0], int(p[1]) + 1, p[3]))
    rows.sort(key=lambda r: (natsort_key(r[0]), r[1], r[2]))
    return {
        gene_id: (seqid, rank) for rank, (seqid, _start, gene_id) in enumerate(rows)
    }


def analyze_quota_graph(
    anchors_path: Path,
    qbed_ranks: dict[str, tuple[str, int]],
    sbed_ranks: dict[str, tuple[str, int]],
    qa: int,
    qb: int,
    selected_ids_path: Path,
    nm: int = 10,
) -> dict[str, Any]:
    """Compute exact QUOTA-ALIGN overlap cliques, presolved connected components,
    and verify feasibility + objective value of selected_ids_path."""
    blocks = parse_anchors(anchors_path)
    weights: list[int] = []
    x_intervals: dict[str, list[tuple[int, int, int]]] = defaultdict(list)
    y_intervals: dict[str, list[tuple[int, int, int]]] = defaultdict(list)

    for block_id, blk in enumerate(blocks):
        qset = {q for q, _s, _sc in blk}
        sset = {s for _q, s, _sc in blk}
        w = min(len(qset), len(sset))
        weights.append(w)

        q_ranks = [qbed_ranks[g] for g in qset if g in qbed_ranks]
        s_ranks = [sbed_ranks[g] for g in sset if g in sbed_ranks]
        if not q_ranks or not s_ranks:
            continue
        qchr = q_ranks[0][0]
        schr = s_ranks[0][0]
        qmin = min(r for _c, r in q_ranks)
        qmax = max(r for _c, r in q_ranks) - nm
        if qmax < qmin:
            qmin, qmax = qmax, qmin
        smin = min(r for _c, r in s_ranks)
        smax = max(r for _c, r in s_ranks) - nm
        if smax < smin:
            smin, smax = smax, smin
        x_intervals[qchr].append((qmin, qmax, block_id))
        y_intervals[schr].append((smin, smax, block_id))

    def sweep_cliques(
        by_chr: dict[str, list[tuple[int, int, int]]], cap: int
    ) -> list[tuple[tuple[int, ...], int]]:
        cliques: list[tuple[tuple[int, ...], int]] = []
        for _chr, ivs in sorted(by_chr.items()):
            events: list[tuple[int, int, int]] = []
            for lo, hi, bid in ivs:
                events.append((lo, 0, bid))
                events.append((hi, 1, bid))
            events.sort()
            active: set[int] = set()
            prev_added = False
            for _pos, kind, bid in events:
                if kind == 0:
                    active.add(bid)
                    prev_added = True
                else:
                    if prev_added and len(active) > cap:
                        cliques.append((tuple(sorted(active)), cap))
                    active.discard(bid)
                    prev_added = False
        return cliques

    raw_constraints = sweep_cliques(x_intervals, qb) + sweep_cliques(y_intervals, qa)

    # Presolve subset-dominated constraints (exact mirror of src/quota.rs)
    cands = sorted(
        {(vs, cap) for vs, cap in raw_constraints if len(vs) > cap},
        key=lambda c: (-len(c[0]), c[1], c[0]),
    )
    kept: list[tuple[tuple[int, ...], int]] = []
    var_to_kept: dict[int, list[int]] = defaultdict(list)
    kept_sets: list[set[int]] = []
    for vs, cap in cands:
        min_var = min(vs, key=lambda v: len(var_to_kept[v]))
        dominated = False
        vs_set = set(vs)
        for k_idx in var_to_kept[min_var]:
            k_vs, k_cap = kept[k_idx]
            if k_cap <= cap and vs_set.issubset(kept_sets[k_idx]):
                dominated = True
                break
        if not dominated:
            k_idx = len(kept)
            kept.append((vs, cap))
            kept_sets.append(vs_set)
            for v in vs:
                var_to_kept[v].append(k_idx)

    # Connected components after presolve
    n = len(blocks)
    parent = list(range(n))

    def find(x: int) -> int:
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    def union(a: int, b: int) -> None:
        ra, rb = find(a), find(b)
        if ra != rb:
            if ra < rb:
                parent[rb] = ra
            else:
                parent[ra] = rb

    degree = [0] * n
    for vs, _cap in kept:
        degree[vs[0]] += 1
        for v in vs[1:]:
            degree[v] += 1
            union(vs[0], v)

    comp_vars: dict[int, list[int]] = defaultdict(list)
    comp_cons: dict[int, int] = defaultdict(int)
    free_vars = 0
    for v in range(n):
        if degree[v] == 0:
            free_vars += 1
        else:
            comp_vars[find(v)].append(v)
    for vs, _cap in kept:
        comp_cons[find(vs[0])] += 1

    comp_sizes = sorted(
        [(len(vs), comp_cons[r]) for r, vs in comp_vars.items()], reverse=True
    )

    txt = selected_ids_path.read_text(encoding="utf-8").strip()
    selected = [int(x) for x in txt.split(",") if x] if txt else []
    sel_set = set(selected)
    violations = sum(
        1 for vs, cap in raw_constraints if sum(1 for v in vs if v in sel_set) > cap
    )
    objective = sum(weights[i] for i in selected)

    return {
        "input_blocks": n,
        "raw_constraints": len(raw_constraints),
        "presolved_constraints": len(kept),
        "free_vars": free_vars,
        "constrained_vars": n - free_vars,
        "component_count": len(comp_sizes),
        "max_component_vars": comp_sizes[0][0] if comp_sizes else 0,
        "max_component_constraints": comp_sizes[0][1] if comp_sizes else 0,
        "top5_components_vars_cons": comp_sizes[:5],
        "selected_blocks": len(selected),
        "objective": objective,
        "constraint_violations": violations,
    }


def compare_anchors(a_path: Path, b_path: Path) -> dict[str, Any]:
    a_blks = parse_anchors(a_path)
    b_blks = parse_anchors(b_path)
    a_rows = sum(len(b) for b in a_blks)
    b_rows = sum(len(b) for b in b_blks)
    exact_bytes = a_path.read_bytes() == b_path.read_bytes()
    exact_blocks = a_blks == b_blks
    a_pairs = {(q, s) for b in a_blks for q, s, _ in b}
    b_pairs = {(q, s) for b in b_blks for q, s, _ in b}
    inter = len(a_pairs & b_pairs)
    union = len(a_pairs | b_pairs)
    return {
        "a_blocks": len(a_blks),
        "b_blocks": len(b_blks),
        "a_anchors": a_rows,
        "b_anchors": b_rows,
        "exact_bytes": exact_bytes,
        "exact_blocks": exact_blocks,
        "pair_jaccard": round(inter / union, 6) if union else 1.0,
        "only_in_a_pairs": len(a_pairs - b_pairs),
        "only_in_b_pairs": len(b_pairs - a_pairs),
    }


def compare_orthologs(a_path: Path, b_path: Path) -> dict[str, Any]:
    a_lines = [ln.strip() for ln in a_path.read_text().splitlines() if ln.strip()]
    b_lines = [ln.strip() for ln in b_path.read_text().splitlines() if ln.strip()]
    a_set = set(a_lines)
    b_set = set(b_lines)
    inter = len(a_set & b_set)
    union = len(a_set | b_set)
    return {
        "a_count": len(a_lines),
        "b_count": len(b_lines),
        "exact_bytes": a_path.read_bytes() == b_path.read_bytes(),
        "exact_set": a_set == b_set,
        "jaccard": round(inter / union, 6) if union else 1.0,
        "only_in_a": len(a_set - b_set),
        "only_in_b": len(b_set - a_set),
    }


results: dict[str, Any] = {
    "system": {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "cpus_used": CPUS,
        "synten_version": subprocess.check_output(
            [str(SYNTEN_BIN), "--version"], text=True
        ).strip(),
        "lastdb_version": subprocess.check_output(
            [str(LAST_BIN_DIR / "lastdb"), "--version"], text=True
        ).strip(),
        "lastal_version": subprocess.check_output(
            [str(LAST_BIN_DIR / "lastal"), "--version"], text=True
        ).strip(),
        "node_version": subprocess.check_output(
            [str(NODE_BIN), "--version"], text=True
        ).strip(),
        "jcvi_version": subprocess.check_output(
            [
                str(JCVI_PYTHON),
                "-c",
                "import jcvi, ortools; print(f'jcvi={jcvi.__version__} ortools={ortools.__version__}')",
            ],
            text=True,
        ).strip(),
    },
    "dataset": json.loads((DATA_DIR / "dataset-metadata.json").read_text()),
    "timings": {},
    "disk_bytes": {},
    "quota_analysis": {},
    "parity": {},
}

# ---------------------------------------------------------------------------
# 1. Isolated lastdb -p index build (mtru.pep)
# ---------------------------------------------------------------------------
iso_db_dir = WORK_DIR / "iso-lastdb"
shutil.rmtree(iso_db_dir, ignore_errors=True)
iso_db_dir.mkdir(parents=True)
results["timings"]["isolated_lastdb"] = run_timed(
    "isolated_lastdb",
    [str(LAST_BIN_DIR / "lastdb"), "-p", str(iso_db_dir / "mtru"), str(DATA_DIR / "mtru.pep")],
    cwd=iso_db_dir,
    env=clean_env_base(),
)
results["disk_bytes"]["lastdb_index_dir"] = dir_bytes(iso_db_dir)

# ---------------------------------------------------------------------------
# 2. Cargo release synten
# ---------------------------------------------------------------------------
cache_dir = WORK_DIR / "synten-cache"
shutil.rmtree(cache_dir, ignore_errors=True)
cache_dir.mkdir(parents=True)

cargo_cold_dir = WORK_DIR / "cargo-cold-auto"
shutil.rmtree(cargo_cold_dir, ignore_errors=True)
link_inputs(cargo_cold_dir)
prov_path = cargo_cold_dir / "provenance.json"

results["timings"]["cargo_cold_live_auto"] = run_timed(
    "cargo_cold_live_auto",
    [
        str(SYNTEN_BIN),
        "ortholog",
        "gmax",
        "mtru",
        "--dbtype",
        "prot",
        "--cpus",
        str(CPUS),
        "--compress",
        "auto",
        "--last-dir",
        str(LAST_BIN_DIR),
        "--cache-dir",
        str(cache_dir),
        "--provenance",
        str(prov_path),
    ],
    cwd=cargo_cold_dir,
    env=env_no_last(),
)
results["disk_bytes"]["synten_cache_dir"] = dir_bytes(cache_dir)
results["disk_bytes"]["synten_last_zst"] = (cargo_cold_dir / "gmax.mtru.last.zst").stat().st_size
results["disk_bytes"]["synten_filtered_zst"] = (
    cargo_cold_dir / "gmax.mtru.last.filtered.zst"
).stat().st_size
results["disk_bytes"]["synten_anchors"] = (cargo_cold_dir / "gmax.mtru.anchors").stat().st_size
results["disk_bytes"]["synten_lifted_anchors"] = (
    cargo_cold_dir / "gmax.mtru.lifted.anchors"
).stat().st_size

# Warm reused-index live ortholog (Cargo release, --force-align)
cargo_warm_dir = WORK_DIR / "cargo-warm-auto"
shutil.rmtree(cargo_warm_dir, ignore_errors=True)
link_inputs(cargo_warm_dir)
results["timings"]["cargo_warm_live_auto"] = run_timed(
    "cargo_warm_live_auto",
    [
        str(SYNTEN_BIN),
        "ortholog",
        "gmax",
        "mtru",
        "--dbtype",
        "prot",
        "--cpus",
        str(CPUS),
        "--compress",
        "auto",
        "--force-align",
        "--last-dir",
        str(LAST_BIN_DIR),
        "--cache-dir",
        str(cache_dir),
    ],
    cwd=cargo_warm_dir,
    env=env_no_last(),
)

# Saved-hit downstream ortholog (Cargo release, --compress auto, reusing .last.zst, zero LAST)
cargo_saved_dir = WORK_DIR / "cargo-saved-auto"
shutil.rmtree(cargo_saved_dir, ignore_errors=True)
link_inputs(cargo_saved_dir)
(cargo_saved_dir / "gmax.mtru.last.zst").symlink_to(cargo_cold_dir / "gmax.mtru.last.zst")
results["timings"]["cargo_saved_ortholog_auto"] = run_timed(
    "cargo_saved_ortholog_auto",
    [str(SYNTEN_BIN), "ortholog", "gmax", "mtru", "--compress", "auto"],
    cwd=cargo_saved_dir,
    env=env_no_last(),
)

# Decompress .last.zst to plain .last for plain-text / --jcvi-compat and per-stage timings
plain_last = WORK_DIR / "gmax.mtru.last.plain"
with plain_last.open("wb") as out_fh:
    subprocess.run(
        [str(ZSTD_BIN), "-dc", str(cargo_cold_dir / "gmax.mtru.last.zst")],
        stdout=out_fh,
        check=True,
    )
results["disk_bytes"]["plain_last"] = plain_last.stat().st_size
results["raw_last_lines"] = count_lines(plain_last)

# Saved-hit --jcvi-compat (plain .last -> plain .filtered -> .anchors -> .lifted.anchors)
cargo_compat_dir = WORK_DIR / "cargo-saved-compat"
shutil.rmtree(cargo_compat_dir, ignore_errors=True)
link_inputs(cargo_compat_dir)
(cargo_compat_dir / "gmax.mtru.last").symlink_to(plain_last)
results["timings"]["cargo_saved_ortholog_compat"] = run_timed(
    "cargo_saved_ortholog_compat",
    [str(SYNTEN_BIN), "ortholog", "gmax", "mtru", "--jcvi-compat"],
    cwd=cargo_compat_dir,
    env=env_no_last(),
)
results["disk_bytes"]["plain_filtered"] = (
    cargo_compat_dir / "gmax.mtru.last.filtered"
).stat().st_size
results["filtered_lines"] = count_lines(cargo_compat_dir / "gmax.mtru.last.filtered")

# Isolated Rust stages (plain & zstd)
cargo_stages_dir = WORK_DIR / "cargo-stages"
shutil.rmtree(cargo_stages_dir, ignore_errors=True)
link_inputs(cargo_stages_dir)
(cargo_stages_dir / "gmax.mtru.last").symlink_to(plain_last)
(cargo_stages_dir / "gmax.mtru.last.zst").symlink_to(cargo_cold_dir / "gmax.mtru.last.zst")

results["timings"]["cargo_stage_blastfilter_zst"] = run_timed(
    "cargo_stage_blastfilter_zst",
    [
        str(SYNTEN_BIN),
        "blastfilter",
        "gmax.mtru.last.zst",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
        "--compress",
        "auto",
    ],
    cwd=cargo_stages_dir,
    env=env_no_last(),
)
results["timings"]["cargo_stage_blastfilter_plain"] = run_timed(
    "cargo_stage_blastfilter_plain",
    [
        str(SYNTEN_BIN),
        "blastfilter",
        "gmax.mtru.last",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
        "--compress",
        "none",
    ],
    cwd=cargo_stages_dir,
    env=env_no_last(),
)
results["timings"]["cargo_stage_scan_plain"] = run_timed(
    "cargo_stage_scan_plain",
    [
        str(SYNTEN_BIN),
        "scan",
        "gmax.mtru.last.filtered",
        "gmax.mtru.anchors",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
    ],
    cwd=cargo_stages_dir,
    env=env_no_last(),
)
results["timings"]["cargo_stage_liftover_plain"] = run_timed(
    "cargo_stage_liftover_plain",
    [
        str(SYNTEN_BIN),
        "liftover",
        "gmax.mtru.last",
        "gmax.mtru.anchors",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
        "-o",
        "gmax.mtru.lifted.anchors",
    ],
    cwd=cargo_stages_dir,
    env=env_no_last(),
)

# Cargo quota (1:1, 2:1, 2:2 on .lifted.anchors + 1:1 on .anchors)
for ratio in ("1:1", "2:1", "2:2"):
    tag = ratio.replace(":", "x")
    results["timings"][f"cargo_quota_lifted_{tag}"] = run_timed(
        f"cargo_quota_lifted_{tag}",
        [
            str(SYNTEN_BIN),
            "quota",
            "gmax.mtru.lifted.anchors",
            "--qbed",
            "gmax.bed",
            "--sbed",
            "mtru.bed",
            "--quota",
            ratio,
            "--screen",
        ],
        cwd=cargo_stages_dir,
        env=env_no_last(),
    )
results["timings"]["cargo_quota_raw_1x1"] = run_timed(
    "cargo_quota_raw_1x1",
    [
        str(SYNTEN_BIN),
        "quota",
        "gmax.mtru.anchors",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
        "--quota",
        "1:1",
        "--screen",
    ],
    cwd=cargo_stages_dir,
    env=env_no_last(),
)

# Cargo ortholog --full (canonical & --jcvi-compat on saved plain .last)
cargo_full_canon_dir = WORK_DIR / "cargo-full-canon"
shutil.rmtree(cargo_full_canon_dir, ignore_errors=True)
link_inputs(cargo_full_canon_dir)
(cargo_full_canon_dir / "gmax.mtru.last").symlink_to(plain_last)
results["timings"]["cargo_full_canon"] = run_timed(
    "cargo_full_canon",
    [str(SYNTEN_BIN), "ortholog", "gmax", "mtru", "--full", "--compress", "none"],
    cwd=cargo_full_canon_dir,
    env=env_no_last(),
)

cargo_full_compat_dir = WORK_DIR / "cargo-full-compat"
shutil.rmtree(cargo_full_compat_dir, ignore_errors=True)
link_inputs(cargo_full_compat_dir)
(cargo_full_compat_dir / "gmax.mtru.last").symlink_to(plain_last)
results["timings"]["cargo_full_compat"] = run_timed(
    "cargo_full_compat",
    [str(SYNTEN_BIN), "ortholog", "gmax", "mtru", "--full", "--jcvi-compat"],
    cwd=cargo_full_compat_dir,
    env=env_no_last(),
)

# ---------------------------------------------------------------------------
# 3. Packed npm synten bundle (NO system LAST on PATH)
# ---------------------------------------------------------------------------
npm_warm_dir = WORK_DIR / "npm-warm-auto"
shutil.rmtree(npm_warm_dir, ignore_errors=True)
link_inputs(npm_warm_dir)
results["timings"]["npm_warm_live_auto"] = run_timed(
    "npm_warm_live_auto",
    [
        str(NODE_BIN),
        str(NPM_SYNTEN_BIN),
        "ortholog",
        "gmax",
        "mtru",
        "--dbtype",
        "prot",
        "--cpus",
        str(CPUS),
        "--compress",
        "auto",
        "--force-align",
        "--cache-dir",
        str(cache_dir),
    ],
    cwd=npm_warm_dir,
    env=env_npm_no_system_last(),
)

npm_saved_dir = WORK_DIR / "npm-saved-auto"
shutil.rmtree(npm_saved_dir, ignore_errors=True)
link_inputs(npm_saved_dir)
(npm_saved_dir / "gmax.mtru.last.zst").symlink_to(cargo_cold_dir / "gmax.mtru.last.zst")
results["timings"]["npm_saved_ortholog_auto"] = run_timed(
    "npm_saved_ortholog_auto",
    [
        str(NODE_BIN),
        str(NPM_SYNTEN_BIN),
        "ortholog",
        "gmax",
        "mtru",
        "--compress",
        "auto",
    ],
    cwd=npm_saved_dir,
    env=env_npm_no_system_last(),
)

# ---------------------------------------------------------------------------
# 4. Pinned JCVI (tanghaibao/jcvi@90e3811) with exact same pinned LAST v1655
# ---------------------------------------------------------------------------
jcvi_live_dir = WORK_DIR / "jcvi-live"
shutil.rmtree(jcvi_live_dir, ignore_errors=True)
link_inputs(jcvi_live_dir)
results["timings"]["jcvi_cold_live"] = run_timed(
    "jcvi_cold_live",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.catalog",
        "ortholog",
        "gmax",
        "mtru",
        "--dbtype=prot",
        f"--cpus={CPUS}",
        "--no_dotplot",
    ],
    cwd=jcvi_live_dir,
    env=env_with_pinned_last(),
)
results["disk_bytes"]["jcvi_live_total_outputs"] = sum(
    p.stat().st_size
    for p in jcvi_live_dir.iterdir()
    if p.is_file() and not p.is_symlink()
)
results["disk_bytes"]["jcvi_last"] = (jcvi_live_dir / "gmax.mtru.last").stat().st_size
results["disk_bytes"]["jcvi_filtered"] = (
    jcvi_live_dir / "gmax.mtru.last.filtered"
).stat().st_size

# Isolated JCVI downstream stages (on exact same plain .last)
jcvi_stages_dir = WORK_DIR / "jcvi-stages"
shutil.rmtree(jcvi_stages_dir, ignore_errors=True)
link_inputs(jcvi_stages_dir)
(jcvi_stages_dir / "gmax.mtru.last").symlink_to(jcvi_live_dir / "gmax.mtru.last")

results["timings"]["jcvi_stage_blastfilter"] = run_timed(
    "jcvi_stage_blastfilter",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.blastfilter",
        "gmax.mtru.last",
        "--qbed=gmax.bed",
        "--sbed=mtru.bed",
    ],
    cwd=jcvi_stages_dir,
    env=env_with_pinned_last(),
)
results["timings"]["jcvi_stage_scan"] = run_timed(
    "jcvi_stage_scan",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.synteny",
        "scan",
        "gmax.mtru.last.filtered",
        "gmax.mtru.anchors",
        "--qbed=gmax.bed",
        "--sbed=mtru.bed",
    ],
    cwd=jcvi_stages_dir,
    env=env_with_pinned_last(),
)
results["timings"]["jcvi_stage_liftover"] = run_timed(
    "jcvi_stage_liftover",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.synteny",
        "liftover",
        "gmax.mtru.last",
        "gmax.mtru.anchors",
        "--qbed=gmax.bed",
        "--sbed=mtru.bed",
        "-o",
        "gmax.mtru.lifted.anchors",
    ],
    cwd=jcvi_stages_dir,
    env=env_with_pinned_last(),
)
for ratio in ("1:1", "2:1", "2:2"):
    tag = ratio.replace(":", "x")
    results["timings"][f"jcvi_quota_lifted_{tag}"] = run_timed(
        f"jcvi_quota_lifted_{tag}",
        [
            str(JCVI_PYTHON),
            "-m",
            "jcvi.compara.quota",
            "gmax.mtru.lifted.anchors",
            "--qbed=gmax.bed",
            "--sbed=mtru.bed",
            f"--quota={ratio}",
            "--screen",
        ],
        cwd=jcvi_stages_dir,
        env=env_with_pinned_last(),
    )
results["timings"]["jcvi_quota_raw_1x1"] = run_timed(
    "jcvi_quota_raw_1x1",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.quota",
        "gmax.mtru.anchors",
        "--qbed=gmax.bed",
        "--sbed=mtru.bed",
        "--quota=1:1",
        "--screen",
    ],
    cwd=jcvi_stages_dir,
    env=env_with_pinned_last(),
)

# JCVI saved-hit ortholog --full (reuses existing gmax.mtru.last)
jcvi_full_dir = WORK_DIR / "jcvi-full"
shutil.rmtree(jcvi_full_dir, ignore_errors=True)
link_inputs(jcvi_full_dir)
(jcvi_full_dir / "gmax.mtru.last").symlink_to(jcvi_live_dir / "gmax.mtru.last")
results["timings"]["jcvi_full_saved"] = run_timed(
    "jcvi_full_saved",
    [
        str(JCVI_PYTHON),
        "-m",
        "jcvi.compara.catalog",
        "ortholog",
        "gmax",
        "mtru",
        "--dbtype=prot",
        f"--cpus={CPUS}",
        "--full",
        "--no_dotplot",
    ],
    cwd=jcvi_full_dir,
    env=env_with_pinned_last(),
)

# ---------------------------------------------------------------------------
# 5. Parity & QUOTA-ALIGN Graph Analysis
# ---------------------------------------------------------------------------
print("==> Computing parity and QUOTA-ALIGN graph diagnostics", flush=True)
qbed_ranks = load_bed_ranks(DATA_DIR / "gmax.bed")
sbed_ranks = load_bed_ranks(DATA_DIR / "mtru.bed")

# Raw .last parity (verbatim + header-stripped data lines)
results["parity"]["raw_last"] = compare_raw_last_data(
    plain_last, jcvi_live_dir / "gmax.mtru.last"
)

# .filtered parity (exact + IEEE-754 subnormal E-value formatting vs real diffs)
results["parity"]["filtered"] = classify_filtered_diffs(
    cargo_compat_dir / "gmax.mtru.last.filtered",
    jcvi_live_dir / "gmax.mtru.last.filtered",
)

# Anchors & lifted anchors parity (synten compat & canonical vs JCVI)
results["parity"]["anchors_compat_vs_jcvi"] = compare_anchors(
    cargo_compat_dir / "gmax.mtru.anchors", jcvi_live_dir / "gmax.mtru.anchors"
)
results["parity"]["anchors_canon_vs_jcvi"] = compare_anchors(
    cargo_cold_dir / "gmax.mtru.anchors", jcvi_live_dir / "gmax.mtru.anchors"
)
results["parity"]["lifted_compat_vs_jcvi"] = compare_anchors(
    cargo_compat_dir / "gmax.mtru.lifted.anchors",
    jcvi_live_dir / "gmax.mtru.lifted.anchors",
)
results["parity"]["lifted_canon_vs_jcvi"] = compare_anchors(
    cargo_cold_dir / "gmax.mtru.lifted.anchors",
    jcvi_live_dir / "gmax.mtru.lifted.anchors",
)

# Cargo vs npm parity
results["parity"]["cargo_vs_npm_warm"] = {
    "anchors_exact_bytes": sha256_file(cargo_warm_dir / "gmax.mtru.anchors")
    == sha256_file(npm_warm_dir / "gmax.mtru.anchors"),
    "lifted_exact_bytes": sha256_file(cargo_warm_dir / "gmax.mtru.lifted.anchors")
    == sha256_file(npm_warm_dir / "gmax.mtru.lifted.anchors"),
}
results["parity"]["cargo_vs_npm_saved"] = {
    "anchors_exact_bytes": sha256_file(cargo_saved_dir / "gmax.mtru.anchors")
    == sha256_file(npm_saved_dir / "gmax.mtru.anchors"),
    "lifted_exact_bytes": sha256_file(cargo_saved_dir / "gmax.mtru.lifted.anchors")
    == sha256_file(npm_saved_dir / "gmax.mtru.lifted.anchors"),
}

# Quota graph diagnostics + parity
for label, anc_name, qa, qb in (
    ("lifted_1x1", "gmax.mtru.lifted.anchors", 1, 1),
    ("lifted_2x1", "gmax.mtru.lifted.anchors", 2, 1),
    ("lifted_2x2", "gmax.mtru.lifted.anchors", 2, 2),
    ("raw_1x1", "gmax.mtru.anchors", 1, 1),
):
    tag = f"{qa}x{qb}"
    prefix = anc_name[: -len(".anchors")]
    syn_ids = cargo_stages_dir / f"{prefix}.{tag}"
    jcv_ids = jcvi_stages_dir / f"{prefix}.{tag}"
    syn_info = analyze_quota_graph(
        cargo_stages_dir / anc_name, qbed_ranks, sbed_ranks, qa, qb, syn_ids
    )
    jcv_info = analyze_quota_graph(
        jcvi_stages_dir / anc_name, qbed_ranks, sbed_ranks, qa, qb, jcv_ids
    )
    syn_sel = set(syn_ids.read_text().strip().split(","))
    jcv_sel = set(jcv_ids.read_text().strip().split(","))
    results["quota_analysis"][label] = {
        "synten": syn_info,
        "jcvi": jcv_info,
        "objective_equal": syn_info["objective"] == jcv_info["objective"],
        "selected_ids_exact": syn_sel == jcv_sel,
        "selected_overlap": len(syn_sel & jcv_sel),
    }

# --full ortholog parity
results["parity"]["full_ortholog_compat_vs_jcvi"] = compare_orthologs(
    cargo_full_compat_dir / "gmax.mtru.ortholog",
    jcvi_full_dir / "gmax.mtru.ortholog",
)
results["parity"]["full_ortholog_canon_vs_jcvi"] = compare_orthologs(
    cargo_full_canon_dir / "gmax.mtru.ortholog",
    jcvi_full_dir / "gmax.mtru.ortholog",
)

# Post-quota parity: feed JCVI's exact 1x1.anchors into synten liftover -> mcscan -> cscore
# to verify 1x1.blocks and rbh byte-exact parity independent of tied 1:1 quota optima.
post_quota_dir = WORK_DIR / "post-quota-from-jcvi-1x1"
shutil.rmtree(post_quota_dir, ignore_errors=True)
link_inputs(post_quota_dir)
(post_quota_dir / "gmax.mtru.last").symlink_to(plain_last)
(post_quota_dir / "gmax.mtru.1x1.anchors").symlink_to(
    jcvi_full_dir / "gmax.mtru.1x1.anchors"
)

run_timed(
    "post_quota_synten_liftover",
    [
        str(SYNTEN_BIN),
        "liftover",
        "gmax.mtru.last",
        "gmax.mtru.1x1.anchors",
        "--qbed",
        "gmax.bed",
        "--sbed",
        "mtru.bed",
        "--dist",
        "20",
        "-o",
        "gmax.mtru.1x1.lifted.anchors",
    ],
    cwd=post_quota_dir,
    env=env_no_last(),
)
run_timed(
    "post_quota_synten_mcscan_ab",
    [
        str(SYNTEN_BIN),
        "mcscan",
        "gmax.bed",
        str(jcvi_full_dir / "gmax.mtru.1x1.lifted.anchors"),
        "--iter",
        "1",
        "-o",
        "gmax.mtru.1x1.blocks",
    ],
    cwd=post_quota_dir,
    env=env_no_last(),
)
run_timed(
    "post_quota_synten_cscore_rbh",
    [
        str(SYNTEN_BIN),
        "cscore",
        "gmax.mtru.last",
        "--cutoff",
        "0.9999",
        "-o",
        "gmax.mtru.rbh",
    ],
    cwd=post_quota_dir,
    env=env_no_last(),
)

post_quota_parity: dict[str, Any] = {
    "lifted_1x1_anchors": compare_anchors(
        post_quota_dir / "gmax.mtru.1x1.lifted.anchors",
        jcvi_full_dir / "gmax.mtru.1x1.lifted.anchors",
    ),
    "blocks_1x1_ab": {
        "synten_lines": count_lines(post_quota_dir / "gmax.mtru.1x1.blocks"),
        "jcvi_lines": count_lines(jcvi_full_dir / "gmax.mtru.1x1.blocks"),
        "exact_bytes": sha256_file(post_quota_dir / "gmax.mtru.1x1.blocks")
        == sha256_file(jcvi_full_dir / "gmax.mtru.1x1.blocks"),
        "synten_sha256": sha256_file(post_quota_dir / "gmax.mtru.1x1.blocks"),
        "jcvi_sha256": sha256_file(jcvi_full_dir / "gmax.mtru.1x1.blocks"),
    },
    "rbh": {
        **compare_orthologs(
            post_quota_dir / "gmax.mtru.rbh",
            jcvi_full_dir / "gmax.mtru.rbh",
        ),
        "synten_sha256": sha256_file(post_quota_dir / "gmax.mtru.rbh"),
        "jcvi_sha256": sha256_file(jcvi_full_dir / "gmax.mtru.rbh"),
    },
}
if (jcvi_full_dir / "mtru.gmax.1x1.blocks").is_file():
    swapped_1x1 = post_quota_dir / "mtru.gmax.1x1.lifted.anchors"
    with (
        (jcvi_full_dir / "gmax.mtru.1x1.lifted.anchors").open("r", encoding="utf-8") as src_fh,
        swapped_1x1.open("w", encoding="utf-8") as dst_fh,
    ):
        for line in src_fh:
            if line.startswith("#") or not line.strip():
                dst_fh.write(line)
            else:
                parts = line.rstrip("\n").split("\t")
                dst_fh.write(f"{parts[1]}\t{parts[0]}\t{parts[2]}\n")
    run_timed(
        "post_quota_synten_mcscan_ba",
        [
            str(SYNTEN_BIN),
            "mcscan",
            "mtru.bed",
            "mtru.gmax.1x1.lifted.anchors",
            "--iter",
            "1",
            "-o",
            "mtru.gmax.1x1.blocks",
        ],
        cwd=post_quota_dir,
        env=env_no_last(),
    )
    post_quota_parity["blocks_1x1_ba"] = {
        "synten_lines": count_lines(post_quota_dir / "mtru.gmax.1x1.blocks"),
        "jcvi_lines": count_lines(jcvi_full_dir / "mtru.gmax.1x1.blocks"),
        "exact_bytes": sha256_file(post_quota_dir / "mtru.gmax.1x1.blocks")
        == sha256_file(jcvi_full_dir / "mtru.gmax.1x1.blocks"),
        "synten_sha256": sha256_file(post_quota_dir / "mtru.gmax.1x1.blocks"),
        "jcvi_sha256": sha256_file(jcvi_full_dir / "mtru.gmax.1x1.blocks"),
    }
results["parity"]["post_quota_from_jcvi_1x1"] = post_quota_parity

OUT_JSON.parent.mkdir(parents=True, exist_ok=True)
OUT_JSON.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
print(f"==> Wrote benchmark results: {OUT_JSON}", flush=True)

if ASSERT_PARITY:
    failures: list[str] = []
    if not results["parity"]["raw_last"]["data_lines_exact"]:
        failures.append("raw .last data rows differ")
    if not results["parity"]["filtered"]["semantic_exact"]:
        failures.append(f".last.filtered real_diffs={results['parity']['filtered']['real_diffs']}")
    for k in (
        "anchors_compat_vs_jcvi",
        "anchors_canon_vs_jcvi",
        "lifted_compat_vs_jcvi",
        "lifted_canon_vs_jcvi",
    ):
        if not results["parity"][k]["exact_bytes"]:
            failures.append(f"{k} not byte-exact")
    for k in ("cargo_vs_npm_warm", "cargo_vs_npm_saved"):
        if not (
            results["parity"][k]["anchors_exact_bytes"]
            and results["parity"][k]["lifted_exact_bytes"]
        ):
            failures.append(f"{k} Cargo != npm")
    for label, qa_res in results["quota_analysis"].items():
        if not qa_res["objective_equal"]:
            failures.append(f"quota {label} objective mismatch")
        if qa_res["synten"]["constraint_violations"] != 0:
            failures.append(
                f"quota {label} synten has {qa_res['synten']['constraint_violations']} violations"
            )
    pq = results["parity"]["post_quota_from_jcvi_1x1"]
    if pq["lifted_1x1_anchors"]["pair_jaccard"] != 1.0:
        failures.append(
            f"post-quota 1x1.lifted.anchors pair_jaccard={pq['lifted_1x1_anchors']['pair_jaccard']}"
        )
    if not pq["blocks_1x1_ab"]["exact_bytes"]:
        failures.append("post-quota gmax.mtru.1x1.blocks not byte-exact")
    if not pq["rbh"]["exact_bytes"]:
        failures.append("post-quota gmax.mtru.rbh not byte-exact")
    if "blocks_1x1_ba" in pq and not pq["blocks_1x1_ba"]["exact_bytes"]:
        failures.append("post-quota mtru.gmax.1x1.blocks not byte-exact")
    if failures:
        raise AssertionError("PLANT PARITY FAILURES:\n  - " + "\n  - ".join(failures))
    print("==> ALL G. MAX x M. TRUNCATULA E2E PARITY CHECKS PASSED!", flush=True)
PYEOF
