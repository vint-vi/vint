#!/usr/bin/env python3
"""Offline audit of committed ray reads in one prepared native P2 translation set.

Run on an idle, private cache copy. Select a set explicitly when old versions are
present. No title or graphics device is opened. DXC -dumpbin emits textual DXIL.
"""
import argparse
from collections import Counter, defaultdict, deque
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile


def require(ok, message):
    if not ok:
        raise ValueError(message)


def stages(index):
    """Last write to a stage wins, as in enginehook-cache/src/sets.rs."""
    # A structural check, separate from the cache's own checksum validation.
    data = index.read_bytes()
    require(data[:16] == b"EHPSET\0\0\x01" + bytes(7) and len(data) >= 40, "bad set header")
    require(int(index.stem, 16) == int.from_bytes(data[16:32], "little"), "wrong set id")
    pos = 40
    rows = {}
    while pos < len(data):
        size, = struct.unpack_from("<I", data, pos)
        pos += 12
        row = data[pos:pos + size]
        require(0 < len(row) == size, "partial set record")
        pos += size
        if row[0] == 2:
            continue
        require(row[0] == 1 and len(row) >= 38, "unknown set row")
        kind, blob, size = struct.unpack_from("<B16sI", row, 17)
        require(kind in (1, 3) and (kind == 1) == (size > 0), "unknown stage or refusal")
        rows[row[1:17].hex()] = (blob, size)
    return rows


def blobs(root):
    """Read only whole framed blobs, without opening the store for repair."""
    for pack in sorted((root / "blobs" / "packs").glob("*.pak")):
        with pack.open("rb") as file:
            while header := file.read(24):
                tag, size, name = struct.unpack("<4sI16s", header)
                require(tag == b"EHBL" and size <= 64 << 20, "invalid blob header")
                data = file.read(size)
                require(len(data) == size, "partial blob")
                yield name, data


def uses_rays(data):
    """The native DXIL writer sets SFI0 raytracing tier 1.1 for inline queries."""
    size, count = struct.unpack_from("<II", data, 24)
    require(data[:4] == b"DXBC" and size == len(data) and count <= 128, "invalid DXBC")
    parts = {}
    for pos in struct.unpack_from(f"<{count}I", data, 32):
        tag, size = struct.unpack_from("<4sI", data, pos)
        require(pos + 8 + size <= len(data) and tag not in parts, "invalid DXBC part")
        parts[tag] = pos + 8, size
    require(b"DXIL" in parts and parts.get(b"SFI0", (0, 0))[1] == 8, "missing DXIL or feature flags")
    flags, = struct.unpack_from("<Q", data, parts[b"SFI0"][0])
    return bool(flags & 0x100000)


# Opcodes from write/dxil/emit/rays.rs. Include RayT as a stricter invariant.
CANDIDATE = {186, 187, 191, 193, 199, 201, 202, 203, 204, 214}
PAYLOAD = {188, 189, 192, 194, 200, 207, 208, 209, 210, 215}
CALL = re.compile(r"@dx\.op\.rayQuery_\w+(?:\.\w+)?\(i32 (\d+), i32 (%[\w.]+)\b")
LABEL = re.compile(r"(?:; <label>:(\w+)|([\w.]+):)")


def blocks(lines):
    """Single-entry DXIL functions as printed by dxc -dumpbin."""
    cfg = {"%0": []}
    current = cfg["%0"]
    for number, line in lines:
        line = line.strip()
        label = LABEL.match(line)
        if label:
            name = "%" + (label[1] or label[2])
            if not current and len(cfg) == 1:
                cfg.clear()
            require(name not in cfg, "repeated block label")
            current = cfg[name] = []
            continue
        line = line.split(";", 1)[0].rstrip()
        if not line:
            continue
        if line.startswith(("switch ", "indirectbr ", "invoke ")):
            raise ValueError(f"unsupported control flow on line {number}")
        if "rayQuery_" in line:
            require(CALL.search(line), f"unrecognised ray operation on line {number}")
        current.append((number, line))
    return cfg


