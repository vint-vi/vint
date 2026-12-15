"""Resolve observed slow compute waits to complete Vint keys. Prints one key per line."""
import argparse
import re
from collections import defaultdict
from pathlib import Path


def observations(path, threshold_us):
    """A long wait must overlap creation of that compute PSO for at least 90%."""
    waits, makes = defaultdict(list), defaultdict(list)
    with path.open("rb") as stream:
        if next(stream).strip() != b"end_us,duration_us,thread,event,id,detail,lost":
            raise ValueError(f"unrecognised trace in {path}")
        for row in stream:
            if not row.endswith(b"\n"):
                break
            end, duration, _, name, key, compute, lost = row.split(b",")
            if int(lost):
                raise ValueError(f"incomplete trace in {path}")
            if compute != b"1" or name not in (b"pipeline_wait", b"compile"):
                continue
            t, d = int(end), int(duration)
            if name == b"pipeline_wait" and d < threshold_us:
                continue
            if name == b"compile" and d * 10 < threshold_us * 9:
                continue
            (waits if name == b"pipeline_wait" else makes)[int(key)].append((t - d, t))
    for key, spans in waits.items():
        if key and any((min(b, y) - max(a, x)) * 10 >= (b - a) * 9
                       for a, b in spans for x, y in makes[key]):
            yield f"{key:016x}"


def resolve(history, prefixes):
    known = defaultdict(set)
    for line in history.splitlines():
        if re.fullmatch("[a-fA-F0-9]{32}", line):
            known[line[:16].lower()].add(line.lower())
    result = []
    for prefix in sorted(set(prefixes)):
        if len(known[prefix]) != 1:
            raise ValueError(f"missing or ambiguous prefix {prefix}")
        result.extend(known[prefix])
    if not 1 <= len(result) <= 1024:
        raise ValueError("expected 1 to 1024 complete keys")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("usage", type=Path, help="matching used-pipelines.txt after the captures")
    parser.add_argument("streams", type=Path, nargs="+", help="completed stream CSV files")
    parser.add_argument("--min-ms", type=int, default=250)
    parser.add_argument("--output", type=Path, help="create a new UTF-8 profile")
    args = parser.parse_args()
    if args.min_ms < 1:
        parser.error("positive --min-ms required")
    prefixes = {key for path in args.streams for key in observations(path, args.min_ms * 1000)}
    data = "\n".join(resolve(args.usage.read_text(), prefixes)) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8", newline="\n") as output:
            output.write(data)
    else:
        print(data, end="")
