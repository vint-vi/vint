# Tools

Scripts that check EngineHook, written in Python 3. Run them from the root of the
source code.

Building and playing needs none of them ([Building](../docs/building.md)). Every
script explains its options at the top of the file, and most also with `--help`.

## Checks

[CONTRIBUTING](../CONTRIBUTING.md) says which of them a change must pass. They need
neither the game nor the network.

| Script | What it checks |
|---|---|
| `check_legacy.py` | No code of the old console emulation path comes back. Runs before each commit. |
| `check_card.py` | No test, example or bench opens the graphics card outside `enginehook-test-card`. Runs before each commit. |
| `check_private.py` | No local paths, computer ids or personal names in a commit. Runs before each commit. |

The `test_*.py` files test these scripts: `python -m unittest tools/test_check_legacy.py`.

## Checking the hook addresses

This test compares every row of `crates/enginehook-adapter/sites/*.toml` with the
game's program file, which you must have in the folder `game/title` beside the folder of the source code:

```powershell
cargo test --offline -p enginehook-adapter --test site_audit -- --include-ignored
```
