"""Block the old console emulation path from coming back.

Default (pre-commit): checks only the lines *added* in the staged diff of the
product scope. `--all`: counts every hit in the scope.
`--base REV`: checks lines added since REV instead of the staged diff.

Also refused in product source: a plain `fs::write` or `fs::rename` of a state
file (`enginehook_contract::durable` writes those).

A line may opt out only with an explicit, reviewed marker on the same line:
    // legacy-check: allow(<reason>)
Fix the code, never this check.
"""

import argparse
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Product code that must stay free of the old model. Parked areas (audio,
# input, saves) live elsewhere and are not scanned.
SCOPE = (
    "apps/enginehook/src/native_host",
    "crates/enginehook-core/src",
    "crates/enginehook-d3d12/src",
    "crates/enginehook-contract/src",
    "crates/enginehook-seam/src",
    "crates/enginehook-adapter/src",
    "crates/enginehook-cache/src",
    "crates/enginehook-telemetry/src",
)
# The runtime-switch rule also covers the rest of the product source (parked
# crates and the launcher). SCOPE refuses every environment read without a
# marker; elsewhere a read passes only when its name is listed below. A new
# name is a reviewed change of this list. Build scripts, `tests/`, examples
# and benches are not product source.
PRODUCT_SOURCE = re.compile(r"^(?:apps|crates)/[^/]+/src/.+\.rs$")
ENV_READ = re.compile(r"\benv::vars?(?:_os)?\b")
# A read by a bare name (`use std::env::var;` and then `var("X")`) cannot be held against the list.
ENV_IMPORT = re.compile(r"\buse\s+(?:std::)?env::(?:\{[^}]*\b)?vars?(?:_os)?\b")
ENV_CALL = re.compile(r"\benv::var(?:_os)?\s*\(\s*(?:\"(?P<name>\w+)\"|&?(?P<ident>[\w:]+))")

# VINT, 2026-12-30. Benchmark-only HUD label and scalar decoder comparison.
ALLOWED_ENV = frozenset("""
    LOCALAPPDATA USERPROFILE HOME XDG_CACHE_HOME SystemRoot RUST_LOG _NT_SYMBOL_PATH

    ENGINEHOOK_HOME ENGINEHOOK_SAVE_ROOT ENGINEHOOK_FULLSCREEN
    ENGINEHOOK_WINDOW_MAX ENGINEHOOK_DARK_TITLE ENGINEHOOK_ICON
    ENGINEHOOK_KEEP_AWAKE ENGINEHOOK_KEEP_RAM_GB ENGINEHOOK_RAM_TRIM ENGINEHOOK_SHOW_CONSOLE
    ENGINEHOOK_CONTROLS ENGINEHOOK_PROMPTS ENGINEHOOK_MNK
    ENGINEHOOK_NATIVE_MOUSE ENGINEHOOK_MENU_MOUSE ENGINEHOOK_MOUSE_STICK
    ENGINEHOOK_MOUSE_INVERT_Y ENGINEHOOK_MOUSE_SENS ENGINEHOOK_WHEEL_SENS
    ENGINEHOOK_WHEEL_SCROLL_INVERT ENGINEHOOK_MAP_DRAG_INVERT ENGINEHOOK_MAP_DRAG_SENS
    ENGINEHOOK_VEHICLE_AUTO_CENTER ENGINEHOOK_DUALSENSE ENGINEHOOK_GENERIC_PADS
    ENGINEHOOK_HID_PADS ENGINEHOOK_ONE_PAD ENGINEHOOK_PAD_BUTTONS ENGINEHOOK_PAD_SECONDS
    ENGINEHOOK_PAD_TRIGGER_MOTORS ENGINEHOOK_PAD_LIGHT ENGINEHOOK_PAD_TOUCHPAD ENGINEHOOK_PAD_TITLE_LIGHT
    ENGINEHOOK_PAD_TRIGGER_EFFECTS
    ENGINEHOOK_TRAINER ENGINEHOOK_SKIP_TO_IIS ENGINEHOOK_MENU_PLAY
    ENGINEHOOK_RELAUNCHED_FROM
    ENGINEHOOK_BENCHMARK_LABEL ENGINEHOOK_BCPACK_SCALAR

    ENGINEHOOK_LOG ENGINEHOOK_LOG_FILE ENGINEHOOK_LOG_SYNC ENGINEHOOK_ASYNC_LOG
    ENGINEHOOK_ASYNC_LOG_MS ENGINEHOOK_VOICE_LOG ENGINEHOOK_PAD_LOG ENGINEHOOK_GAMEPAD_LOG
    ENGINEHOOK_TIMER_LOG ENGINEHOOK_SAMPLER ENGINEHOOK_SAMPLER_HZ ENGINEHOOK_SAMPLER_THREADS
    ENGINEHOOK_SAMPLER_FOCUS
    ENGINEHOOK_STACKS ENGINEHOOK_STACKS_AT_KILL ENGINEHOOK_WATCH ENGINEHOOK_IMAGE_WATCH
    ENGINEHOOK_IMAGE_HOLD ENGINEHOOK_CRASH_SAVE ENGINEHOOK_CAPTURE ENGINEHOOK_SAVE_CAPTURE
    ENGINEHOOK_AUDIO_CAPTURE ENGINEHOOK_XMA_DUMP

    ENGINEHOOK_KEYS ENGINEHOOK_KEYS_FILE ENGINEHOOK_INPUT_REPLAY ENGINEHOOK_INPUT_RECORD
    ENGINEHOOK_GAMEPAD_SHIM ENGINEHOOK_WINDOW_OFFSCREEN ENGINEHOOK_AUDIO_TONE
    ENGINEHOOK_SAVE_PROBE ENGINEHOOK_SAVE_PROBE_EXIT ENGINEHOOK_SKIP_FILE_CHECK
    ENGINEHOOK_POKE ENGINEHOOK_TITLE_PATCH ENGINEHOOK_SHADER_ONLY ENGINEHOOK_SHADER_SAVE
    ENGINEHOOK_EXIT_CHILD ENGINEHOOK_TRAP_LOG ENGINEHOOK_BCPACK_TABLES ENGINEHOOK_BCPACK_CASES
    ENGINEHOOK_XMA_STREAMS ENGINEHOOK_XMA_REFERENCE ENGINEHOOK_SAVE_STOP ENGINEHOOK_SAVE_CHILD
    ENGINEHOOK_SAVE_OP
""".split())

# Known debt: these still change how the product runs. Only shrink this list.
ALLOWED_ENV |= frozenset("""
    ENGINEHOOK_TITLE_AFFINITY ENGINEHOOK_CLZERO_ASK ENGINEHOOK_MAX_STEP ENGINEHOOK_FILE_BUFFERED
    ENGINEHOOK_XMA_PRIORITY ENGINEHOOK_SKIP_TITLE_ASSERTS ENGINEHOOK_TITLE_WATCHDOG
    ENGINEHOOK_MOUSE_WARP ENGINEHOOK_DPI_AWARE
""".split())

# Reads whose name is not a literal on the line, by file and identifier.
ALLOWED_ENV_IDENTS = frozenset(
    (path, ident)
    for path, idents in {
        # Reviewed VINT Play settings. Renderer code receives a snapshot and
        # retains the blanket prohibition on reading the process environment.
        "apps/enginehook/src/run/mod.rs": "VINT_THEME_BG VINT_THEME_ACCENT VINT_EXPOSURE VINT_FSR_FG_VERSION",
        "crates/enginehook-pads/src/settings.rs": "VINT_DS_TRIGGER_STRENGTH",
        "crates/enginehook-pads/src/haptics/mod.rs": "VINT_DS_HAPTICS VINT_HAPTICS_GAIN_DB",
        "apps/enginehook/src/play.rs": "k",
        "apps/enginehook/src/run/archives.rs": "ARCHIVE_CHECK_ENV SKIP_FILE_CHECK_ENV",
        "crates/enginehook-hle/src/host.rs": "CHILD",
        "crates/enginehook-hle/src/modules/audio/capture.rs": "TARGET",
        "crates/enginehook-hle/src/modules/gameinput/mapping.rs": "name",
        "crates/enginehook-hle/src/modules/lifecycle.rs": "name RELAUNCHED_FROM",
        "crates/enginehook-hle/src/modules/net.rs": "name",
        "crates/enginehook-host/src/config.rs": "k",
        "crates/enginehook-loader/src/detail.rs": "var",
    }.items()
    for ident in idents.split()
)

# A state file (what the program or the player counts on at the next start) is
# written by `enginehook_contract::durable` alone: a plain write or rename can
# leave it empty after a power loss. Listed here: what is no such file.
STATE_WRITE = re.compile(r"\bfs::(?:write|rename)\s*\(")
TEST_FILE = re.compile(r"/tests/|(?:^|/)tests?(?:_\w+)?\.rs$|_tests?\.rs$|/src/bin/")
PLAIN_WRITES = frozenset(
    where + name
    for where, names in {
        "crates/enginehook-contract/src/": "durable.rs",
        # Folders and whole packs, each with an order of its own steps.
        "crates/enginehook-cache/src/": "generation.rs merge.rs records.rs",
        "crates/enginehook-hle/src/modules/xgamesave/": "handles.rs",
        "crates/enginehook-saves/src/": "store.rs",
        # A file set aside under another name.
        "apps/enginehook/src/launcher/": "app.rs",
        "crates/enginehook-d3d12/src/pipeline/prepare/precreate/": "limit_roots.rs",
        # Begun anew at every start; a cut one reads as none.
        "crates/enginehook-d3d12/src/pipeline/prepare/precreate/attempts.rs": "",
        # Whether a folder can be written.
        "crates/enginehook-host/src/": "data_folder.rs",
        # Logs, dumps and tables for us.
        "apps/enginehook/src/": "measure/counters_dump.rs shader.rs measure/thread_profile/categories.rs "
                                "measure/thread_profile/commit_pass.rs measure/thread_profile/mem_pass.rs",
        "crates/enginehook-adapter/src/": "descriptors/arena_census.rs first_list/inputs.rs",
        "crates/enginehook-contract/src/privacy.rs": "",
        "crates/enginehook-contract/src/screen.rs": "",
        "crates/enginehook-d3d12/src/": "measure/buffer_readers.rs measure/capture/file.rs console/device/pipeline_probe.rs "
                                        "pipeline.rs pipeline/measure/first_use.rs present/probe.rs "
                                        "present/screen_watch.rs descriptor/shared_census.rs "
                                        "machine/memory/memory_detail.rs "
                                        "machine/memory/target_log.rs machine/memory/target_use.rs measure/sync_trace.rs",
        "crates/enginehook-d3d12/src/measure/gpu_time/": "barriers_on.rs executes_on.rs exposed_on.rs "
                                                 "lists_on.rs marker_on.rs mesh_on.rs program_on.rs "
                                                 "stops.rs timeline_on.rs work_on.rs",
        "crates/enginehook-hle/src/modules/audio/": "xma_decode.rs",
        "crates/enginehook-loader/src/": "report/crash.rs report/sampler/roles.rs save_capture.rs",
    }.items()
    for name in names.split() or [""]
)

# Everywhere in the product: the deleted crates must never be referenced again.
EVERYWHERE = ("apps", "crates")

ALLOW = re.compile(r"legacy-check:\s*allow\([^)]+\)")

EVERYWHERE_CHECKS = {
    "deleted-crate": r"\bleila[_-]gpu\b|\bnative_xmem\b|\bmodules::xmem\b",
    "old-repo-path": r"worktrees/|VIctory|Belobug|master-dev-2026",
}
SCOPE_CHECKS = {
    # Names alone no longer catch anything the reviews and the API checks below
    # do not, and they kept refusing title shader names and prose.
    "runtime-switch": r"\benv::vars?(?:_os)?\s*\(",
    # Watching or hashing title memory to find what changed is the UMA model
    # (copy what the CPU wrote) however native the API; placing a resource
    # over title memory or asking for large pages is the console layout. No
    # exception: memory lent to the driver can cost a page walk at
    # every submission.
    "memory-watch": (
        r"\b(?:GetWriteWatch|ResetWriteWatch|OpenExistingHeapFrom\w*|"
        r"MEM_LARGE_PAGES|SetProcessWorkingSetSize\w*|AddVectoredExceptionHandler|"
        r"PAGE_GUARD)\b"
    ),
    "hle": r"\benginehook_hle\b|\bHleResolver\b",
}


def compiled(checks):
    return [(k, re.compile(v, re.I if k != "runtime-switch" else 0)) for k, v in checks.items()]


EVERY = compiled(EVERYWHERE_CHECKS)
SCOPED = compiled(SCOPE_CHECKS)


def in_scope(path):
    return any(path == s or path.startswith(s + "/") for s in SCOPE)


def in_everywhere(path):
    return path.endswith(".rs") or path.endswith(".toml")


def scan_line(path, line):
    if ALLOW.search(line):
        return []
    stripped = line.strip()
    hits = []
    for key, rx in EVERY:
        if rx.search(line):
            hits.append(key)
    if not path.endswith(".rs") or stripped.startswith("//"):
        return hits
    if in_scope(path):
        for key, rx in SCOPED:
            if rx.search(line):
                hits.append(key)
    elif PRODUCT_SOURCE.match(path) and unlisted_env_read(path, line):
        hits.append("runtime-switch")
    if "runtime-switch" not in hits and (in_scope(path) or PRODUCT_SOURCE.match(path)) and ENV_IMPORT.search(line):
        hits.append("runtime-switch")
    return hits


def unlisted_env_read(path, line):
    """True when the line reads an environment variable that is not listed."""
    calls = list(ENV_CALL.finditer(line))
    if len(calls) != len(ENV_READ.findall(line)):
        return True
    return any(
        m["name"] not in ALLOWED_ENV if m["name"] else (path, m["ident"]) not in ALLOWED_ENV_IDENTS
        for m in calls
    )


def state_write(path, line):
    """True when the line writes or renames a file past `enginehook_contract::durable`."""
    return bool(
        STATE_WRITE.search(line) and PRODUCT_SOURCE.match(path) and path not in PLAIN_WRITES
        and not TEST_FILE.search(path) and not ALLOW.search(line) and not line.strip().startswith("//")
    )


def test_module(text):
    """The line where the tests at the end of a source file begin; past its end if there are none."""
    lines = text.splitlines()
    for n, line in enumerate(lines, 1):
        if line == "#[cfg(test)]" and any(l.startswith("mod ") and l.endswith("{") for l in lines[n:n + 2]):
            return n
    return len(lines) + 1


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True,
                          encoding="utf-8", errors="replace", check=True).stdout


