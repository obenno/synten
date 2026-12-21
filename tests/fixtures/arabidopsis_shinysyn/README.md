# Local-Only Genome-Level Arabidopsis Parity Fixture (`ShinySyn`)

- **Origin:** `obenno/ShinySyn` `test_data/` (*Arabidopsis thaliana* TAIR10 `Athaliana167` — 27,416 genes, 7 seqids; *Arabidopsis lyrata* v2.1 `Alyrata384` — 31,073 genes, 381 seqids; Phytozome).
- **Reference oracle:** `tanghaibao/jcvi@90e3811f7c04293689b52be61be31d379806031e` (`ortools 9.15.6755`).
- **Storage:** `zstd -19` compressed (~1.3 MB total); excluded from `cargo publish` via `Cargo.toml`.
- **CI policy:** **Local-only.** Tests in `tests/arabidopsis_parity.rs` are marked `#[ignore]` so default `cargo test` in CI skips them.

## Running Locally

Downstream genome-level parity (offline, zero LAST/Python required, skipped in CI):

```bash
cargo test --test arabidopsis_parity -- --ignored --nocapture
```

Full live end-to-end Arabidopsis CDS parity (`lastdb` → `lastal` → `blastfilter` → `scan` → `liftover` → `screen` → `depth` → `quota` → `--full` vs pinned `jcvi@90e3811`, downloads & caches Ensembl Plants r63 *A. thaliana* TAIR10 × *A. lyrata* v1.0 CDS/BED outside git):

```bash
scripts/bench/run-arabidopsis-parity.sh
```

## Pinned JCVI Commands

```bash
python -m jcvi.compara.synteny screen --minspan=30 --simple \
  Athaliana167.Alyrata384.anchors Athaliana167.Alyrata384.anchors.new
python -m jcvi.compara.synteny simple Athaliana167.Alyrata384.anchors --noheader
python -m jcvi.compara.synteny depth Athaliana167.Alyrata384.anchors \
  --depthfile=Athaliana167.Alyrata384.depth
python -m jcvi.compara.synteny summary Athaliana167.Alyrata384.anchors
python -m jcvi.compara.quota --quota=1:1 --screen Athaliana167.Alyrata384.lifted.anchors
```

## Uncompressed SHA-256 Checksums

| File (`.zst` in repo) | Role | Uncompressed SHA-256 |
|---|---|---|
| `Athaliana167.bed` | Input (query BED, 27,416 genes) | `d16aa6253337a210dfbab6c4ce75206284cd34fd8019b56c45330d49c1fbf95d` |
| `Alyrata384.bed` | Input (subject BED, 31,073 genes) | `86e4e38d1b5de83577cd7139ae7fbc137c866ad3f86ff05cf4ee81e79a8e7498` |
| `Athaliana167.Alyrata384.anchors` | Input (140 blocks, 22,675 anchors) | `5135482fbc0f4ecd50529eeaaae1f51e71e4e789fcbbf8695cf339c48badb64f` |
| `Athaliana167.Alyrata384.lifted.anchors` | Input (140 blocks, 37,889 anchors) | `8afe1b127d176a884844dc426aeb97748aa73ba90cb8ac631bda18d69a4d5028` |
| `Athaliana167.Alyrata384.anchors.new` | JCVI golden (`screen --minspan=30`, 72 blocks) | `81af553105c8df66596e87e0d9cf0e67accdcd49efb30721694c3ba585f1e313` |
| `Athaliana167.Alyrata384.anchors.simple` | JCVI golden (`screen --simple`, 72 rows) | `f3dd8fee2e36f0dbbc207dd72dc6b2e8b899a8bc87a7e6379555fef882e22a63` |
| `Athaliana167.Alyrata384.simple` | JCVI golden (`simple --noheader`, 140 rows) | `43bed7bccc5e9c7416fb01c3a5bf76ba16598e40761722dca92a27e51281a91e` |
| `Athaliana167.Alyrata384.lifted.1x1` | JCVI golden (`quota 1:1`, 55 block IDs) | `7568c8d437f41b03cae2b86788862eafcec1c1faf97765d7fac5fa282ca3e6b5` |
| `Athaliana167.Alyrata384.lifted.1x1.anchors` | JCVI golden (`quota 1:1 --screen`, 35,718 anchors) | `60678272475c4e18543bd9d8c638b1cf555b40557c96f96fcefb182f507f7d97` |
| `Athaliana167.Alyrata384.depth` | JCVI golden (`depth --depthfile`, 58,489 rows) | `16c180e6d538b7bf402239409faedfd008b5ff88272c9cd6519d6abf5cfebbd8` |
