# VINT engineering instructions

## Get to a working change early

- For implementation and optimisation requests, deliver working code and focused tests in the same turn. Respect explicit research, review or planning requests. Check the working tree first and preserve unrelated edits.
- Use local Graphify before broad source searches. Use the MCP tools `query_graph` for architecture, `get_neighbors` for direct relationships, `shortest_path` for connections across crates and `affected` for change impact. For focused lookups, use `graphify def`, `graphify callers`, `graphify chain` or `graphify tests`.
- Verify graph findings against the current checkout. Distinguish inferred links from confirmed calls and cite `file:line` in architecture answers. Use targeted source searches for literals and configuration, or when the local graph is unavailable, stale or incomplete.
- Rebuild the graph after a large change reaches `origin/main`: modules or many functions added, removed, moved or renamed, or about ten or more source files touched. Skip it for small edits. The graph covers `origin/main`, not unpushed work, so never build it from the working checkout. Run these commands in order in the worktree named `vint-graph` shown by `git worktree list`, stopping if one fails. If that worktree does not exist, skip the rebuild and say so. Confirm that `graphify-out/GRAPH_REPORT.md` names the new commit and report that commit. Never commit `graphify-out/`.

  ```
  git fetch origin
  git switch --detach origin/main
  graphify extract . --code-only --force --exclude "shaders/renodx" --exclude "release/bin" --exclude "release/optiscaler" --exclude "release/vise-scripts" --exclude "crates/vint-gpu/d3d12ma/D3D12MemAlloc.*"
  graphify cluster-only . --no-label
  ```

- Go directly to the owning code, its callers and relevant tests. Use the [guide](docs/engineering/README.md) and [index](docs/engineering/index.json) for targeted lookups. Check effective launcher settings when relevant. Once you can name the cost or defect, the invariant to preserve and a check that could disprove your idea, start editing. Return to research for a specific uncertainty or failed check.
- For open-ended performance work, target sustained 60 FPS (16.67 ms) at 3840×2160 with FSR Native AA and frame generation off. Prioritise the [hybrid native renderer](docs/superpowers/specs/2026-12-27-native-renderer.md). Explore adaptive caching as a separate secondary objective and hold its policy constant across renderer comparisons. Use the latest applicable [indoor evidence](docs/engineering/indoor.md) to estimate recoverable milliseconds on the critical path. Prefer removing repeated work or waits across a whole path over tuning a small fraction of it. Revisit a failed approach only when something material has changed.
- Make coordinated changes across crates, interfaces, data structures and scheduling when they solve the same problem. No separate approval or benchmark per component is needed. Get one complete path running early, test it, then extend it to the remaining callers. Keep unrelated experiments separate.

## Test renderer changes and measure FPS

- For a fast integrated build use `cargo build --locked --profile iterate -p vint --features bench`. Use matched release builds for FPS comparisons. See the [build guide](docs/engineering/runtime.md).
- Run focused tests or replays as you edit, then build and test the affected integrations. Fix failures and continue. Preserve rendering work, visual fidelity, resource ordering, data visibility, cache behaviour and accurate OSD counts. Check the specific hazards your change touches.
- Use existing evidence to start and preserve a reproducible control. A fresh baseline, deep profile and private ledger are unnecessary for coding. Judge a coordinated change as a whole.

Use these two automated workflows by default when they cover the change. Run commands from the repository root.

1. **Check the renderer without the game.** Run `python -B tools/workload.py --gpu` for the [CPU and offscreen D3D12 checks](docs/engineering/workload.md). Omit `--gpu` for CPU-only work or when hardware is unavailable. Report which checks ran. For phase comparisons use matched `--release` runs, save `--json` outside the checkout and pass `--compare <control.json>`. Report phase times in milliseconds. Never convert them to FPS.
2. **Screen real gameplay FPS.** For performance work, use [the indoor runner](docs/engineering/walking.md#screen-real-gameplay-fps-on-the-first-circuit) with `--mode screen` when the game, independent seed and warm cache are available. Use `--preset 4k-native-pro` for the standard 4K target, including precompile, unless testing another configuration. Let `tools/house_run.py` launch, drive, close and score the game. Use a fresh private folder per attempt and `--compare <control-screen-folder>` on the trial. Report first-circuit FPS, 1% low, p95, draw changes, cap warnings and failed attempts. Treat `screen.json` as indicative.

## Decide what ships

- Confirm gains, especially changes below 5%, pacing, visuals and performance defaults with matched [settled walks](docs/engineering/walking.md) using `--mode score`. For reversed pairs run `python -B tools/house_match.py --abba <control-1> <trial-1> <trial-2> <control-2>`. Keep screen and settled results separate. Go straight to settled runs when confirmation is the task. Follow the [capture guide](docs/engineering/capture.md) and profile separately when the result would change the next decision.
- If a workflow is unavailable, run the applicable checks and state what remains unverified. A failed hardware or gameplay check must be reported even if CPU checks pass.
- Decide separately whether to keep code and whether to enable it by default. Keep tested simplifications and useful prerequisites with a concrete benefit. If timing is noisy or unavailable, retain a promising experimental path disabled by default with a focused check and a specific next test. Avoid accumulating unused alternatives. Fix or isolate unsafe paths immediately. Remove your failed approach when the premise is disproved and no useful part remains.
- Promote a performance default only after repeatable gains beyond control variation with intact pacing, workload, visuals and stability. Report what changed, tests run, measured results and remaining uncertainty. Never claim an FPS gain from a counter or an unmeasured estimate.

## Repository conventions

- Use `vint` for the application and executable, `vint-*` for internal crates and `VINT_*` for switches. The separate workspace under `native/` retains the upstream `enginehook-*` crate names and builds `vint-native.exe`. Keep cache keys stable for equivalent translations. Preserve historical build names and digests.
- Follow the [output policy](crates/vint-core/src/policy.rs). Keep title files, derived caches, saves, captures, logs and dumps outside the repository. Use independent save copies. Never commit game assets or private paths from logs.
- Update affected [engineering articles](docs/engineering/README.md) once per completed change to behaviour, defaults, builds, counters, workflows or evidence. Link relevant code, pin the reviewed base revision and distinguish observations from hypotheses. For new articles follow existing front matter and add a guide link. Regenerate with `python tools/kb.py` when needed, inspect the index diff for shifted references and run `python tools/kb.py --check` before handoff.
