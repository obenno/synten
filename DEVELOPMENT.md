# DEVELOPMENT.md

## META
- Status: `A`=Active, `P`=Partial/WIP, `X`=Superseded
- Area: `INF`=Infra/Repo, `IO`=BED/BlastTab/Anchors, `ALN`=LAST adapter, `FLT`=BlastFilter, `SCN`=Synteny scan, `LFT`=Liftover, `QTA`=Quota BIP, `PRJ`=Projection/RBH, `RPT`=Reporting, `CLI`=CLI/Packaging
- Kind: `D`=Decision, `I`=Impl, `F`=Fix, `T`=Test/Fixture, `R`=Refactor
- Entry: `<UTC-ISO8601> <ID>[<Status><Area><Kind>]: D:<decision+why> | C:<invariants> | F:<files> | V:<validation> | L:<limits/next>`

## STATE
- Version: `synten` `0.1.0` (Rust edition `2024`, MSRV `1.85`, verified on `rustc 1.100.1`, `MIT OR Apache-2.0`)
- Branches: `main` (release), `dev` (shared integration); remote `origin`=`https://github.com/obenno/synten.git`
- Oracle pins: JCVI `tanghaibao/jcvi@90e3811`, LAST `mcfrith/last@7485309` (v1655, GPL-3.0+), DIAMOND benchmark-only `59dab9c` (v2.2.9)
- Implemented: M0 Cargo crate + core M1 deps (`clap`, `zstd`, `flate2`, `rayon`, `thiserror`, dev `tempfile`) + 9 module stubs (`io,align,filter,scan,liftover,quota,project,report,cli`), `clap`-backed `--help`/`--version` CLI + offline tests (`tests/cli_offline.rs`), GitHub Actions CI (`.github/workflows/ci.yml`: Linux `stable` + MSRV `1.85` + macOS `stable`), pinned JCVI golden fixtures (`tests/fixtures/{MANIFEST.toml,README.md,cross_small,self_small,edge_cases}` + `tests/fixtures_integrity.rs`), specs/glossary/ADRs (`TARGET.md`, `docs/spec/synten-v0.1-spec.md`, `GLOSSARY.md`, `docs/adr/0001..0003`, `AGENTS.md`), GitHub milestones `M0`–`M4` + issues `#1`–`#12`
- Active invariants: offline saved-hit mode needs zero LAST binaries; disk-spooled multi-pass streaming `BlastTab` parser w/ transparent `.zst`/`.gz` read & `auto` zstd on bulky `.last`/`.last.filtered`; inline self-filter (no `.P98L0.inverse` unless `--jcvi-compat`); canonical parity defaults (`--jcvi-compat` for JCVI quirks); JCVI MCscan CLI mimicry + flat aliases w/ always-recomputed Rust stages; pure-Rust `BipSolver` default (notify user before any optional HiGHS feature); `main` receives work via `dev` only
- Open limits: no parser/pipeline code, concrete pure-Rust solver crate pick, or npm packaging yet

## LOG
2026-12-20T08:51Z T001[A INF T]: D:Freeze pinned JCVI@90e3811 golden fixtures (cross_small, self_small, 12 edge_cases) + MANIFEST.toml + offline integrity test | C:64KB deterministic corpus w/ .zst/.gz parity, zero Python/LAST at test time, verified JCVI cblast/Grouper/liftover/filter_blocks micro-details | F:tests/fixtures/**,tests/fixtures_integrity.rs,DEVELOPMENT.md | V:fmt+clippy(-D warnings)+test(17/17) #2 | L:ready for M1 #3-#7 parity tests
2026-12-20T08:46Z I001[A INF I]: D:Add GH Actions CI(Linux stable+MSRV 1.85+macOS) & M1 core deps(clap/zstd/flate2/rayon/thiserror+tempfile) | C:56 locked crates MSRV<=1.85 & permissive; 0 warnings; offline PATH="" CLI tests | F:.github/workflows/ci.yml,Cargo.{toml,lock},src/{lib,cli}.rs,tests/cli_offline.rs,DEVELOPMENT.md | V:fmt+clippy(-D warnings)+test(8/8,stable+1.95) #1 | L:next #2 fixtures+#3-#7 M1
2026-12-20T08:31Z D003[A INF D]: D:Author v0.1 technical spec and publish M0-M4 GitHub milestones+12 ticket issues on obenno/synten | C:12 vertical-slice tickets w/ explicit dependency graph, canonical vs --jcvi-compat matrix, pure-Rust BipSolver default | F:docs/spec/synten-v0.1-spec.md,DEVELOPMENT.md | V:gh milestones(#1-#5)+issues(#1-#12) created | L:start #1+#2(M0)
2026-12-20T08:23Z D002[A INF D]: D:Settle pre-M1 CLI/replay/parity/domain contracts; add GLOSSARY, AGENTS, ADR-0001..0003 | C:JCVI CLI mimicry+recompute stages, disk-spooled replay+auto zstd(.last/.filtered)+inline self-filter, canonical defaults+--jcvi-compat, explicit --dbtype/--mode, pure-Rust BipSolver(notify before HiGHS) | F:GLOSSARY.md,AGENTS.md,docs/adr/000{1,2,3}-*.md,TARGET.md,DEVELOPMENT.md | V:docs review | L:M0 golden fixtures+M1 slice
2026-12-20T04:34Z D001[A INF D]: D:Init synten repo (renamed from mcscan to avoid JCVI/MCScanX clashes) w/ main+dev, TARGET.md, 0-dep Cargo skeleton | C:9-mod layout, MIT/Apache-2.0 Rust + external GPL-3+ LAST, feature branches off dev | F:Cargo.toml,src/{lib,main,cli,io,align,filter,scan,liftover,quota,project,report}.rs,TARGET.md,README.md,.gitignore,DEVELOPMENT.md | V:cargo fmt+clippy(-D warnings)+test(2/2) pass | L:unpushed; next M0 golden fixtures + M1 offline slice