def analyse(cfg):
    """Forward must-analysis. Only facts true on every incoming edge survive.

    A status test does not establish a hit until its conditional branch. Keep
    status and comparison definitions live only up to the next query mutation.
    A phi for an optional scene can only be true along its non-false input.
    """
    entry = next(iter(cfg))
    incoming = {entry: {}}
    queued = deque([entry])
    reads, traces, unsafe = {}, set(), set()
    while queued:
        name = queued.popleft()
        facts = incoming[name].copy()
        block = cfg[name]
        require(block, f"empty block {name}")
        for number, line in block:
            out, sep, op = line.partition(" = ")
            if call := CALL.search(line):
                code, q = int(call[1]), call[2]
                if code == 179:
                    traces.add(number)
                if code in (179, 180, 181, 182, 183):
                    facts = {k: v for k, v in facts.items() if v != q}
                elif code == 184:
                    facts[("status", out)] = q
                elif code in PAYLOAD:
                    reads[number] = (code, q)
                    if ("hit", q) not in facts:
                        unsafe.add(number)
                elif code not in CANDIDATE:
                    raise ValueError(f"unknown ray opcode {code} on line {number}")
            elif sep and op.startswith("icmp "):
                match = re.fullmatch(r"icmp (eq|ne) i32 ([%\w.]+), ([%\w.]+)", op)
                if match:
                    how, a, b = match.groups()
                    if a == "0":
                        a, b = b, a
                    if b == "0" and (q := facts.get(("status", a))):
                        facts[(how == "ne", out)] = q

        number, end = block[-1]
        if end.startswith("ret ") or end == "unreachable":
            continue
        targets = re.findall(r"label (%[\w.]+)", end)
        cond = re.match(r"br i1 ([%\w.]+),", end)
        require(end.startswith("br ") and len(targets) == (2 if cond else 1),
                f"unknown terminator on line {number}")
        for i, target in enumerate(targets):
            sent = facts.copy()
            if cond and (q := facts.get((i == 0, cond[1]))):
                if q == "*":  # Only the constant false arm has reached this phi so far.
                    continue
                sent[("hit", q)] = q
            for _, line in cfg[target]:
                if " = phi i1 " not in line:
                    continue
                # Only a false fallback and one real test can carry this proof.
                out, expr = line.split(" = ", 1)
                values = re.findall(r"\[\s*([%\w.]+),\s*(%[\w.]+)\s*\]", expr)
                if len(values) == 2 and sum(v == "false" for v, _ in values) == 1:
                    value = next(v for v, pred in values if pred == name)
                    sent[(True, out)] = "*" if value == "false" else facts.get((True, value))
            if target in incoming:
                old = incoming[target]
                sent = {k: (v if old[k] == "*" else old[k]) for k, v in sent.items()
                        if k in old and (v == old[k] or v == "*" or old[k] == "*") and old[k] and v}
                if sent == old:
                    continue
            incoming[target] = sent
            queued.append(target)
    require(len(incoming) == len(cfg), "unreachable or unrecognised DXIL block")
    return dict(traces=len(traces), reads=len(reads), misses=[
        dict(line=n, opcode=reads[n][0], query=reads[n][1]) for n in sorted(unsafe)
    ])


def audit(text):
    lines = list(enumerate(text.splitlines(), 1))
    definitions = [i for i, (_, s) in enumerate(lines) if s.startswith("define ")]
    require(len(definitions) == 1, "expected one native entry point")
    first = definitions[0] + 1
    end = next(i for i in range(first, len(lines)) if lines[i][1].strip() == "}")
    return analyse(blocks(lines[first:end]))

def scan(root, index, dxc, all_stages=False):
    rows = stages(index)
    names = defaultdict(list)
    for key, (blob, size) in rows.items():
        if size:
            names[blob].append(key)
    require(names, "empty shader set")
    report = dict(set=index.stem, translated=sum(map(len, names.values())), refused=len(rows) - sum(map(len, names.values())),
                  blobs=len(names), disassembled=0, ray_shaders=[], unguarded=[])
    with tempfile.TemporaryDirectory(prefix="vint-ray-") as tmp:
        path = Path(tmp, "shader.dxil")
        for blob, data in blobs(root):
            if blob not in names:
                continue
            ids = names.pop(blob)
            require(all(rows[k][1] == len(data) for k in ids), f"wrong size for {ids[0]}")
            flagged = uses_rays(data)
            if not flagged and not all_stages:
                continue
            path.write_bytes(data)
            result = subprocess.run([dxc, "-dumpbin", str(path)], capture_output=True, check=True)
            text = result.stdout.decode("utf-8")
            require("define " in text, f"missing disassembly for {ids[0]}")
            report["disassembled"] += 1
            if not flagged and "rayQuery_" not in text:
                continue
            info = audit(text)
            row = dict(keys=ids, blob=blob.hex(), **info)
            report["ray_shaders"].append(row)
            if info["misses"]:
                report["unguarded"].extend(ids)
    require(not names, f"{len(names)} referenced blobs missing")
    require(any(s["traces"] for s in report["ray_shaders"]), "no inline ray queries found")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="private P2 directory containing sets and blobs")
    parser.add_argument("--set", help="32-digit stage set id, required for multiple sets")
    parser.add_argument("--dxc", required=True, type=Path, help="Windows SDK dxc.exe")
    parser.add_argument("--json", type=Path, help="new report file outside the checkout")
    parser.add_argument("--all-stages", action="store_true", help="also disassemble stages without the ray flag")
    args = parser.parse_args()
    sets = [p for p in (args.root / "sets").glob("*.index") if not args.set or args.set == p.stem]
    require(len(sets) == 1, "select exactly one translation set with --set")
    report = scan(args.root, sets[0], args.dxc.resolve(strict=True), args.all_stages)
    if args.json:
        with args.json.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
    bad = report["unguarded"]
    rays = report["ray_shaders"]
    counts = Counter(m["opcode"] for stage in rays for m in stage["misses"])
    print(f'{report["translated"]} translated stages, {report["refused"]} refusals, {report["blobs"]} unique DXIL blobs')
    print(f'{report["disassembled"]} disassembled, {len(rays)} with ray support, {sum(s["reads"] for s in rays)} committed reads')
    print(f"{len(bad)} stage keys with unguarded reads, counts by opcode {dict(counts)}")
    for k in bad:
        print(k)
    return int(bool(bad))


if __name__ == "__main__":
    raise SystemExit(main())