# Changed by VINT on 2026-12-30 to resolve diffs and Git objects relative to this workspace.
def added_lines(base):
    # --no-renames: a file moved into the scope is all added lines, not a rename with none.
    args = ["diff", "--relative", "--unified=0", "--no-color", "--no-ext-diff", "--no-renames"]
    args += [base] if base else ["--cached"]
    args += ["--", *EVERYWHERE]
    path, number = None, 0
    for raw in git(*args).splitlines():
        if raw.startswith("+++ "):
            path = raw[6:] if raw.startswith("+++ b/") else None
        elif raw.startswith("@@"):
            m = re.search(r"\+(\d+)", raw)
            number = int(m.group(1)) if m else 0
        elif raw.startswith("+") and path and in_everywhere(path):
            yield path, number, raw[1:]
            number += 1


def all_lines():
    for top in EVERYWHERE:
        for p in (ROOT / top).rglob("*"):
            if p.is_file() and p.suffix in (".rs", ".toml") and "target" not in p.parts:
                rel = p.relative_to(ROOT).as_posix()
                for i, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                    yield rel, i, line


MAX_LINES = 1200


def checked_text(base, path):
    """`path` in the checked version (index, or work tree with --base); empty if it is not there."""
    try:
        return (ROOT / path).read_text(encoding="utf-8", errors="replace") if base \
            else git("show", f":./{path}")
    except (OSError, subprocess.CalledProcessError):
        return ""


