"""Select hot shader IDs for one additive pass from two offline audits."""
import argparse
from collections import Counter
import csv
import json
import math
from pathlib import Path
import re
import sys

SHADER = r"[0-9a-f]{16}"
COMPUTE = re.compile(rf"compute ({SHADER})")
DRAW = re.compile(rf"draws: (mesh|vertex) ({SHADER})(?: \+ pixel ({SHADER}))?")
# The global translation mask can enable these per-program passes.
# JOIN_EDGES is local-only. TABLE_WORDS and TABLE_SHIFTS change the binding layout.
PASSES = 262144 | 524288 | 2097152 | 8388608 | 33554432 | 67108864 | 134217728 | 268435456 | 536870912
TABLE_PASSES = (1048576, 16777216)


def audit(path):
    result = {}
    with path.open(encoding="utf-8", newline="") as f:
        rows = csv.DictReader(f, delimiter="\t")
        if rows.fieldnames != "shader stage bytes dxil bindings status".split():
            raise ValueError("unexpected shader audit columns")
        for row in rows:
            key = row["shader"]
            if not re.fullmatch(SHADER, key) or key in result or None in row or None in row.values():
                raise ValueError(f"invalid or duplicate shader on row {rows.line_num}")
            status = row["status"]
            if status in ("valid", "invalid"):
                if (row["stage"] not in ("Cs", "Vs", "Ms", "Ps") or int(row["bytes"]) <= 0
                        or not all(re.fullmatch("[0-9a-f]{64}", row[k]) for k in ("dxil", "bindings"))):
                    raise ValueError(f"incomplete shader {key}")
            elif status not in ("unsupported", "decode-error"):
                raise ValueError(f"unknown shader status for {key}")
            result[key] = row
    if not result:
        raise ValueError("empty shader audit")
    return result


def stages(label):
    if m := COMPUTE.fullmatch(label):
        return [(m[1], "Cs")]
    if m := DRAW.fullmatch(label):
        items = [(m[2], "Ms" if m[1] == "mesh" else "Vs")]
        if m[3]:
            items.append((m[3], "Ps"))
        return items
    return []


def rank(before, after, programs, replaced, count, *, tables=False):
    if before.keys() != after.keys():
        raise ValueError("audits do not cover the same input IDs")
    if count <= 0:
        raise ValueError("choose a positive shader count")
    eligible = set()
    for key, old in before.items():
        new = after[key]
        if old["status"] == "valid" and new["status"] != "valid":
            raise ValueError(f"existing validation pass lost on {key}")
        changed_layout = old["bindings"] != new["bindings"]
        if tables and old != new and (old["stage"] != "Cs" or new["stage"] != "Cs"):
            raise ValueError("a table-only trial cannot change other stages")
        if (key not in replaced and old["status"] == "valid" and old["stage"] == new["stage"]
                and changed_layout == tables and old["dxil"] != new["dxil"]):
            eligible.add(key)
    costs = Counter()
    groups = []
    for label, ms in programs.items():
        if not math.isfinite(ms) or ms < 0:
            raise ValueError("invalid graphics duration")
        if ms == 0:
            continue
        candidates = {key for key, stage in stages(label)
                      if key in eligible and before[key]["stage"] == stage}
        for key in candidates:
            costs[key] += ms
        if candidates:
            groups.append((candidates, ms))
    chosen = sorted(costs, key=lambda k: (-costs[k], k))[:count]
    if not chosen:
        raise ValueError("no eligible changed and validated programs in this profile")
    # A mesh and its pixel consumer share a draw time. Count it once,
    # even when both were selected. This is coverage, not time saved.
    ids = set(chosen)
    return chosen, sum(ms for keys, ms in groups if ids & keys)


def selection(chosen, mask, *, tables=False):
    if tables:
        if mask not in TABLE_PASSES:
            raise ValueError("choose just one compute table pass")
    elif mask <= 0 or mask & ~PASSES:
        raise ValueError("select only additive passes that preserve bindings")
    value = ",".join(f"{k}={mask}" for k in chosen)
    if len(value) > 32760:
        raise ValueError("reduce --count to fit a Windows environment variable")
    return value


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("before", type=Path)
    p.add_argument("after", type=Path)
    p.add_argument("profile", type=Path, help="JSON from gpu_profile.py")
    p.add_argument("--extra", required=True, type=lambda n: int(n, 0),
                   help="bits added to VINT_SHADER_OPT in the second audit")
    p.add_argument("--count", type=int, default=100)
    p.add_argument("--tables", action="store_true",
                   help="select only changed compute bindings for 1048576 or 16777216")
    p.add_argument("--replacements", type=Path, help="active local shader-replace folder")
    args = p.parse_args()
    try:
        data = json.loads(args.profile.read_text(encoding="utf-8-sig"))
        graphics = data["queues"]["0"]
        if graphics["missing_sends"] or graphics["starts_before_send_50us"]:
            raise ValueError("incomplete or misaligned GPU trace")
        replaced = set()
        if args.tables and not args.replacements:
            raise ValueError("supply the active --replacements folder for a table trial")
        if args.replacements:
            if not args.replacements.is_dir():
                raise ValueError("cannot find shader-replace folder")
            replaced = {f.name.split(".")[0].lower() for f in args.replacements.glob("*.dxil")}
        before = audit(args.before)
        chosen, ms = rank(before, audit(args.after), graphics["programs_ms"], replaced, args.count,
                          tables=args.tables)
        spec = selection(chosen, args.extra, tables=args.tables)
    except (ValueError, KeyError, TypeError, OSError) as e:
        p.error(str(e))
    print(f"{len(chosen)} shaders covering groups totaling {ms:.3f} ms/frame", file=sys.stderr)
    print(spec)


if __name__ == "__main__":
    main()
