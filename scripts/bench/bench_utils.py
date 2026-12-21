"""Shared utilities for synten 50K x 50K plant benchmark scripts."""

from __future__ import annotations

import hashlib
import math
import re
import sys
from itertools import zip_longest
from pathlib import Path
from typing import Any

NAT_CHUNK_RE = re.compile(r"(\d+)")


def natsort_key(text: str) -> list[tuple[int, int | str]]:
    """Natural sort key matching JCVI/synten chromosome ordering."""
    parts: list[tuple[int, int | str]] = []
    for chunk in NAT_CHUNK_RE.split(text):
        if not chunk:
            continue
        if chunk.isdigit():
            parts.append((0, int(chunk)))
        else:
            parts.append((1, chunk))
    return parts


def sha256_file(path: Path) -> str:
    """Compute hex SHA-256 digest of a file in 1 MiB chunks."""
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _is_subnormal_or_zero_evalue(raw: str) -> bool:
    try:
        val = float(raw)
    except ValueError:
        return False
    return math.isfinite(val) and 0.0 <= val < sys.float_info.min


def compare_raw_last_data(a_path: Path, b_path: Path) -> dict[str, Any]:
    """Compare raw BlastTab .last files both verbatim and after stripping '#' headers."""
    a_total = 0
    b_total = 0
    a_headers = 0
    b_headers = 0
    a_data_hash = hashlib.sha256()
    b_data_hash = hashlib.sha256()
    mismatches = 0

    def iter_data_lines(path: Path, is_a: bool):
        nonlocal a_total, b_total, a_headers, b_headers
        with path.open("rb") as fh:
            for line in fh:
                if is_a:
                    a_total += 1
                else:
                    b_total += 1
                if line.startswith(b"#"):
                    if is_a:
                        a_headers += 1
                    else:
                        b_headers += 1
                    continue
                yield line

    for la, lb in zip_longest(iter_data_lines(a_path, True), iter_data_lines(b_path, False)):
        if la is not None:
            a_data_hash.update(la)
        if lb is not None:
            b_data_hash.update(lb)
        if la != lb:
            mismatches += 1

    a_sha = sha256_file(a_path)
    b_sha = sha256_file(b_path)
    a_data_sha = a_data_hash.hexdigest()
    b_data_sha = b_data_hash.hexdigest()
    a_data_lines = a_total - a_headers
    b_data_lines = b_total - b_headers

    return {
        "synten_lines": a_total,
        "jcvi_lines": b_total,
        "synten_header_lines": a_headers,
        "jcvi_header_lines": b_headers,
        "synten_data_lines": a_data_lines,
        "jcvi_data_lines": b_data_lines,
        "exact_bytes": a_sha == b_sha,
        "synten_sha256": a_sha,
        "jcvi_sha256": b_sha,
        "data_lines_exact": mismatches == 0 and a_data_lines == b_data_lines,
        "data_line_mismatches": mismatches,
        "data_lines_sha256_equal": a_data_sha == b_data_sha,
        "synten_data_sha256": a_data_sha,
        "jcvi_data_sha256": b_data_sha,
    }


def classify_filtered_diffs(
    a_path: Path,
    b_path: Path,
    max_samples: int = 10,
    allow_qstart_qend_swap: bool = False,
) -> dict[str, Any]:
    """Classify .last.filtered row differences into benign formatting/orientation diffs vs real diffs."""
    a_lines = a_path.read_text(encoding="utf-8").splitlines()
    b_lines = b_path.read_text(encoding="utf-8").splitlines()

    exact_line_matches = 0
    subnormal_diffs = 0
    qstart_qend_swaps = 0
    real_diffs = 0
    samples: list[dict[str, Any]] = []

    for row_num, (la, lb) in enumerate(zip_longest(a_lines, b_lines), start=1):
        if la == lb:
            exact_line_matches += 1
            continue
        if la is None or lb is None:
            real_diffs += 1
            continue
        pa = la.split("\t")
        pb = lb.split("\t")
        if len(pa) != 12 or len(pb) != 12:
            real_diffs += 1
            continue

        evalue_same = pa[10] == pb[10]
        evalue_subnormal = (
            not evalue_same
            and _is_subnormal_or_zero_evalue(pa[10])
            and _is_subnormal_or_zero_evalue(pb[10])
        )
        qcoords_same = pa[6:8] == pb[6:8]
        qcoords_swapped = (
            allow_qstart_qend_swap
            and not qcoords_same
            and pa[6] == pb[7]
            and pa[7] == pb[6]
        )

        if (
            pa[:6] == pb[:6]
            and pa[8:10] == pb[8:10]
            and pa[11] == pb[11]
            and (evalue_same or evalue_subnormal)
            and (qcoords_same or qcoords_swapped)
        ):
            if evalue_subnormal:
                subnormal_diffs += 1
            if qcoords_swapped:
                qstart_qend_swaps += 1
            if len(samples) < max_samples:
                samples.append(
                    {
                        "row": row_num,
                        "query": pa[0],
                        "subject": pa[1],
                        "synten_qcoords": pa[6:8],
                        "jcvi_qcoords": pb[6:8],
                        "synten_evalue": pa[10],
                        "jcvi_evalue": pb[10],
                    }
                )
        else:
            real_diffs += 1

    a_sha = sha256_file(a_path)
    b_sha = sha256_file(b_path)
    return {
        "synten_lines": len(a_lines),
        "jcvi_lines": len(b_lines),
        "exact_bytes": a_sha == b_sha,
        "exact_set": set(a_lines) == set(b_lines),
        "exact_line_matches": exact_line_matches,
        "subnormal_evalue_format_diffs": subnormal_diffs,
        "qstart_qend_swap_diffs": qstart_qend_swaps,
        "real_diffs": real_diffs,
        "semantic_exact": real_diffs == 0 and len(a_lines) == len(b_lines),
        "subnormal_diff_samples": samples,
    }
