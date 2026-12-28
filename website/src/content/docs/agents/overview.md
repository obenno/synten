---
title: Using synten with AI Agents
description: Machine-readable documentation endpoints (/llms.txt, raw .md mirrors) and a ready-to-paste prompt for operating synten via AI coding agents.
---

This documentation site publishes machine-readable Markdown endpoints alongside every HTML page so AI coding assistants can inspect exact flags, formats, and install channels without scraping HTML noise.

## Machine-readable documentation endpoints

| Endpoint | Purpose |
|---|---|
| [`/llms.txt`](/synten/llms.txt) | Compact index of all `synten` documentation pages with titles, descriptions, and links. |
| [`/llms-full.txt`](/synten/llms-full.txt) | Complete combined Markdown documentation across every guide and reference page in one file. |
| [`/llms-small.txt`](/synten/llms-small.txt) | Minified high-density documentation bundle for smaller context windows. |
| `<page-url>.md` | Raw Markdown mirror of any individual page (for example, [`reference/cli.md`](/synten/reference/cli.md) or [`reference/formats.md`](/synten/reference/formats.md)), advertised via `<link rel="alternate" type="text/markdown">`. |

Every documentation page also provides a **Copy as Markdown** button directly beneath the page title.

## Copy-paste prompt: run synten with an AI agent

Paste the prompt below into an AI coding assistant when you want the agent to verify or install `synten` and run a comparative-genomics synteny analysis on your genomes.

```text
Use synten (>= 0.1.0) to run my comparative-genomics synteny analysis.
Read https://obenno.github.io/synten/llms.txt (or fallback to `synten --help` and local README.md if offline).

1. Pre-flight & install:
   - Check `synten --version`. If missing, detect OS/arch and install non-interactively in user space:
     - Linux/macOS/Windows x64 (`v0.2.0+`): prefer `npx -y @axonflux/synten --version` or download the matching archive (`.tar.gz` on Linux/macOS, `.zip` on Windows x64) + `SHA256SUMS.txt` from https://github.com/obenno/synten/releases (verify SHA-256) or `cargo install --git https://github.com/obenno/synten.git --locked` (requires external LAST for live runs).
     - Windows ARM64: run the `x64` bundle via Prism emulation, run inside WSL2 (Linux bundle), or use Cargo for offline saved-hit workflows.
   - Never run `sudo`, scaffold a new app, or overwrite existing output directories silently.

2. Inspect inputs & run:
   - Check whether saved `<A>.<B>.last[.zst|.gz]` alignments already exist (offline mode; no `--dbtype` needed) or live alignment is needed (require explicit `--dbtype prot` for `.pep` or `--dbtype nucl` for `.cds`—ask once if ambiguous).
   - Run `synten ortholog <A> <B>` (adding `--quota <qa:qb>`, `--full`, `--self`, or `--jcvi-compat` only if requested) and verify outputs with `synten summary` and `synten depth`.

3. Guardrails & return:
   - Stop after 2 identical errors with exact `stderr` and fallback options.
   - Return: installed `synten` version, exact command run, output file paths, block/anchor summary counts, and any data or compatibility caveats.
```
