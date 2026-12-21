#!/usr/bin/env python3
"""Download and prepare real genome-level Arabidopsis CDS + BED inputs for local parity runs.

Downloads pinned Ensembl Plants release-63 GFF3 + CDS FASTA archives for:
  - Arabidopsis thaliana (TAIR10, 27,628 primary coding transcripts)
  - Arabidopsis lyrata (v.1.0, 32,667 primary coding transcripts)

Matches ShinySyn's Arabidopsis CDS (`--dbtype nucl --no_strip_names`) workflow by keeping
dot-bearing primary transcript IDs (e.g. `AT1G01010.1`, `fgenesh2_kg.1__2__AT1G02190.2`)
and producing matched, naturally sorted BED6 + single-isoform CDS FASTA files:
  - <out-dir>/ath.bed, <out-dir>/ath.cds
  - <out-dir>/aly.bed, <out-dir>/aly.cds
  - <out-dir>/dataset-metadata.json
"""

from __future__ import annotations

import argparse
import gzip
import json
import os
import re
import shutil
import sys
import urllib.request
from pathlib import Path
from typing import Any

_SCRIPT_DIR = str(Path(__file__).resolve().parent)
if _SCRIPT_DIR not in sys.path:
    sys.path.insert(0, _SCRIPT_DIR)

from bench_utils import natsort_key, sha256_file  # noqa: E402

ENSEMBL_PLANTS_RELEASE = "release-63"
BASE_URL = f"https://ftp.ensemblgenomes.ebi.ac.uk/pub/plants/{ENSEMBL_PLANTS_RELEASE}"

SPECIES: tuple[dict[str, str], ...] = (
    {
        "prefix": "ath",
        "scientific_name": "Arabidopsis thaliana",
        "assembly": "TAIR10",
        "release": f"Ensembl Plants {ENSEMBL_PLANTS_RELEASE}",
        "cds_filename": "Arabidopsis_thaliana.TAIR10.cds.all.fa.gz",
        "gff3_filename": "Arabidopsis_thaliana.TAIR10.63.gff3.gz",
        "cds_url": (
            f"{BASE_URL}/fasta/arabidopsis_thaliana/cds/"
            "Arabidopsis_thaliana.TAIR10.cds.all.fa.gz"
        ),
        "gff3_url": (
            f"{BASE_URL}/gff3/arabidopsis_thaliana/"
            "Arabidopsis_thaliana.TAIR10.63.gff3.gz"
        ),
    },
    {
        "prefix": "aly",
        "scientific_name": "Arabidopsis lyrata",
        "assembly": "v.1.0",
        "release": f"Ensembl Plants {ENSEMBL_PLANTS_RELEASE}",
        "cds_filename": "Arabidopsis_lyrata.v.1.0.cds.all.fa.gz",
        "gff3_filename": "Arabidopsis_lyrata.v.1.0.63.gff3.gz",
        "cds_url": (
            f"{BASE_URL}/fasta/arabidopsis_lyrata/cds/"
            "Arabidopsis_lyrata.v.1.0.cds.all.fa.gz"
        ),
        "gff3_url": (
            f"{BASE_URL}/gff3/arabidopsis_lyrata/"
            "Arabidopsis_lyrata.v.1.0.63.gff3.gz"
        ),
    },
)

GENE_RE = re.compile(r"\bgene:(\S+)")
GFF_ID_RE = re.compile(r"(?:^|;)ID=(?:transcript:|gene:)?([^;]+)")


