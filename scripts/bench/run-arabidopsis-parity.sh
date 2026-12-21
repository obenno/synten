#!/usr/bin/env bash
# Local-only reproducible full end-to-end Arabidopsis CDS parity runner:
#   LAST v1655 (lastdb/lastal) -> blastfilter -> scan -> liftover -> screen/simple/depth/summary -> quota 1:1 -> --full
# Compares `synten` against pinned JCVI MCscan (`tanghaibao/jcvi@90e3811`) on real
# Ensembl Plants release-63 A. thaliana TAIR10 (27,628 CDS) x A. lyrata v1.0 (32,667 CDS),
# matching ShinySyn's CDS workflow (`--dbtype nucl --cscore=0.7 --no_strip_names --no_dotplot`).
#
# NOT run in CI. Caches downloads/builds under `--work-dir` (default: /data/tmp/synten-arabidopsis-parity).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

WORK_DIR="/data/tmp/synten-arabidopsis-parity"
CPUS="16"
SYNTEN_BIN=""
LAST_DIR=""
JCVI_PYTHON=""
KEEP_RUNS="0"

usage() {
  cat <<'EOF'
Usage: scripts/bench/run-arabidopsis-parity.sh [options]

Local-only end-to-end live Arabidopsis CDS parity test (`synten` vs pinned `jcvi@90e3811`).

Options:
  --work-dir <dir>       Working/cache directory (default: /data/tmp/synten-arabidopsis-parity)
  --cpus <N>             Threads for LAST and synten (default: 16)
  --synten-bin <path>    Path to release synten binary (default: builds into <work-dir>/target)
  --last-dir <dir>       Directory containing pinned lastdb & lastal (default: builds v1655 via scripts/build-last.sh)
  --jcvi-python <path>   Python executable with pinned jcvi@90e3811 + ortools (default: creates uv venv)
  --keep-runs            Keep per-run artifact directories under <work-dir>/runs/ after verification
  -h, --help             Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --work-dir)
      [[ $# -ge 2 ]] || { echo "error: --work-dir requires a value" >&2; exit 2; }
      WORK_DIR="$2"; shift 2 ;;
    --cpus)
      [[ $# -ge 2 ]] || { echo "error: --cpus requires a value" >&2; exit 2; }
      CPUS="$2"; shift 2 ;;
    --synten-bin)
      [[ $# -ge 2 ]] || { echo "error: --synten-bin requires a value" >&2; exit 2; }
      SYNTEN_BIN="$2"; shift 2 ;;
    --last-dir)
      [[ $# -ge 2 ]] || { echo "error: --last-dir requires a value" >&2; exit 2; }
      LAST_DIR="$2"; shift 2 ;;
    --jcvi-python)
      [[ $# -ge 2 ]] || { echo "error: --jcvi-python requires a value" >&2; exit 2; }
      JCVI_PYTHON="$2"; shift 2 ;;
    --keep-runs)
      KEEP_RUNS="1"; shift ;;
    -h|--help)
      usage; exit 0 ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage >&2
      exit 2 ;;
  esac
done

mkdir -p "${WORK_DIR}"
DATA_DIR="${WORK_DIR}/data"
RUNS_DIR="${WORK_DIR}/runs"

# 1. Prepare real genome-level Arabidopsis CDS + BED inputs (cached in <work-dir>/data)
if [[ ! -f "${DATA_DIR}/ath.cds" || ! -f "${DATA_DIR}/aly.cds" || ! -f "${DATA_DIR}/ath.bed" || ! -f "${DATA_DIR}/aly.bed" ]]; then
  python3 "${SCRIPT_DIR}/prepare-arabidopsis-cds.py" --out-dir "${DATA_DIR}"
else
  echo "==> Reusing cached Arabidopsis CDS + BED inputs in ${DATA_DIR}"
fi

# 2. Build pinned LAST v1655 if --last-dir not supplied
if [[ -z "${LAST_DIR}" ]]; then
  LAST_INSTALL="${WORK_DIR}/last-1655"
  if [[ ! -x "${LAST_INSTALL}/bin/lastdb" || ! -x "${LAST_INSTALL}/bin/lastal" ]]; then
    echo "==> Building pinned LAST v1655 into ${LAST_INSTALL}"
    "${REPO_ROOT}/scripts/build-last.sh" --out-dir "${LAST_INSTALL}" --jobs "${CPUS}"
  else
    echo "==> Reusing cached LAST v1655 in ${LAST_INSTALL}/bin"
  fi
  LAST_DIR="${LAST_INSTALL}/bin"
fi

# 3. Build release synten binary if --synten-bin not supplied
if [[ -z "${SYNTEN_BIN}" ]]; then
  echo "==> Building release synten binary (CARGO_TARGET_DIR=${WORK_DIR}/target)"
  CARGO_TARGET_DIR="${WORK_DIR}/target" cargo build --release --manifest-path "${REPO_ROOT}/Cargo.toml"
  SYNTEN_BIN="${WORK_DIR}/target/release/synten"
fi

# 4. Provision pinned jcvi@90e3811 + ortools venv if --jcvi-python not supplied
if [[ -z "${JCVI_PYTHON}" ]]; then
  VENV_DIR="${WORK_DIR}/venv-jcvi"
  if [[ ! -x "${VENV_DIR}/bin/python" ]]; then
    echo "==> Creating pinned jcvi@90e3811 venv in ${VENV_DIR}"
    uv venv --python 3.12 "${VENV_DIR}"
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

rm -rf "${RUNS_DIR}"
mkdir -p "${RUNS_DIR}"

echo "==> Running full live CDS parity suite (synten vs jcvi@90e3811, LAST v1655, cpus=${CPUS})"
python3 - \
  "${SCRIPT_DIR}" \
  "${DATA_DIR}" \
  "${RUNS_DIR}" \
  "${SYNTEN_BIN}" \
  "${LAST_DIR}" \
  "${JCVI_PYTHON}" \
  "${CPUS}" \
  "${WORK_DIR}/parity-summary.json" <<'PYEOF'
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

script_dir = Path(sys.argv[1])
data_dir = Path(sys.argv[2])
runs_dir = Path(sys.argv[3])
synten_bin = Path(os.path.abspath(sys.argv[4]))
last_dir = Path(os.path.abspath(sys.argv[5]))
jcvi_python = Path(os.path.abspath(sys.argv[6]))
cpus = sys.argv[7]
summary_out = Path(sys.argv[8])

sys.path.insert(0, str(script_dir))
from bench_utils import classify_filtered_diffs, compare_raw_last_data, sha256_file  # noqa: E402

RSS_RE = re.compile(r"Maximum resident set size \(kbytes\):\s+(\d+)")


def stage_inputs(dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    for name in ("ath.bed", "ath.cds", "aly.bed", "aly.cds"):
        src = data_dir / name
        dst = dest / name
        if dst.exists() or dst.is_symlink():
            dst.unlink()
        os.symlink(src, dst)


def run_timed(
    label: str,
    cmd: list[str],
    cwd: Path,
    env: dict[str, str],
    stdout_path: Path | None = None,
    stderr_path: Path | None = None,
) -> dict[str, object]:
    time_bin = shutil.which("/usr/bin/time") or shutil.which("time")
    time_log = cwd / f".time-{re.sub(r'[^A-Za-z0-9_.-]+', '_', label)}.txt"
    full_cmd = [time_bin, "-v", "-o", str(time_log), *cmd] if time_bin else cmd

    t0 = time.perf_counter()
    if stdout_path and stderr_path:
        with stdout_path.open("wb") as out_fh, stderr_path.open("wb") as err_fh:
            proc = subprocess.run(full_cmd, cwd=cwd, env=env, stdout=out_fh, stderr=err_fh)
    elif stdout_path:
        with stdout_path.open("wb") as out_fh:
            proc = subprocess.run(full_cmd, cwd=cwd, env=env, stdout=out_fh, stderr=subprocess.PIPE)
    elif stderr_path:
        with stderr_path.open("wb") as err_fh:
            proc = subprocess.run(full_cmd, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=err_fh)
    else:
        proc = subprocess.run(full_cmd, cwd=cwd, env=env, capture_output=True)
    wall = time.perf_counter() - t0

    if proc.returncode != 0:
        err_msg = ""
        if stderr_path and stderr_path.exists():
            err_msg = stderr_path.read_text(encoding="utf-8", errors="replace")[-2000:]
        elif proc.stderr:
            err_msg = proc.stderr.decode("utf-8", errors="replace")[-2000:]
        raise RuntimeError(f"[{label}] exited {proc.returncode}:\n{err_msg}")

    rss_mib = None
    if time_log.exists():
        m = RSS_RE.search(time_log.read_text(encoding="utf-8", errors="replace"))
        if m:
            rss_mib = round(int(m.group(1)) / 1024.0, 2)
        time_log.unlink()

    print(f"  [{label}] wall={wall:.3f}s peak_rss={rss_mib} MiB")
    return {"wall_s": round(wall, 3), "peak_rss_mib": rss_mib}


def assert_byte_exact(label: str, a_path: Path, b_path: Path) -> dict[str, object]:
    sha_a = sha256_file(a_path)
    sha_b = sha256_file(b_path)
    ok = sha_a == sha_b
    res = {
        "exact_bytes": ok,
        "synten_bytes": a_path.stat().st_size,
        "jcvi_bytes": b_path.stat().st_size,
        "sha256": sha_a,
    }
    if not ok:
        raise AssertionError(
            f"PARITY FAILURE on {label}: synten={a_path} ({sha_a}) != jcvi={b_path} ({sha_b})"
        )
    print(f"  [PASS] {label}: 100% byte-exact ({res['synten_bytes']:,} B, sha256={sha_a[:12]}...)")
    return res


jcvi_env = os.environ.copy()
jcvi_env["PATH"] = f"{last_dir}:{jcvi_python.parent}:{jcvi_env.get('PATH', '')}"

synten_live_env = os.environ.copy()
synten_offline_env = os.environ.copy()
synten_offline_env["PATH"] = ""
synten_offline_env.pop("SYNTEN_LAST_DIR", None)

timings: dict[str, dict[str, object]] = {}
parity: dict[str, object] = {}

# --- A. JCVI live CDS ortholog + downstream stages ---
jcvi_dir = runs_dir / "jcvi"
stage_inputs(jcvi_dir)
timings["jcvi_live_ortholog"] = run_timed(
    "jcvi_live_ortholog",
    [
        str(jcvi_python),
        "-m",
        "jcvi.compara.catalog",
        "ortholog",
        "ath",
        "aly",
        "--dbtype=nucl",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
    ],
    jcvi_dir,
    jcvi_env,
    stderr_path=jcvi_dir / "ortholog.stderr",
)
timings["jcvi_screen"] = run_timed(
    "jcvi_screen",
    [
        str(jcvi_python),
        "-m",
        "jcvi.compara.synteny",
        "screen",
        "--minspan=30",
        "--simple",
        "ath.aly.anchors",
        "ath.aly.anchors.new",
    ],
    jcvi_dir,
    jcvi_env,
    stderr_path=jcvi_dir / "screen.stderr",
)
timings["jcvi_depth"] = run_timed(
    "jcvi_depth",
    [
        str(jcvi_python),
        "-m",
        "jcvi.compara.synteny",
        "depth",
        "ath.aly.anchors",
        "--depthfile=ath.aly.anchors.depth",
    ],
    jcvi_dir,
    jcvi_env,
    stderr_path=jcvi_dir / "depth.stderr",
)
timings["jcvi_quota_1x1"] = run_timed(
    "jcvi_quota_1x1",
    [
        str(jcvi_python),
        "-m",
        "jcvi.compara.quota",
        "--quota=1:1",
        "--screen",
        "ath.aly.lifted.anchors",
    ],
    jcvi_dir,
    jcvi_env,
    stderr_path=jcvi_dir / "quota.stderr",
)

jcvi_full_dir = runs_dir / "jcvi_full"
stage_inputs(jcvi_full_dir)
os.symlink(jcvi_dir / "ath.aly.last", jcvi_full_dir / "ath.aly.last")
timings["jcvi_full"] = run_timed(
    "jcvi_full",
    [
        str(jcvi_python),
        "-m",
        "jcvi.compara.catalog",
        "ortholog",
        "ath",
        "aly",
        "--dbtype=nucl",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
        "--full",
    ],
    jcvi_full_dir,
    jcvi_env,
    stderr_path=jcvi_full_dir / "full.stderr",
)

# --- B. synten live CDS ortholog (cold + warm index cache) + downstream stages ---
synten_dir = runs_dir / "synten_compat"
cache_dir = runs_dir / "synten_cache"
stage_inputs(synten_dir)
timings["synten_live_cold"] = run_timed(
    "synten_live_cold",
    [
        str(synten_bin),
        "catalog",
        "ortholog",
        "ath",
        "aly",
        "--dbtype",
        "nucl",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
        "--jcvi-compat",
        "--last-dir",
        str(last_dir),
        "--cache-dir",
        str(cache_dir),
    ],
    synten_dir,
    synten_live_env,
    stderr_path=synten_dir / "ortholog_cold.stderr",
)
timings["synten_live_warm"] = run_timed(
    "synten_live_warm",
    [
        str(synten_bin),
        "catalog",
        "ortholog",
        "ath",
        "aly",
        "--dbtype",
        "nucl",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
        "--jcvi-compat",
        "--force-align",
        "--last-dir",
        str(last_dir),
        "--cache-dir",
        str(cache_dir),
    ],
    synten_dir,
    synten_live_env,
    stderr_path=synten_dir / "ortholog_warm.stderr",
)
timings["synten_screen"] = run_timed(
    "synten_screen",
    [
        str(synten_bin),
        "synteny",
        "screen",
        "--minspan=30",
        "--simple",
        "ath.aly.anchors",
        "ath.aly.anchors.new",
    ],
    synten_dir,
    synten_offline_env,
)
timings["synten_depth"] = run_timed(
    "synten_depth",
    [
        str(synten_bin),
        "synteny",
        "depth",
        "ath.aly.anchors",
        "--depthfile=ath.aly.anchors.depth",
    ],
    synten_dir,
    synten_offline_env,
    stdout_path=synten_dir / "depth.stdout",
)
timings["synten_quota_1x1"] = run_timed(
    "synten_quota_1x1",
    [
        str(synten_bin),
        "quota",
        "--quota=1:1",
        "--screen",
        "ath.aly.lifted.anchors",
    ],
    synten_dir,
    synten_offline_env,
)

# --- C. synten offline replay + --full (PATH="" -> zero LAST binaries) ---
synten_offline_dir = runs_dir / "synten_offline"
stage_inputs(synten_offline_dir)
os.symlink(jcvi_dir / "ath.aly.last", synten_offline_dir / "ath.aly.last")
timings["synten_offline_ortholog"] = run_timed(
    "synten_offline_ortholog",
    [
        str(synten_bin),
        "catalog",
        "ortholog",
        "ath",
        "aly",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
        "--jcvi-compat",
    ],
    synten_offline_dir,
    synten_offline_env,
)

synten_full_dir = runs_dir / "synten_full_compat"
stage_inputs(synten_full_dir)
os.symlink(jcvi_dir / "ath.aly.last", synten_full_dir / "ath.aly.last")
timings["synten_full_compat"] = run_timed(
    "synten_full_compat",
    [
        str(synten_bin),
        "catalog",
        "ortholog",
        "ath",
        "aly",
        "--cscore=0.7",
        "--no_strip_names",
        "--no_dotplot",
        f"--cpus={cpus}",
        "--jcvi-compat",
        "--full",
    ],
    synten_full_dir,
    synten_offline_env,
)

# --- D. Parity assertions ---
print("==> Verifying parity against pinned jcvi@90e3811")
raw_last = compare_raw_last_data(synten_dir / "ath.aly.last", jcvi_dir / "ath.aly.last")
if not raw_last["data_lines_exact"]:
    raise AssertionError(f"Raw .last data rows differ: {raw_last}")
print(
    f"  [PASS] raw .last data rows: 100% exact "
    f"({raw_last['synten_data_lines']:,} hits, sha256={raw_last['synten_data_sha256'][:12]}...)"
)
parity["raw_last"] = raw_last

filtered = classify_filtered_diffs(
    synten_dir / "ath.aly.last.filtered",
    jcvi_dir / "ath.aly.last.filtered",
    allow_qstart_qend_swap=True,
)
if not filtered["semantic_exact"]:
    raise AssertionError(f".last.filtered real diffs detected: {filtered}")
print(
    f"  [PASS] .last.filtered: 0 real diffs "
    f"({filtered['exact_line_matches']:,}/{filtered['synten_lines']:,} verbatim, "
    f"{filtered['qstart_qend_swap_diffs']} minus-strand qstart>qend verbatim swaps)"
)
parity["filtered"] = filtered

parity["live_anchors"] = assert_byte_exact(
    "live .anchors", synten_dir / "ath.aly.anchors", jcvi_dir / "ath.aly.anchors"
)
parity["live_lifted_anchors"] = assert_byte_exact(
    "live .lifted.anchors",
    synten_dir / "ath.aly.lifted.anchors",
    jcvi_dir / "ath.aly.lifted.anchors",
)
parity["offline_anchors"] = assert_byte_exact(
    "offline replay .anchors",
    synten_offline_dir / "ath.aly.anchors",
    jcvi_dir / "ath.aly.anchors",
)
parity["offline_lifted_anchors"] = assert_byte_exact(
    "offline replay .lifted.anchors",
    synten_offline_dir / "ath.aly.lifted.anchors",
    jcvi_dir / "ath.aly.lifted.anchors",
)
parity["screen_anchors_new"] = assert_byte_exact(
    "screen --minspan=30 .anchors.new",
    synten_dir / "ath.aly.anchors.new",
    jcvi_dir / "ath.aly.anchors.new",
)
parity["screen_anchors_simple"] = assert_byte_exact(
    "screen --minspan=30 --simple .anchors.simple",
    synten_dir / "ath.aly.anchors.simple",
    jcvi_dir / "ath.aly.anchors.simple",
)
parity["depthfile"] = assert_byte_exact(
    "depth --depthfile (query + subject)",
    synten_dir / "ath.aly.anchors.depth",
    jcvi_dir / "ath.aly.anchors.depth",
)
parity["quota_1x1_ids"] = assert_byte_exact(
    "quota 1:1 .lifted.1x1",
    synten_dir / "ath.aly.lifted.1x1",
    jcvi_dir / "ath.aly.lifted.1x1",
)
parity["quota_1x1_anchors"] = assert_byte_exact(
    "quota 1:1 --screen .lifted.1x1.anchors",
    synten_dir / "ath.aly.lifted.1x1.anchors",
    jcvi_dir / "ath.aly.lifted.1x1.anchors",
)

full_outputs = [
    "ath.aly.1x1.anchors",
    "ath.aly.1x1.lifted.anchors",
    "ath.aly.1x1.blocks",
    "aly.ath.1x1.blocks",
    "ath.aly.rbh",
    "ath.aly.ortholog",
    "aly.ath.ortholog",
]
parity["full_compat"] = {
    name: assert_byte_exact(f"--full {name}", synten_full_dir / name, jcvi_full_dir / name)
    for name in full_outputs
}

summary = {
    "dataset": "Ensembl Plants release-63 A. thaliana TAIR10 x A. lyrata v1.0 (CDS nucl)",
    "cpus": int(cpus),
    "timings": timings,
    "parity": parity,
}
summary_out.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
print(f"==> ALL LIVE ARABIDOPSIS CDS PARITY CHECKS PASSED! Summary: {summary_out}")
PYEOF

if [[ "${KEEP_RUNS}" != "1" ]]; then
  rm -rf "${RUNS_DIR}"
fi
