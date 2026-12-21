# Local-Only End-to-End Parity & Benchmark Suites

All suites in this directory are **local-only** and intentionally excluded from GitHub Actions CI due to genome download size and LAST alignment compute cost. Both end-to-end runners auto-download & cache Ensembl Plants `release-63` inputs, build pinned upstream LAST `v1655` (`74853097e479949c45736906b87b1ec9b1bd14a2`), build release `synten`, provision pinned JCVI (`tanghaibao/jcvi@90e3811`) + `ortools` via `uv`, and assert parity against JCVI.

## 1. *Glycine max* × *Medicago truncatula* (55.9K × 44.5K Protein E2E + npm + Quota)

- **Mode:** Protein (`--dbtype prot`), Cargo release vs packed npm bundle vs JCVI `90e3811`.
- **Pipeline covered:** `lastdb` → `lastal` (cold + cached index) → `blastfilter` → `scan` → `liftover` → `quota` (`1:1`, `2:1`, `2:2`, raw `1:1`) → `--full` (`mcscan` + `cscore` + `make_ortholog`), plus zstd vs plain disk usage and Peak RSS.
- **Recorded report:** [`docs/benchmarks/plant-50k-benchmark.md`](../../docs/benchmarks/plant-50k-benchmark.md).

```bash
scripts/bench/run-plant-benchmark.sh
# Optional overrides: --work-dir /data/tmp/synten-plant-benchmark --cpus 16
```

## 2. *Arabidopsis thaliana* × *Arabidopsis lyrata* (27.6K × 32.7K CDS E2E — ShinySyn Workflow)

- **Mode:** CDS (`--dbtype nucl --cscore=0.7 --no_strip_names --no_dotplot`), `synten` vs JCVI `90e3811`.
- **Pipeline covered:** `lastdb` → `lastal` (cold + cached index) → offline replay (`PATH=""`) → `blastfilter` → `scan` → `liftover` → `screen --minspan=30 --simple` → `depth --depthfile` → `quota 1:1` → all 7 `--full` outputs.
- **Recorded report:** [`docs/benchmarks/arabidopsis-cds-parity.md`](../../docs/benchmarks/arabidopsis-cds-parity.md).

```bash
scripts/bench/run-arabidopsis-parity.sh
# Optional overrides: --work-dir /data/tmp/synten-arabidopsis-parity --cpus 16
```

## 3. Offline ShinySyn *Arabidopsis* Downstream Parity (`cargo test --ignored`)

- **Fixture:** Compressed `ShinySyn` Phytozome `Athaliana167` × `Alyrata384` BED + anchors + JCVI goldens under [`tests/fixtures/arabidopsis_shinysyn/`](../../tests/fixtures/arabidopsis_shinysyn/README.md) (1.3 MB, excluded from `cargo publish`, skipped in CI).

```bash
cargo test --test arabidopsis_parity -- --ignored --nocapture
```
