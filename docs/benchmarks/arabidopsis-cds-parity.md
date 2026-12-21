# Real Genome-Level *Arabidopsis* CDS Parity & Benchmark Report (`ShinySyn` Workflow)

> **Live CDS pair:** *Arabidopsis thaliana* `TAIR10` (`27,628` primary CDS, `33.62 Mbp`) × *Arabidopsis lyrata* `v.1.0` (`32,667` primary CDS, `35.41 Mbp`), Ensembl Plants `release-63`  
> **Downstream bundled check:** `ShinySyn` Phytozome `Athaliana167` (`27,416` genes) × `Alyrata384` (`31,073` genes) — frozen in [`tests/fixtures/arabidopsis_shinysyn/`](../../tests/fixtures/arabidopsis_shinysyn/README.md)  
> **Reference oracle:** `tanghaibao/jcvi@90e3811` (`jcvi 1.6.10.dev2+g90e3811f7`, OR-Tools `9.15.6755` SCIP backend)  
> **Pinned aligner:** Upstream LAST `v1655` (`mcfrith/last@74853097e479949c45736906b87b1ec9b1bd14a2`, `GPL-3.0-or-later`) — identical binaries used by both `synten` and JCVI

---

## 1. Executive Summary

- **18 / 18 live end-to-end CDS parity checks PASS (`100%` byte-exact SHA-256)** across `lastdb` → `lastal` → `blastfilter` → `scan` → `liftover` → `screen --minspan=30 --simple` → `depth --depthfile` → `quota 1:1 --screen` → all 7 `--full` outputs (plus offline `PATH=""` replay), verified by [`scripts/bench/run-arabidopsis-parity.sh`](../../scripts/bench/run-arabidopsis-parity.sh) after the `a6e2985` report parity fixes.
- **5 / 5 offline ShinySyn downstream parity checks PASS (`100%` byte-exact SHA-256)** in [`tests/arabidopsis_parity.rs`](../../tests/arabidopsis_parity.rs) (`#[ignore]`, local-only).
- **Performance (`--cpus 16`, `/usr/bin/time -v`):**
  - Cold live CDS `ortholog`: **15.99 s** / **236 MiB** (`synten`) vs **23.03 s** / **336 MiB** (`jcvi`) — **1.44× faster**, **1.42× lower Peak RSS**.
  - Warm live CDS `ortholog` (BLAKE3 cached index): **8.17 s** / **236 MiB** — **2.82× faster** than JCVI.
  - Offline saved-hit `ortholog` (`PATH=""`): **0.40 s** / **46 MiB** vs **4.83 s** / **322 MiB** — **~12× faster**, **7.0× lower Peak RSS**.
  - Saved-hit `ortholog --full`: **0.66 s** / **42 MiB** vs **7.57 s** / **301 MiB** — **11.4× faster**, **7.2× lower Peak RSS**.
  - Downstream stages (`screen`, `depth`, `quota 1:1`): **18×–37× faster** and **4.7×–7.9× lower Peak RSS**.
  - Disk (`--compress auto` streaming zstd): `.last.zst` **10.97 MB** vs **34.67 MB** plain (**3.16×** smaller); `.last.filtered.zst` **0.65 MB** vs **2.15 MB** plain (**3.32×** smaller).
- **Parity bugs found & fixed during testing (`a6e2985`):**
  1. `screen --simple` on `*.anchors.new` now strips the final extension to emit `*.anchors.simple` (matching JCVI `rsplit(".", 1)[0] + ".simple"`).
  2. `depth` now sweeps half-open `[min_rank, max_rank)` intervals (matching JCVI `range_depth`) and writes both query and subject genomes to `--depthfile` on cross-species runs (`60,295` rows on Ensembl, `58,489` on ShinySyn — both 100% byte-exact).

---

## 2. Dataset & Workflow Alignment (`ShinySyn`)

Matches `obenno/ShinySyn`'s CDS (`nucl`) MCscan pipeline (`--dbtype nucl --cscore=0.7 --no_strip_names --no_dotplot` followed by `synteny screen --minspan=30 --simple`):

| Property | Ensembl Plants r63 Live CDS (`ath` × `aly`) | ShinySyn Bundled Phytozome (`Athaliana167` × `Alyrata384`) |
|---|---:|---:|
| Query genes / primary transcripts | 27,628 (7 seqids; 33.62 Mbp CDS) | 27,416 (7 seqids) |
| Subject genes / primary transcripts | 32,667 (437 seqids; 35.41 Mbp CDS) | 31,073 (381 seqids) |
| Seed `.anchors` blocks / pairs | 202 / 22,624 | 140 / 22,675 |
| `.lifted.anchors` blocks / pairs | 202 / 38,263 | 140 / 37,889 |
| `screen --minspan=30` blocks / pairs | 100 / 22,030 | 72 / 22,312 |
| `quota 1:1` blocks / anchors | 64 / 35,049 | 55 / 35,718 |

---

## 3. Verified Live CDS Parity Matrix (`run-arabidopsis-parity.sh`, 18 / 18 PASS)

