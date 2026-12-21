#!/usr/bin/env python3
"""Download and prepare real ~50K x ~50K plant proteomes for synten vs JCVI benchmarks.

Downloads pinned Ensembl Plants release-63 GFF3 + protein FASTA archives for:
  - Glycine max (Glycine_max_v2.1, 55,897 primary protein-coding genes)
  - Medicago truncatula (MtrunA17r5.0_ANR, 44,450 primary protein-coding genes)

Produces matched, deterministically sorted BED6 + single-isoform PEP FASTA files:
  - <out-dir>/gmax.bed, <out-dir>/gmax.pep
  - <out-dir>/mtru.bed, <out-dir>/mtru.pep
  - <out-dir>/dataset-metadata.json
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import re
import shutil
import sys
import urllib.request
from pathlib import Path
from typing import Any

ENSEMBL_PLANTS_RELEASE = "release-63"
BASE_URL = f"https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/{ENSEMBL_PLANTS_RELEASE}"

SPECIES: tuple[dict[str, str], ...] = (
    {
        "prefix": "gmax",
        "scientific_name": "Glycine max",
        "common_name": "Soybean",
        "assembly": "Glycine_max_v2.1",
        "release": f"Ensembl Plants {ENSEMBL_PLANTS_RELEASE}",
        "pep_filename": "Glycine_max.Glycine_max_v2.1.pep.all.fa.gz",
        "gff3_filename": "Glycine_max.Glycine_max_v2.1.63.gff3.gz",
        "pep_url": (
            f"{BASE_URL}/fasta/glycine_max/pep/"
            "Glycine_max.Glycine_max_v2.1.pep.all.fa.gz"
        ),
        "gff3_url": (
            f"{BASE_URL}/gff3/glycine_max/"
            "Glycine_max.Glycine_max_v2.1.63.gff3.gz"
        ),
    },
    {
        "prefix": "mtru",
        "scientific_name": "Medicago truncatula",
        "common_name": "Barrel medic",
        "assembly": "MtrunA17r5.0_ANR",
        "release": f"Ensembl Plants {ENSEMBL_PLANTS_RELEASE}",
        "pep_filename": "Medicago_truncatula.MtrunA17r5.0_ANR.pep.all.fa.gz",
        "gff3_filename": "Medicago_truncatula.MtrunA17r5.0_ANR.63.gff3.gz",
        "pep_url": (
            f"{BASE_URL}/fasta/medicago_truncatula/pep/"
            "Medicago_truncatula.MtrunA17r5.0_ANR.pep.all.fa.gz"
        ),
        "gff3_url": (
            f"{BASE_URL}/gff3/medicago_truncatula/"
            "Medicago_truncatula.MtrunA17r5.0_ANR.63.gff3.gz"
        ),
    },
)

GENE_RE = re.compile(r"\bgene:(\S+)")
GFF_ID_RE = re.compile(r"(?:^|;)ID=(?:gene:)?([^;]+)")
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
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download_file(url: str, dest: Path, force: bool = False) -> None:
    if dest.exists() and dest.stat().st_size > 0 and not force:
        print(f"  [cache] {dest.name} ({dest.stat().st_size:,} bytes)")
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    print(f"  [fetch] {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "synten-bench/0.1"})
    with urllib.request.urlopen(req, timeout=180) as resp, tmp.open("wb") as out:
        shutil.copyfileobj(resp, out, length=1 << 20)
    os.replace(tmp, dest)
    print(f"  [saved] {dest.name} ({dest.stat().st_size:,} bytes)")


def parse_primary_proteins(pep_gz: Path) -> tuple[dict[str, str], int]:
    """Select longest protein sequence per gene (tie-break by transcript ID)."""
    best: dict[str, tuple[int, str, str]] = {}  # gene_id -> (len, transcript_id, seq)
    total_isoforms = 0

    cur_gene: str | None = None
    cur_tx: str = ""
    seq_chunks: list[str] = []

    def commit() -> None:
        if cur_gene is None:
            return
        seq = "".join(seq_chunks).rstrip("*")
        if not seq:
            return
        prev = best.get(cur_gene)
        cand_len = len(seq)
        if prev is None or cand_len > prev[0] or (cand_len == prev[0] and cur_tx < prev[1]):
            best[cur_gene] = (cand_len, cur_tx, seq)

    with gzip.open(pep_gz, "rt", encoding="utf-8") as fh:
        for raw_line in fh:
            line = raw_line.strip()
            if not line:
                continue
            if line.startswith(">"):
                commit()
                total_isoforms += 1
                header = line[1:]
                cur_tx = header.split()[0]
                m = GENE_RE.search(header)
                cur_gene = m.group(1) if m else cur_tx
                seq_chunks = []
            else:
                seq_chunks.append(line)
        commit()

    return {gid: entry[2] for gid, entry in best.items()}, total_isoforms


def parse_gff3_genes(
    gff3_gz: Path, valid_genes: set[str]
) -> dict[str, tuple[str, int, int, str]]:
    """Extract BED6 coordinates (0-based half-open) for matching GFF3 gene features."""
    coords: dict[str, tuple[str, int, int, str]] = {}
    with gzip.open(gff3_gz, "rt", encoding="utf-8") as fh:
        for raw_line in fh:
            if not raw_line or raw_line.startswith("#"):
                continue
            parts = raw_line.rstrip("\n").split("\t")
            if len(parts) < 9 or parts[2] != "gene":
                continue
            m = GFF_ID_RE.search(parts[8])
            if not m:
                continue
            gid = m.group(1)
            if gid not in valid_genes:
                continue
            seqid = parts[0]
            start0 = max(0, int(parts[3]) - 1)
            end = int(parts[4])
            strand = parts[6] if parts[6] in {"+", "-"} else "+"
            if end < start0:
                start0, end = end, start0
            if gid not in coords:
                coords[gid] = (seqid, start0, end, strand)
    return coords


def wrap_fasta(seq: str, width: int = 80) -> str:
    return "\n".join(seq[i : i + width] for i in range(0, len(seq), width))


def prepare_species(
    spec: dict[str, str], out_dir: Path, raw_dir: Path, force_download: bool
) -> dict[str, Any]:
    prefix = spec["prefix"]
    print(f"==> Preparing {spec['scientific_name']} ({prefix}, {spec['assembly']})")
    pep_gz = raw_dir / spec["pep_filename"]
    gff3_gz = raw_dir / spec["gff3_filename"]
    download_file(spec["pep_url"], pep_gz, force=force_download)
    download_file(spec["gff3_url"], gff3_gz, force=force_download)

    proteins, total_isoforms = parse_primary_proteins(pep_gz)
    coords = parse_gff3_genes(gff3_gz, set(proteins.keys()))

    matched_ids = sorted(
        coords.keys(),
        key=lambda gid: (
            natsort_key(coords[gid][0]),
            coords[gid][1],
            coords[gid][2],
            gid,
        ),
    )

    bed_path = out_dir / f"{prefix}.bed"
    pep_path = out_dir / f"{prefix}.pep"

    seqids: set[str] = set()
    lengths: list[int] = []
    with bed_path.open("w", encoding="utf-8") as bed_fh, pep_path.open(
        "w", encoding="utf-8"
    ) as pep_fh:
        for gid in matched_ids:
            seqid, start0, end, strand = coords[gid]
            seq = proteins[gid]
            seqids.add(seqid)
            lengths.append(len(seq))
            bed_fh.write(f"{seqid}\t{start0}\t{end}\t{gid}\t0\t{strand}\n")
            pep_fh.write(f">{gid}\n{wrap_fasta(seq)}\n")

    lengths_sorted = sorted(lengths)
    total_aa = sum(lengths_sorted)
    median_aa = lengths_sorted[len(lengths_sorted) // 2] if lengths_sorted else 0
    mean_aa = round(total_aa / len(lengths_sorted), 2) if lengths_sorted else 0.0

    meta = {
        "prefix": prefix,
        "scientific_name": spec["scientific_name"],
        "common_name": spec["common_name"],
        "assembly": spec["assembly"],
        "release": spec["release"],
        "sources": {
            "pep_url": spec["pep_url"],
            "pep_sha256": sha256_file(pep_gz),
            "pep_bytes": pep_gz.stat().st_size,
            "gff3_url": spec["gff3_url"],
            "gff3_sha256": sha256_file(gff3_gz),
            "gff3_bytes": gff3_gz.stat().st_size,
        },
        "outputs": {
            "bed_file": bed_path.name,
            "bed_sha256": sha256_file(bed_path),
            "bed_bytes": bed_path.stat().st_size,
            "pep_file": pep_path.name,
            "pep_sha256": sha256_file(pep_path),
            "pep_bytes": pep_path.stat().st_size,
        },
        "stats": {
            "total_isoforms_in_fasta": total_isoforms,
            "unique_pep_genes": len(proteins),
            "matched_genes": len(matched_ids),
            "seqid_count": len(seqids),
            "total_aa": total_aa,
            "mean_aa": mean_aa,
            "median_aa": median_aa,
        },
    }
    print(
        f"    genes={meta['stats']['matched_genes']:,} "
        f"(from {total_isoforms:,} isoforms), seqids={len(seqids)}, "
        f"total_aa={total_aa:,} (mean={mean_aa:.1f}, median={median_aa})"
    )
    return meta


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Download and prepare matched ~50K x ~50K plant BED/PEP benchmark "
            "datasets (Glycine max x Medicago truncatula, Ensembl Plants r63)."
        )
    )
    parser.add_argument(
        "--out-dir",
        required=True,
        type=Path,
        help="Destination directory for gmax.{bed,pep}, mtru.{bed,pep}, and dataset-metadata.json",
    )
    parser.add_argument(
        "--raw-dir",
        type=Path,
        default=None,
        help="Directory for cached raw .gz downloads (default: <out-dir>/raw)",
    )
    parser.add_argument(
        "--force-download",
        action="store_true",
        help="Re-download raw archives even if already cached",
    )
    args = parser.parse_args(argv)

    out_dir = args.out_dir.resolve()
    raw_dir = args.raw_dir.resolve() if args.raw_dir else (out_dir / "raw")
    out_dir.mkdir(parents=True, exist_ok=True)
    raw_dir.mkdir(parents=True, exist_ok=True)

    species_meta = [
        prepare_species(spec, out_dir, raw_dir, args.force_download) for spec in SPECIES
    ]

    metadata = {
        "benchmark_pair": "gmax_vs_mtru",
        "source_repository": "Ensembl Plants",
        "release": ENSEMBL_PLANTS_RELEASE,
        "species": species_meta,
    }
    meta_path = out_dir / "dataset-metadata.json"
    meta_path.write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(f"==> Wrote dataset metadata: {meta_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
