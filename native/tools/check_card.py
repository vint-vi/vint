"""Keep test programs off the user's graphics card (docs/building.md, "Tests").

Tests, examples and benches take their device from `enginehook-test-card`:
`warp()`, or `card()` in a `card_test!`. This check refuses, in the staged tree:

- a device made or an adapter picked anywhere else than there and in the
  product's own device opening (`PRODUCT`);
- a test marked as needing the card in any other way than `card_test!`;
- a crate that can reach a device without the barrier in its test programs
  (the dev-dependency on `enginehook-contract` with `test-card`), and the
  feature `test-card` anywhere the product could get it.

It also keeps the makers of cards in one place (docs/building.md, "A maker in
one place"): `gpu_build::NVIDIA`, `gpu_build::INTEL` and their cargo features
are refused outside `MAKERS` and the test files. The code asks `gpu_build.rs`
a named fact of the card instead.

A line that only reads facts, or asks for the card's permission itself, says so:
    // card-check: allow(<reason>)
`--worktree` checks the files as they are instead of the staged ones.
"""

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HELPER = "crates/enginehook-test-card/"

# What makes a device or picks an adapter, and our own calls that do.
ASKS = re.compile(
    r"\b(?:D3D12CreateDevice|D3D12GetInterface|D3D11CreateDevice\w*|D3D11On12CreateDevice|D3D12Core(?:CreateLayeredDevice)"
    r"|CreateDeviceFactory|ID3D12DeviceFactory|agsDriverExtensionsDX12_CreateDevice|ags::create_device"
    r"|EnumAdapters1?|EnumAdapterByGpuPreference|EnumAdapterByLuid|EnumWarpAdapter|DXCoreCreateAdapterFactory"
    r"|D3DKMTOpenAdapter\w*|AdapterRequest::(?:Default|Luid))\b"
    r"|\bopen_pipeline_device\s*\("
)
MARKED = re.compile(r"#\[ignore\s*=\s*\"[^\"]*\b(?:gpu|card|hardware|(?:real|D3D12) adapter)\b", re.I)
ALLOW = re.compile(r"card-check:\s*allow\([^)]+\)")
TEST_MODULE = re.compile(r"#\[cfg\((?:all\()?test\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")

# The product's own device opening and what it reads of its adapter; the part
# of these files outside their test modules. A new file here is reviewed.
PRODUCT = frozenset("""
    apps/enginehook/src/precompile.rs
    apps/enginehook/src/prepare.rs
    apps/enginehook/src/prewarm.rs
    crates/enginehook-adapter/src/device/display_mode.rs
    crates/enginehook-adapter/src/device/mod.rs
    crates/enginehook-d3d12/src/ags.rs
    crates/enginehook-d3d12/src/device.rs
    crates/enginehook-d3d12/src/device_ags.rs
    crates/enginehook-d3d12/src/pipeline/prepare/disk.rs
    crates/enginehook-d3d12/src/present/screen_watch.rs
    crates/enginehook-d3d12/src/residency.rs
""".split())

CARD = {"enginehook-d3d12"}

# A maker of cards named in the code: the constant or the cargo feature.
MAKER = re.compile(r'gpu_build::(?:\{[^}]*)?\b(?:NVIDIA|INTEL)\b|feature\s*=\s*"(?:nvidia|intel)"')
TEST_FILE = re.compile(r"(?:^|/)tests?(?:_\w+)?\.rs$|_tests?\.rs$|/(?:tests|benches|examples)/")
# Where a maker is named: the facts, the device opening, the modules only one
# maker has (each names its feature once, there), and the choice of the
# translator's driver. A new file here is reviewed.
MAKERS = frozenset("""
    crates/enginehook-d3d12/src/gpu_build.rs
    crates/enginehook-d3d12/src/device.rs
    crates/enginehook-d3d12/src/device_standard.rs
    crates/enginehook-d3d12/src/device_start.rs
    crates/enginehook-d3d12/src/card_probe.rs
    crates/enginehook-d3d12/src/pipeline/prepare/compile_stack.rs
    crates/enginehook-d3d12/src/pipeline/make/first_bind.rs
    crates/enginehook-d3d12/src/pipeline/stage/translator.rs
""".split())


