# Clean canonical parity defaults with opt-in `--jcvi-compat`

`synten` matches pinned JCVI (`tanghaibao/jcvi@90e3811`) algorithms and thresholds by default while fixing known JCVI bugs and footguns, gating bug-for-bug quirk reproduction behind an explicit `--jcvi-compat` flag.

## Considered Options

- **Bug-for-bug JCVI default:** Simplifies raw diffing against JCVI outputs, but forces users to hit known JCVI defects (such as `--full` ignoring `-n` and `--liftover_dist`, `cscore` dropping `--no_strip_names`, silent nucleotide defaults, crashing on zero anchors, and swapped `simple` header columns).
- **Clean canonical defaults + `--jcvi-compat` (chosen):** Delivers predictable behavior by default (never truncating IDs at 127 bytes, honoring all passed flags, requiring explicit molecule mode on live LAST, exiting cleanly with empty output on zero anchors) while still allowing strict oracle parity tests against pinned JCVI.

## Consequences

- Golden-fixture tests comparing against JCVI quirks must explicitly pass `--jcvi-compat`, while standard tests verify canonical behavior.
- Any newly discovered JCVI bug must be explicitly classified as either canonical parity (match by default) or a quirk (fix by default, emulate only under `--jcvi-compat`).