def download_file(url: str, dest: Path, force: bool = False) -> None:
    if dest.exists() and dest.stat().st_size > 0 and not force:
        print(f"  [cache] {dest.name} ({dest.stat().st_size:,} bytes)")
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    print(f"  [fetch] {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "synten-parity/0.1"})
    with urllib.request.urlopen(req, timeout=180) as resp, tmp.open("wb") as out:
        shutil.copyfileobj(resp, out, length=1 << 20)
    os.replace(tmp, dest)
    print(f"  [saved] {dest.name} ({dest.stat().st_size:,} bytes)")


def parse_primary_cds(cds_gz: Path) -> tuple[dict[str, tuple[str, str]], int]:
    """Select longest CDS per gene, returning gene_id -> (transcript_id, seq)."""
    best: dict[str, tuple[int, str, str]] = {}  # gene_id -> (len, tx_id, seq)
    total_isoforms = 0

    cur_gene: str | None = None
    cur_tx = ""
    seq_chunks: list[str] = []

    def commit() -> None:
        if cur_gene is None:
            return
        seq = "".join(seq_chunks)
        if not seq:
            return
        cand_len = len(seq)
        prev = best.get(cur_gene)
        if prev is None or cand_len > prev[0] or (cand_len == prev[0] and cur_tx < prev[1]):
            best[cur_gene] = (cand_len, cur_tx, seq)

    with gzip.open(cds_gz, "rt", encoding="utf-8") as fh:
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

    return {gid: (entry[1], entry[2]) for gid, entry in best.items()}, total_isoforms


def parse_gff3_coords(
    gff3_gz: Path,
    valid_transcripts: set[str],
    valid_genes: set[str],
) -> tuple[dict[str, tuple[str, int, int, str]], dict[str, tuple[str, int, int, str]]]:
    """Extract 0-based half-open BED6 coordinates for transcripts and parent genes."""
    tx_coords: dict[str, tuple[str, int, int, str]] = {}
    gene_coords: dict[str, tuple[str, int, int, str]] = {}
    with gzip.open(gff3_gz, "rt", encoding="utf-8") as fh:
        for raw_line in fh:
            if not raw_line or raw_line.startswith("#"):
                continue
            parts = raw_line.rstrip("\n").split("\t")
            if len(parts) < 9:
                continue
            ftype = parts[2]
            if ftype not in {"mRNA", "transcript", "gene"}:
                continue
            m = GFF_ID_RE.search(parts[8])
            if not m:
                continue
            fid = m.group(1)
            seqid = parts[0]
            start0 = max(0, int(parts[3]) - 1)
            end = int(parts[4])
            strand = parts[6] if parts[6] in {"+", "-"} else "+"
            if end < start0:
                start0, end = end, start0
            if ftype in {"mRNA", "transcript"} and fid in valid_transcripts and fid not in tx_coords:
                tx_coords[fid] = (seqid, start0, end, strand)
            elif ftype == "gene" and fid in valid_genes and fid not in gene_coords:
                gene_coords[fid] = (seqid, start0, end, strand)
    return tx_coords, gene_coords


def wrap_fasta(seq: str, width: int = 80) -> str:
    return "\n".join(seq[i : i + width] for i in range(0, len(seq), width))


def prepare_species(
    spec: dict[str, str], out_dir: Path, raw_dir: Path, force_download: bool
) -> dict[str, Any]:
    prefix = spec["prefix"]
    print(f"==> Preparing {spec['scientific_name']} ({prefix}, {spec['assembly']})")
    cds_gz = raw_dir / spec["cds_filename"]
    gff3_gz = raw_dir / spec["gff3_filename"]
    download_file(spec["cds_url"], cds_gz, force=force_download)
    download_file(spec["gff3_url"], gff3_gz, force=force_download)

    primary_cds, total_isoforms = parse_primary_cds(cds_gz)
    valid_txs = {tx_id for tx_id, _ in primary_cds.values()}
    tx_coords, gene_coords = parse_gff3_coords(gff3_gz, valid_txs, set(primary_cds.keys()))

    entries: list[tuple[str, str, int, int, str, str]] = []
    seen_tx: set[str] = set()
    for gid, (tx_id, seq) in primary_cds.items():
        if tx_id in seen_tx:
            continue
        coord = tx_coords.get(tx_id) or gene_coords.get(gid)
        if coord is None:
            continue
        seen_tx.add(tx_id)
        seqid, start0, end, strand = coord
        entries.append((tx_id, seqid, start0, end, strand, seq))

    entries.sort(key=lambda row: (natsort_key(row[1]), row[2], row[0]))

    bed_path = out_dir / f"{prefix}.bed"
    cds_path = out_dir / f"{prefix}.cds"
    bed_tmp = bed_path.with_suffix(".bed.part")
    cds_tmp = cds_path.with_suffix(".cds.part")

    total_bp = 0
    seqids: set[str] = set()
    with bed_tmp.open("w", encoding="utf-8") as bfh, cds_tmp.open("w", encoding="utf-8") as cfh:
        for tx_id, seqid, start0, end, strand, seq in entries:
            seqids.add(seqid)
            total_bp += len(seq)
            bfh.write(f"{seqid}\t{start0}\t{end}\t{tx_id}\t0\t{strand}\n")
            cfh.write(f">{tx_id}\n{wrap_fasta(seq)}\n")

    os.replace(bed_tmp, bed_path)
    os.replace(cds_tmp, cds_path)

    meta = {
        "prefix": prefix,
        "scientific_name": spec["scientific_name"],
        "assembly": spec["assembly"],
        "release": spec["release"],
        "cds_url": spec["cds_url"],
        "gff3_url": spec["gff3_url"],
        "cds_archive_sha256": sha256_file(cds_gz),
        "gff3_archive_sha256": sha256_file(gff3_gz),
        "total_isoforms_in_fasta": total_isoforms,
        "primary_cds_count": len(entries),
        "seqid_count": len(seqids),
        "total_bp": total_bp,
        "bed_path": str(bed_path),
        "cds_path": str(cds_path),
        "bed_bytes": bed_path.stat().st_size,
        "cds_bytes": cds_path.stat().st_size,
        "bed_sha256": sha256_file(bed_path),
        "cds_sha256": sha256_file(cds_path),
    }
    print(
        f"  [done] {prefix}: {meta['primary_cds_count']:,} primary CDS "
        f"(from {total_isoforms:,} isoforms), {meta['seqid_count']} seqids, "
        f"{total_bp / 1e6:.2f} Mbp"
    )
    return meta


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        type=Path,
        required=True,
        help="Output directory for prepared ath.{bed,cds} and aly.{bed,cds}",
    )
    parser.add_argument(
        "--raw-dir",
        type=Path,
        default=None,
        help="Download cache directory for raw .gz archives (default: <out-dir>/raw)",
    )
    parser.add_argument(
        "--force-download",
        action="store_true",
        help="Re-download archives even if cached locally",
    )
    args = parser.parse_args()

    out_dir = args.out_dir.resolve()
    raw_dir = (args.raw_dir or (out_dir / "raw")).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    raw_dir.mkdir(parents=True, exist_ok=True)

    metadata: dict[str, Any] = {
        "ensembl_plants_release": ENSEMBL_PLANTS_RELEASE,
        "species": {},
    }
    for spec in SPECIES:
        metadata["species"][spec["prefix"]] = prepare_species(
            spec, out_dir, raw_dir, args.force_download
        )

    meta_path = out_dir / "dataset-metadata.json"
    meta_path.write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(f"==> Wrote {meta_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