def line_count(base, path):
    """Lines of `path` in the checked version."""
    return checked_text(base, path).count("\n")


def state_writes(lines, text):
    """(path, line number, line) of the state files written plainly outside tests."""
    begins = {}
    for path, n, line in lines:
        if state_write(path, line):
            if path not in begins:
                begins[path] = test_module(text(path))
            if n < begins[path]:
                yield path, n, line


def old_line_count(base, path):
    """Lines of `path` before the change (0 for a new file)."""
    try:
        return git("show", f"{base or 'HEAD'}:./{path}").count("\n")
    except subprocess.CalledProcessError:
        return 0


def too_large(base, paths):
    """Rust files over MAX_LINES that this change makes longer (a shrinking file passes). Split them
    (a module per concern, tests in a sibling `tests.rs`) instead."""
    for path in sorted(paths):
        if path.endswith(".rs"):
            n = line_count(base, path)
            if n > MAX_LINES and n > old_line_count(base, path):
                yield path, n


CONTRACTS = "docs/plan/contracts"
IMPLEMENTED = re.compile(r"(?<!partly )(?<!not )(?<!un)\bimplemented\b", re.I)
# An open field: `Unknown`/`UNKNOWN`, or a lowercase value after `:`/`|`. Refusal names
# (`-unknown-base`, `texture-unknown-key`) and prose like "an unknown shape" do not count.
UNKNOWN = re.compile(r"(?<![-\w`])(?:Unknown|UNKNOWN)(?![-\w])|[:|]\s*\**unknown\b(?![-\w])")
UNKNOWN_RULE = re.compile(r"unknown\s+lines?\s+block", re.I)


