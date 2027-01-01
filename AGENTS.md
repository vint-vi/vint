# VINT engineering instructions

## Get to a working change early

- For implementation and optimisation requests, deliver working code and focused tests in the same turn. Respect explicit research, review or planning requests. Check the working tree first and preserve unrelated edits.
- Use local Graphify before broad source searches. Use the MCP tools `query_graph` for architecture, `get_neighbors` for direct relationships, `shortest_path` for connections across crates and `affected` for change impact. For focused lookups, use `graphify def`, `graphify callers`, `graphify chain` or `graphify tests`.
- Verify graph findings against the current checkout. Distinguish inferred links from confirmed calls and cite `file:line` in architecture answers. Use targeted source searches for literals and configuration, or when the local graph is unavailable, stale or incomplete.
- Rebuild the graph after a large change reaches `origin/main`: modules or many functions added, removed, moved or renamed, or about ten or more source files touched. Skip it for small edits. The graph covers `origin/main`, not unpushed work, so never build it from the working checkout. Run these commands in order in the worktree named `vint-graph` shown by `git worktree list`, stopping if one fails. If that worktree does not exist, skip the rebuild and say so. Confirm that `graphify-out/GRAPH_REPORT.md` names the new commit and report that commit. Never commit `graphify-out/`.

  ```
  git fetch origin
  git switch --detach origin/main
  graphify extract . --code-only --force --exclude "shaders/renodx" --exclude "release/bin" --exclude "release/vise-scripts"
  graphify cluster-only . --no-label
  ```

- Go directly to the owning code, its callers and relevant tests. Use the [guide](docs/engineering/README.md) and [index](docs/engineering/index.json) for targeted lookups. Check effective launcher settings when relevant. Once you can name the cost or defect, the invariant to preserve and a check that could disprove your idea, start editing. Return to research for a specific uncertainty or failed check.
- For open-ended performance work, target sustained 60 FPS (16.67 ms) at 3840×2160 with FSR Native AA and frame generation off on the [renderer](docs/engineering/full-renderer.md). Explore adaptive caching as a separate secondary objective and hold its policy constant across comparisons. Estimate recoverable milliseconds on the critical path first. Prefer removing repeated work or waits across a whole path over tuning a small fraction of it. Revisit a failed approach only when something material has changed.
- Make coordinated changes across crates, interfaces, data structures and scheduling when they solve the same problem. No separate approval or benchmark per component is needed. Get one complete path running early, test it, then extend it to the remaining callers. Keep unrelated experiments separate.

## Keep build and benchmark storage bounded

- **Before starting**, check free space on the destination volume and estimate peak use for the build, staging, seed and concurrent runs. Check `git worktree list` and active jobs. Before each build or test, check whether the game is running. If it is, wait for it to close and stay closed for three minutes.
- **Use one private task directory** under `vint-private/<task>-<date>-<id>/` beside the primary checkout. Keep new labs, staging, temporary builds and run data off the drive root. Follow the [storage workflow](docs/engineering/runtime.md#manage-private-run-storage). Reuse the normal launcher and renderer build directories separately. Give isolated builds their own disposable target.
- **Separate evidence from scratch** at creation. Record the owner, purpose, exact disposable paths and any reason to retain a large cache. Keep one unchanged seed per comparison and a fresh private copy per attempt. Retire each copy after collecting evidence. Never share writable caches or saves with the live installation.
- **Close out successful, failed and interrupted work.** Verify results, raw timings, logs (including those inside caches), settings, revisions, hashes and needed crash evidence first. Check for active users again. Remove only confirmed job outputs, including redundant cache copies, intermediate builds and unpacked staging. Resolve each path, verify containment and stop at links. Never sweep by age, wildcard or folder name alone. Preserve source, untracked edits, SDKs, release archives, saves and requested baselines.
- **Retire temporary worktrees** created for the job with `git worktree remove` only after checking tracked, untracked and ignored files and confirming the commits are retained. Never force removal. Leave existing worktrees and other people's jobs alone.
- **Report** the change in volume free space and identify sizeable leftovers, their owners and when they can be retired. On resuming an interrupted task, review its recorded scratch before allocating more.

## Test renderer changes and measure FPS

- Build the renderer with `python -B tools/build_native.py` and the launcher with `tools/build-launcher.ps1`. Use matched release builds for FPS comparisons. See the [build guide](docs/engineering/runtime.md).
- Run focused tests or replays as you edit, then build and test the affected integrations. Fix failures and continue. Preserve rendering work, visual fidelity, resource ordering, data visibility, cache behaviour and accurate OSD counts. Check the specific hazards your change touches.
- Use existing evidence to start and preserve a reproducible control. A fresh baseline, deep profile and private ledger are unnecessary for coding. Judge a coordinated change as a whole.

Use these two workflows by default when they cover the change.

1. **Check the renderer without the game.** In `native/` run `cargo test --locked --offline --workspace --no-fail-fast`. Some tests use the graphics card and some need game files. Report which ran and which could not. Run `tools/test-launcher.ps1` for launcher changes.
2. **Measure real frame times.** Use the launcher's **City benchmark** or matched camera flights on the same route, with the game, driver, settings, cache state and conversion mode fixed. Use a fresh private folder per attempt. Report FPS, 1% low, p95 and failed attempts.

## Decide what ships

- Confirm gains, especially changes below 5%, pacing, visuals and performance defaults with matched flights in the order control, trial, trial, control. Profile separately when the result would change the next decision.
- If a workflow is unavailable, run the applicable checks and state what remains unverified. A failed hardware or gameplay check must be reported even if CPU checks pass.
- Decide separately whether to keep code and whether to enable it by default. Keep tested simplifications and useful prerequisites with a concrete benefit. If timing is noisy or unavailable, retain a promising experimental path disabled by default with a focused check and a specific next test. Avoid accumulating unused alternatives. Fix or isolate unsafe paths immediately. Remove your failed approach when the premise is disproved and no useful part remains.
- Promote a performance default only after repeatable gains beyond control variation with intact pacing, workload, visuals and stability. Report what changed, tests run, measured results and remaining uncertainty. Never claim an FPS gain from a counter or an unmeasured estimate.

## Repository conventions

- Use `vint` for the application and executable, `vint-*` for internal crates and `VINT_*` for switches. The renderer under `native/` retains the upstream `enginehook-*` crate names and builds `vint-native.exe`. `apps/vint` only carries the identity the updater checks. Keep cache keys stable for equivalent translations. Preserve historical build names and digests.
- Follow the [output policy](crates/vint-core/src/policy.rs). Keep title files, derived caches, saves, captures, logs and dumps outside the repository. Use independent save copies. Never commit game assets or private paths from logs.
- Update affected [engineering articles](docs/engineering/README.md) once per completed change to behaviour, defaults, builds, counters, workflows or evidence. Link relevant code, pin the reviewed base revision and distinguish observations from hypotheses. For new articles follow existing front matter and add a guide link. Regenerate with `python tools/kb.py` when needed, inspect the index diff for shifted references and run `python tools/kb.py --check` before handoff.
