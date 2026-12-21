# Pinned JCVI Golden Fixtures (`tests/fixtures/`)

Small, deterministic offline test fixtures generated directly from pinned upstream JCVI (`tanghaibao/jcvi@90e3811f7c04293689b52be61be31d379806031e`). `cargo test` validates these fixtures with zero Python or LAST binaries installed.

See [`MANIFEST.toml`](MANIFEST.toml) for pinned oracle commit SHAs (JCVI `90e3811f7c04293689b52be61be31d379806031e`, LAST `74853097e479949c45736906b87b1ec9b1bd14a2`), verified JCVI micro-details, and the exact reproducible commands used for every fixture.

## Layout

- `cross_small/` — Cross-species (`A` vs `B`) end-to-end fixture with natural-sorted chromosomes (`Chr1`, `Chr2`, `Chr10`), compressed `.last.zst` / `.last.gz` variants, tandem collapse on both genomes, forward/inverted blocks, `1:1` quota overlap pruning, liftover rescue, bidirectional 1-track projection, and strict RBH recruitment.
- `self_small/` — Self-comparison (`S` vs `S`) fixture exercising `P98L0.inverse` self pre-filtering, upper-triangle folding, merged tandems, same-chromosome `si - qi >= 40` and `intrabound = 300` gating, intra-/inter-chromosomal blocks, and liftover rescue.
- `edge_cases/` — Focused synthetic boundary fixtures:
  - `boundary_cscore/` (`cscore == 0.7` vs `> 0.7`)
  - `boundary_tandem_evalue/` (`evalue == 1e-10` vs `< 1e-10`, tandem chains at spacing 10 vs 11, equal-span alphabetical Representative tie-break)
  - `boundary_self_prefilter/` (`pctid == 98.0`, `evalue == 0.01`, raw `query == subject` vs distinct raw isoforms)
  - `boundary_self_scan/` (`si - qi == 40` vs `39`, `intrabound == 300` vs `299`)
  - `boundary_liftover_dist/` (`d_L1 == 9` vs `10 == dist`, `d_L1 == 0`)
  - `equidistant_anchors/` (equidistant Manhattan $L_1$ tie-breaking)
  - `zero_anchors/` (0-anchor empty output)
  - `repeated_hsps/` (best-HSP dedup + Timsort stability vs first-HSP liftover)
  - `score_sync_empty_blocks/` (score sync preserving/stripping `L`, missing anchor and empty block removal)
  - `id_normalization/` (`ev*`, `.1`, `.10`, `|` truncation)
  - `no_strip_names/` (`--no_strip_names` verbatim preservation)
  - `exclude_pairs/` (`--exclude` bidirectional exclusion before Pass 1 C-score)

## Regenerating (Optional, Ephemeral Environment Outside Repo)

```bash
uv venv --python 3.12 /tmp/synten-jcvi-oracle
uv pip install --python /tmp/synten-jcvi-oracle/bin/python \
  "jcvi @ git+https://github.com/tanghaibao/jcvi.git@90e3811f7c04293689b52be61be31d379806031e"
```

Run the commands listed in `MANIFEST.toml` inside each fixture directory using `/tmp/synten-jcvi-oracle/bin/python`. Do not commit virtual environments or temporary files into the repository.