def contract_status(text):
    """The `Status:` header line of a contract (first 12 lines), or ''."""
    for line in text.splitlines()[:12]:
        if re.match(r"\W*Status\b", line, re.I):
            return line
    return ""


def unknown_lines(text):
    """(line number, line) of every open `Unknown` field of an implemented contract."""
    if not IMPLEMENTED.search(contract_status(text)):
        return []
    return [(n, l) for n, l in enumerate(text.splitlines(), 1)
            if UNKNOWN.search(l) and not UNKNOWN_RULE.search(l)]


def changed_contracts(base):
    args = ["diff", "--relative", "--name-only", "--no-color", "--no-ext-diff", "--diff-filter=d"]
    args += [base] if base else ["--cached"]
    args += ["--", CONTRACTS]
    return [p for p in git(*args).splitlines() if p.endswith(".md")]


def read_contract(base, path):
    try:
        return (ROOT / path).read_text(encoding="utf-8", errors="replace") if base \
            else git("show", f":./{path}")
    except (OSError, subprocess.CalledProcessError):
        return ""


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--all", action="store_true", help="count every hit in the tree")
    ap.add_argument("--base", help="check lines added since this revision")
    ap.add_argument("--contracts", action="store_true",
                    help="list every implemented contract that still has an Unknown line")
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

    if args.contracts:
        found = 0
        for p in sorted((ROOT / CONTRACTS).glob("*.md")):
            hits = unknown_lines(p.read_text(encoding="utf-8", errors="replace"))
            found += bool(hits)
            for n, l in hits:
                print(f"{CONTRACTS}/{p.name}:{n}: [implemented-unknown] {l.strip()[:140]}")
        return 1 if found else 0

    if args.all:
        per_file, kinds = Counter(), Counter()
        everything = list(all_lines())
        for path, _, line in everything:
            for k in scan_line(path, line):
                per_file[path] += 1
                kinds[k] += 1
        for path, n, line in state_writes(everything, lambda path: checked_text("work tree", path)):
            print(f"{path}:{n}: [state-write] {line.strip()[:140]}")
            per_file[path] += 1
            kinds["state-write"] += 1
        for path, n in per_file.most_common():
            print(f"{n:6d} {path}")
        print("total:", sum(kinds.values()), dict(kinds))
        return 0 if not kinds else 1

    added = list(added_lines(args.base))
    hits = [(p, n, l, k) for p, n, l in added for k in scan_line(p, l)]
    for p, n, l, k in hits:
        print(f"{p}:{n}: [{k}] {l.strip()[:140]}")
    plain = list(state_writes(added, lambda path: checked_text(args.base, path)))
    for p, n, l in plain:
        print(f"{p}:{n}: [state-write] {l.strip()[:140]}")
    unknown = [(p, n, l) for p in changed_contracts(args.base)
               for n, l in unknown_lines(read_contract(args.base, p))]
    for p, n, l in unknown:
        print(f"{p}:{n}: [implemented-unknown] an implemented contract keeps an Unknown line: "
              f"{l.strip()[:120]}")
    big = list(too_large(args.base, {p for p, _, _ in added}))
    for p, n in big:
        print(f"{p}: [file-too-large] {n} lines > {MAX_LINES}: split it before adding more")
    if unknown:
        print(f"\ncheck_legacy: {len(unknown)} Unknown line(s) in changed implemented contract(s). "
              "Answer them or move the contract back to draft.")
    if big and not hits:
        print(f"\ncheck_legacy: {len(big)} file(s) over {MAX_LINES} lines grow. Split them.")
        return 1
    if plain:
        print(f"\ncheck_legacy: {len(plain)} file(s) written plainly. A state file goes through "
              "enginehook_contract::durable; a log or dump is listed in PLAIN_WRITES.")
    if (unknown or plain) and not hits:
        return 1
    if hits:
        print(f"\ncheck_legacy: {len(hits)} added line(s) bring back the old path. "
              "Fix the code; do not weaken the check.")
        return 1
    print("check_legacy: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