def files(worktree, patterns):
    """(path, text) of every tracked file of `patterns`, staged or on disk."""
    args = ["git", "ls-files", "-s", "--", *patterns]
    listed = subprocess.run(args, cwd=ROOT, capture_output=True, check=True, text=True, encoding="utf-8").stdout
    entries = [(line.split("\t", 1)[1], line.split()[1]) for line in listed.splitlines()]
    if worktree:
        for path, _ in entries:
            if (ROOT / path).is_file():
                yield path, (ROOT / path).read_text(encoding="utf-8", errors="replace")
        return
    asked = "".join(f"{blob}\n" for _, blob in entries).encode()
    out = subprocess.run(["git", "cat-file", "--batch"], cwd=ROOT, input=asked, capture_output=True, check=True).stdout
    at = 0
    for path, _ in entries:
        end = out.index(b"\n", at)
        size = int(out[at:end].split()[2])
        yield path, out[end + 1:end + 1 + size].decode("utf-8", "replace")
        at = end + 1 + size + 1


def scan(path, text):
    """(line number, kind, line) of every hit in a Rust file."""
    if path.startswith(HELPER):
        return []
    makers = path in MAKERS or TEST_FILE.search(path)
    module = TEST_MODULE.search(text) if path in PRODUCT else None
    tests_from = text.count("\n", 0, module.start()) if module else (None if path in PRODUCT else 0)
    hits = []
    for at, line in enumerate(text.splitlines()):
        bare = line.strip()
        if bare.startswith("//") or ALLOW.search(line):
            continue
        if MARKED.search(line):
            hits.append((at + 1, "card-mark", bare))
        if not makers and MAKER.search(line):
            hits.append((at + 1, "card-maker", bare))
        if tests_from is None or at < tests_from or bare.startswith("use "):
            continue
        if ASKS.search(line):
            hits.append((at + 1, "card-ask", bare))
    return hits


def tables(manifest, kind):
    """The dependency tables `kind` of a manifest, the per-target ones too."""
    found = [manifest.get(kind, {})]
    found += [target.get(kind, {}) for target in manifest.get("target", {}).values()]
    return found


def features(entry):
    return entry.get("features", []) if isinstance(entry, dict) else []


def manifest_faults(path, manifest):
    """What a crate's Cargo.toml has wrong for the barrier."""
    if path.startswith(HELPER):
        return []
    faults = []
    normal = [t for kind in ("dependencies", "build-dependencies") for t in tables(manifest, kind)]
    reaches = any(CARD & t.keys() or any("Direct3D12" in f or "Direct3D11" in f for f in features(t.get(w, {})))
                  for t in normal for w in ("windows", "windows-sys"))
    name = manifest.get("package", {}).get("name")
    if reaches or name in CARD:
        dev = [f for t in tables(manifest, "dev-dependencies") for f in features(t.get("enginehook-contract", {}))]
        if "test-card" not in dev:
            faults.append("can reach a device, and its tests have no barrier: add the dev-dependency "
                          'enginehook-contract = { workspace = true, features = ["test-card"] }')
    for table in normal:
        for dep, entry in table.items():
            if {"test-card", "test-vendor-ags"} & set(features(entry)):
                faults.append(f"{dep}: the test-only feature in a dependency of the product")
            if dep == "enginehook-test-card" and not (name == "enginehook-contract" and entry.get("optional")):
                faults.append("enginehook-test-card: only through enginehook-contract's feature `test-card`")
    for feature, turns_on in manifest.get("features", {}).items():
        if feature not in ("test-card", "test-vendor-ags") and any("test-card" in t or "test-vendor-ags" in t for t in turns_on):
            faults.append(f"feature `{feature}` turns on the test-only one")
    return faults


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--worktree", action="store_true", help="the files as they are, not the staged ones")
    ap.add_argument("--counts", action="store_true", help="print the lines per file and stop")
    args = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    found, bad = {}, 0
    for path, text in files(args.worktree, ["crates/*.rs", "apps/*.rs", "crates/*/Cargo.toml", "apps/*/Cargo.toml"]):
        if path.endswith(".toml"):
            for fault in manifest_faults(path, tomllib.loads(text)):
                print(f"{path}: [card-barrier] {fault}")
                bad += 1
        elif hits := scan(path, text):
            found[path] = hits
    if args.counts:
        for path, hits in found.items():
            print(f'    "{path}": {len(hits)},')
        return 0
    for path, hits in found.items():
        bad += len(hits)
        for number, kind, line in hits:
            print(f"{path}:{number}: [{kind}] {line[:140]}")
    if any(kind == "card-maker" for hits in found.values() for _, kind, _ in hits):
        print("\ncheck_card: a maker of cards is named outside gpu_build.rs. Ask a named fact of the card instead, "
              "a constant there whose name says what the card does or needs; code only one maker needs goes in a "
              "module of its own behind one call (docs/building.md).")
    if bad:
        print(f"\ncheck_card: {bad} fault(s). A test gets its device from enginehook_contract::test_card: "
              "warp(), or card() in a card_test! (docs/building.md, \"Tests\").")
        return 1
    print("check_card: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
