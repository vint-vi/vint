"""Shared readers for private capture folders. Standard library only.

build_vint.py and play_profile.py ship as single files. Never import this there.
"""
import csv
import hashlib
import math
import re

ANSI = re.compile(r"\x1b\[[0-9;]*m")
STREAM_HEADER = b"end_us,duration_us,thread,event,id,detail,lost"


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def plain(lines):
    """The runner colours redirected logs too, even inside its key=value fields."""
    for line in lines:
        yield ANSI.sub("", line)


def log_lines(path):
    with path.open(encoding="utf-8-sig", errors="replace") as f:
        yield from plain(f)


def presents(folder):
    """The run's single frame CSV and its (unix_us, interval_us) rows."""
    path, = folder.glob("frames-*.csv")
    with path.open(newline="", encoding="utf-8") as f:
        return path, [(int(r["unix_us"]), int(r["interval_us"])) for r in csv.DictReader(f)]


def lap_window(folder, *, single=False):
    """Unix microseconds from the first lap start to the last lap end of a clean flight."""
    log = (folder / "tp-log.txt").read_text(encoding="utf-8", errors="replace")
    marks = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
    if (not marks or marks[0][1] != "start" or marks[-1][1] != "end" or "DEATH/RESPAWN" in log
            or single and [m[:2] for m in marks] != [("1", "start"), ("1", "end")]):
        raise ValueError("expected a completed, uninterrupted flight")
    return round(float(marks[0][2]) * 1e6), round(float(marks[-1][2]) * 1e6)


def stream_events(path):
    """Yield (end_us, duration_us, event, id, detail). The last three stay as bytes."""
    with path.open("rb") as f:
        if next(f, b"").strip() != STREAM_HEADER:
            raise ValueError(f"unexpected stream header in {path.name}")
        for line in f:
            if not line.endswith(b"\n"):
                break  # A partial final write. Callers check that the window is covered.
            end, duration, _, event, key, detail, lost = line.split(b",")
            if int(lost):
                raise ValueError(f"lost stream events in {path.name}")
            yield int(end), int(duration), event, key, detail


def nearest_rank(ordered, p):
    return ordered[math.ceil(p * len(ordered)) - 1]
