# Contributing

Thank you for your interest. This page lists what a change must meet. The code is
GPL-3.0-or-later, and by contributing you agree that your change is published
under that licence.

## Start with an issue

Open an issue before you write code, except for a small and obvious fix. Say:

- **what you want to achieve**, as a result that someone can see or measure;
- **why** it is needed: the problem, with a log or a measurement;
- **how** you plan to do it.

Wait for an answer before you start a large change, so that two people do not do
the same work. To report a problem, see
[Getting started](docs/getting-started.md#5-when-it-stops).

## If you use AI

AI tools are welcome. Open the issue or pull request with a very short explanation
written by you: what you want to achieve and why. Two or three sentences are
enough. Below it, you can paste the part written by the AI.

## Before you start

- [Building](docs/building.md): set up and build.
- [Architecture](docs/architecture.md): the layers, the terms and the rules.
- [Development](docs/development.md): how to work on a change.

Turn on the commit checks once per clone:

```powershell
git config core.hooksPath .githooks
```

## Fix the cause

- **Name the cause.** Say in the commit message which fact was wrong or missing,
  and what provides it now.
- **Check the original problem.** It must be gone, not moved. Changing an engine
  value so that a symptom disappears is not a fix.
- **Do not hide a failure.** No longer timeouts, larger limits, skipped draws or
  disabled paths in place of a fix.
- **No fallback.** Code handles a request or refuses it by name (`STRICT STOP`).
  There is no setting that chooses another path.

## Rules for the graphics code

- Every graphics resource is booked in the one `ResourceBook` before the engine
  sees it. A lookup never creates anything.
- The console's memory system is not recreated.
- Title addresses belong in `crates/enginehook-adapter/sites/<seam>.toml`, with
  the instruction bytes and their hash. They never appear in a handler.
- Every fact about the title needs evidence, written in the pull request. Do not guess.
- Counters measure. They never choose a path.

## What must not be in a commit

- Game files or anything taken or converted from them; see the
  [asset policy](docs/asset-policy.md).
- Personal data: names, paths from your computer, hardware serial numbers, keys,
  logs.
- Generated files such as `target/`, caches, archives and screenshots.
- Code from another project without its licence and its credit. Add a file
  that holds such code to `docs/provenance.tsv`; one of our own has no row there.

## Before you send a change

- Write code, comments, documents and messages in English.
- Keep to one subject per change.
- Run the tests of the crate you changed ([Building](docs/building.md#tests)),
  and add one for the fix and one for the refusal.
- Run `cargo check -p enginehook`, `python tools/check_legacy.py`,
  `python tools/check_card.py` and
  `python tools/check_private.py`.
- Say what you tested, on which graphics card, and what you did not test.

## The pull request

Someone who reads only the pull request must understand what you did and why.
Write:

1. **Goal:** what changes for the player or for the code, and the linked issue.
2. **Cause:** what was wrong or missing, and how you know.
3. **Change:** what you did, and why this way.
4. **Tests:** the exact commands or steps, the hardware, and the result before and
   after. Use the same scene and settings for both. For performance, give frame
   times from several runs.
5. **Not tested:** what you could not check.

Each new test must fail without your change, and its name must say what it proves.