| Artifact / Check | Scale | Size (Bytes) | Parity vs `jcvi@90e3811` | Verified SHA-256 Prefix |
|---|---|---:|---|---|
| Raw `.last` (data rows, `#` stripped) | 418,454 hits | 34,671,616 | **100% exact (0 diffs)** | `890f97a19913...` |
| `.last.filtered` | 26,748 hits | 2,147,904 | **0 real diffs** (`26,616` verbatim + `132` minus-strand `qstart>qend` verbatim swaps) | — |
| Live `.anchors` | 202 blk / 22,624 | 1,008,877 | **100% byte-exact** | `6949c21ed356...` |
| Live `.lifted.anchors` | 202 blk / 38,263 | 1,676,922 | **100% byte-exact** | `b4e16f473c65...` |
| Offline replay `.anchors` (`PATH=""`) | 202 blk / 22,624 | 1,008,877 | **100% byte-exact** | `6949c21ed356...` |
| Offline replay `.lifted.anchors` (`PATH=""`) | 202 blk / 38,263 | 1,676,922 | **100% byte-exact** | `b4e16f473c65...` |
| `screen --minspan=30` `.anchors.new` | 100 blk / 22,030 | 982,518 | **100% byte-exact** | `cd4ff9063e63...` |
| `screen --minspan=30 --simple` `.anchors.simple` | 100 rows | 8,460 | **100% byte-exact** (exact filename) | `7caba0704d13...` |
| `depth --depthfile` (query + subject) | 60,295 rows | 1,300,335 | **100% byte-exact** | `ace5bb5072e4...` |
| `quota 1:1` `.lifted.1x1` | 64 block IDs | 216 | **100% byte-exact** | `29d438a72f60...` |
| `quota 1:1 --screen` `.lifted.1x1.anchors` | 64 blk / 35,049 | 1,535,690 | **100% byte-exact** | `c06c6ee3b5ae...` |
| `--full` `ath.aly.1x1.anchors` | 21,551 lines | 958,094 | **100% byte-exact** (`--jcvi-compat`) | `2a4bb764e1b3...` |
| `--full` `ath.aly.1x1.lifted.anchors` | 36,994 lines | 1,615,271 | **100% byte-exact** (`--jcvi-compat`) | `6e2fe896b253...` |
| `--full` `ath.aly.1x1.blocks` | 27,628 rows | 999,745 | **100% byte-exact** (`--jcvi-compat`) | `f02ea6134cec...` |
| `--full` `aly.ath.1x1.blocks` | 32,667 rows | 1,151,370 | **100% byte-exact** (`--jcvi-compat`) | `0d7722526090...` |
| `--full` `ath.aly.rbh` | 22,706 pairs | 936,948 | **100% byte-exact** (`--jcvi-compat`) | `1828df6f8d9f...` |
| `--full` `ath.aly.ortholog` | 27,628 rows | 999,766 | **100% byte-exact** (`--jcvi-compat`) | `9b7253865d21...` |
| `--full` `aly.ath.ortholog` | 32,667 rows | 1,155,531 | **100% byte-exact** (`--jcvi-compat`) | `eda6a0eaf316...` |

### Documented Expected Differences (Non-Bugs)

1. **Minus-strand CDS coordinates in `.last.filtered` (`132 / 26,748` rows):** `synten` preserves LAST's raw BlastTab columns 3–12 verbatim (`qstart > qend` on reverse-complement hits), whereas JCVI's `BlastLine` sorts `qstart, qend` ascending. Zero downstream impact (`.anchors` / `.lifted.anchors` are 100% byte-exact).
2. **Unfiltered `synteny simple` Block #200 (`Pt` chloroplast inverted repeat):** Exact centered OLS slope is `0.0` (`+` in `synten`, confirmed by `scipy.stats.linregress`); JCVI's uncentered `np.polyfit` produces `-7.52e-14` from floating-point cancellation and emits `-`. Dropped by `--minspan=30` (`screen --minspan=30 --simple` is 100% byte-exact).
3. **Canonical `--full` RBH recruitment (`ADR-0002`):** JCVI omits `--no_strip_names` when calling `cscore` inside `--full`, stripping `.1`/`.2` suffixes and dropping **1,071** (*A. thaliana*) and **916** (*A. lyrata*) RBH-recruited orthologs. `synten` canonical defaults forward `--no_strip_names` to `cscore` (recruiting `1,072` and `1,378` RBH orthologs vs JCVI's `1` and `462`); `--jcvi-compat` reproduces JCVI byte-for-byte across all 7 outputs.

---

## 4. Runtime & Peak RSS (`--cpus 16`, `/usr/bin/time -v`)

| Stage | JCVI `90e3811` Wall (s) | JCVI Peak RSS (MiB) | `synten` Wall (s) | `synten` Peak RSS (MiB) | Speedup |
|---|---:|---:|---:|---:|---:|
| Cold live CDS `ortholog` | 23.030 | 335.64 | **15.994** | **236.02** | **1.44×** |
| Warm live CDS `ortholog` (cached index) | 23.030 | 335.64 | **8.174** | **235.91** | **2.82×** |
| Offline saved-hit `ortholog` (`PATH=""`) | 4.833 | 322.02 | **0.398** | **45.71** | **12.1×** |
| Saved-hit `ortholog --full` (`--jcvi-compat`) | 7.571 | 301.46 | **0.663** | **41.97** | **11.4×** |
| `synteny screen --minspan=30 --simple` | 0.638 | 138.94 | **0.036** | **29.56** | **17.7×** |
| `synteny depth --depthfile` | 1.267 | 216.96 | **0.034** | **27.38** | **37.3×** |
| `quota --quota=1:1 --screen` | 0.827 | 185.60 | **0.046** | **34.62** | **18.0×** |

---

## 5. Reproduction (Local-Only, Not Run in CI)

```bash
# Full live CDS end-to-end parity (auto-fetches Ensembl r63, builds LAST v1655 & jcvi@90e3811 venv)
scripts/bench/run-arabidopsis-parity.sh

# Offline ShinySyn Phytozome downstream parity (5/5 byte-exact, skipped in CI)
cargo test --test arabidopsis_parity -- --ignored --nocapture
```
