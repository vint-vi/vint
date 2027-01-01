# VINT engineering guide

Go straight to the task below or search for the owning symbol. VINT has one renderer, the [native workspace](../../native/UPSTREAM.md) based on EngineHook, and a desktop launcher that prepares, starts and updates it.

| Task | Read first |
|---|---|
| Set up, prepare, tune or troubleshoot the renderer | [Renderer in the VINT launcher](full-renderer.md) |
| Build either workspace, find the owning crate or review menu compatibility | [Build and source map](runtime.md) |
| Build the desktop launcher and check profile compatibility | [VINT launcher](launcher.md) |
| Verify runtime dependencies, build the ZIPs or publish a release | [Windows releases](releases.md) |
| Review embedded fonts, glyph fallback and overlay composition | [Overlay typography](osd-typography.md) |
| Design a menu, HUD or notification with the VINT visual system | [OSD design system](osd-design-system.md) |
| Reconcile setup progress, learned pipelines and warm starts | [Pipeline counts and warm starts](pipeline-counts.md) |
| Choose the README settings and report the complete VIrage track | [VIrage reference benchmark](virage.md) |

VINT's first renderer was removed on 1 January 2027. Its source, measurements and experiments are in [the guide at the last commit that had both](https://github.com/vint-vi/vint/tree/7365323908c7825bd25bdf99df538e3d5c5ad1474b15e5801b888e90d20946e5/docs/engineering). Those figures do not describe the current renderer.

## Search from the repository root

Use the [Graphify queries](runtime.md#trace-the-renderer-with-graphify) to follow calls across the Rust and launcher code. Check the current checkout for edits made since the graph was built.

```powershell
$kb = Get-Content -Raw docs/engineering/index.json | ConvertFrom-Json
$kb.articles | Where-Object { $_.switches -contains 'VINT_OWNED_ADDONS' } | Select-Object path,kind
$kb.articles | Where-Object { $_.symbols -contains 'FullRenderer' } | Select-Object path,sections
rg -n 'fn rasterize' crates native/crates
python tools/kb.py --check
```

## Maintaining the guide

Each article has YAML front matter with JSON values on single lines. `id` is the file stem, `kind` distinguishes source, observation, runbook and plan, and `revision` pins the source review. [index.json](index.json) adds headings, related articles, switches and repository-relative source links with the referenced line text. Search the body for symptom descriptions and the index for exact symbols.

Historical 40-digit revisions refer to the credited upstream repository. Use Python 3.10+ with no external packages. After source changes, compare `git diff HEAD~1 HEAD -- native launcher crates` and check other affected modules. Follow symbols if lines moved. Review changed assumptions, link to the new locations and update each reviewed article's revision. Run `python tools/kb.py` and inspect the index diff before `python tools/kb.py --check`. The check detects shifted lines and missing article links. It cannot verify that unchanged signatures still mean the same thing.

For new measurements include build identity, scene and cache state, instrumentation, raw-data digest, reproduction command, units, population, contrary evidence and limits. Keep local captures and game files outside the source tree.
