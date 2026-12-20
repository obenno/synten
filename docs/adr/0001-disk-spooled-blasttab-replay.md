# Disk-spooled BlastTab replay over in-memory hit buffering

We spool live `lastal` `BlastTab` output to disk and run bounded-memory multi-pass streaming reads for both live and saved-hit modes, rather than holding all raw hits in RAM.

## Considered Options

- **In-memory hit buffer (full or rank-interned):** Faster second pass, but 50K × 50K plant proteomes can emit tens of millions of alignments (multi-GB) while `.filtered` output still requires preserving all 12 raw columns.
- **Disk-spooled streaming replay (chosen):** Keeps Rust RSS bounded on large duplicated plant genomes, shares one streaming parser between live and saved modes, and naturally enables re-filtering with new thresholds without re-running LAST.

## Consequences

- `io`, `align`, `filter`, and `liftover` operate over replayable streams rather than requiring an in-memory `Vec<RawHit>`.
- On large comparisons, disk I/O and intermediate file size (addressed via default `--compress auto` fast streaming `zstd` on bulky `.last`/`.last.filtered`, transparent `.zst`/`.gz` reading, and inline self-filtering) become the primary resource trade-off instead of RAM.
