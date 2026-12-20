# JCVI MCscan CLI mimicry with always-recomputed Rust stages

`synten` mirrors JCVI's core MCscan command surface (nested `catalog ortholog`, `blastfilter`, `synteny <scan|liftover|mcscan|screen|simple|depth|summary>`, `quota`, `cscore`, plus flat top-level aliases and both snake_case and kebab-case flags) and `<A>.<B>.*` filenames, while reusing existing `.last` alignments and always recomputing downstream Rust stages instead of replicating JCVI's mtime-based `need_update` skipping.

## Considered Options

- **Purely novel CLI:** Cleaner flag design, but increases migration friction for existing JCVI MCscan scripts and bioinformatics workflows.
- **Full JCVI mtime skipping (`need_update`):** Matches JCVI's exact skip logic, but silently serves stale `.anchors` when users re-run with changed `--cscore`, `--dist`, or `--quota` flags.
- **Drop-in JCVI CLI + `.last` reuse + always-recompute Rust stages (chosen):** Preserves script familiarity and avoids redundant LAST searches (with `--force-align` to regenerate and `--compress auto` using fast streaming `zstd` for bulky `.last`/`.last.filtered`), while preventing silent stale outputs and requiring explicit `--dbtype`/`--mode` on live LAST runs (except under `--jcvi-compat`).

## Consequences

- Existing JCVI MCscan pipelines map directly onto `synten` commands (`--no_dotplot` accepted as a no-op; non-core/viz subcommands stay out of scope).
- Re-running with different downstream flags always produces fresh `.anchors`/`.lifted.anchors` from the reused `.last` (`.last`, `.last.zst`, or `.last.gz`) without deleting old outputs manually.
