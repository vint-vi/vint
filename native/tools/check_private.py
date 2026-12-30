#!/usr/bin/env python3
"""Keep local and personal data out of commits.

Commits never contain local paths, machine ids or personal names.
This gate enforces it.

Modes:
  (default)          staged added lines and staged file names (pre-commit hook)
  --message FILE     the commit message (commit-msg hook)
  --paths F [F ...]  whole files from the work tree (manual check)
  --all              every tracked file in the work tree (manual check)

Two pattern sets:
  * GENERIC (below): shapes that are private on any machine: Windows/Linux
    user folders, SIDs, adapter LUID values, host names, LAN addresses,
    credentials in URLs, token shapes, personal e-mail addresses. Safe to commit: they contain no private value.
  * PRIVATE: the owner's literals (name, handle, private host, ...), one regex
    per line in `.git/info/private-patterns`. That file lives inside `.git`, so
    it can never be staged; it is never committed. Blank lines and lines
    starting with `#` are ignored. Missing file: warning, generic set only.

A line may opt out of the GENERIC set only with an explicit marker carrying a
reason on the same line:
    check_private: allow <reason>
The marker never exempts PRIVATE literals or blocked file names. Prefer a
placeholder (`<user>`, `<workspace>`, `%LOCALAPPDATA%`, `<luid>`).

Output names the file, line and category; matched text is masked, never echoed.
Exit 1 on any hit, 2 on a usage or git error.
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Placeholders and well-known shared folders that are not a user name.
_NOT_A_USER = r"(?!(?:Public|Default|Default User|All Users|<|%|\$|\{|\*|USERNAME\b|user\b|me\b))"

GENERIC = {
    "user-path": (
        r"(?i)(?:\b[A-Z]:|(?<![\w.])/[a-z](?=/)|/mnt/[a-z])(?:\\\\|\\|/)Users(?:\\\\|\\|/)"
        + _NOT_A_USER + r"[^\\/\s<>%$\"'`*]+"
    ),
    "home-path": r"(?<![\w.])/home/" + _NOT_A_USER + r"[a-z_][a-z0-9_.-]*",
    "sid": r"\bS-1-5-21-\d+-\d+-\d+",
    "luid-value": (
        r"(?i)\b(?:adapter_?)?luid\b[^\n]{0,40}?(?<![0-9a-f_])(?:0x)?"
        r"(?=[0-9a-f_]*\d)[0-9a-f]{4}_?[0-9a-f]{4}(?![0-9a-f])"
    ),
    "host-name": r"\b(?:DESKTOP|LAPTOP|WIN)-[A-Z0-9]{7,8}\b",
    "machine-id": r"(?i:\bMachineGuid\b|\bSQMClient\b)|\bXUID\b\s*[=:]\s*(?:0x)?[0-9A-Fa-f]{8,}",
    "private-ip": (
        r"(?<![\d.])(?:192\.168|10\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01]))"
        r"\.\d{1,3}\.\d{1,3}(?![\d.])"
    ),
    "cred-url": r"(?i)\b[a-z][a-z0-9+.-]*://[^/\s:@]+:[^@\s/]+@",
    "token": (
        r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|\bgithub_pat_\w{20,}"
        r"|\bglpat-[\w-]{20,}|\bsk-[A-Za-z0-9_-]{20,}"
        r"|\bAKIA[0-9A-Z]{16}\b|\bxox[abprs]-[\w-]{10,}"
        r"|(?i:\b[\w.-]*(?:token|secret|passw(?:or)?d|api[_-]?key|auth)[\w.-]*"
        r"[\"']?\s*[:=]\s*[\"']?(?:Bearer\s+|token\s+)?[0-9a-f]{32,})"
    ),
    "personal-email": (
        r"(?i)(?<![\w.%+/-])(?!(?:no-?reply|git)@)"
        r"[a-z0-9._%+-]+@(?!(?:[\w-]+\.)*(?:users\.noreply\.github\.com|example\.(?:com|org|net)"
        r"|[\w-]+\.invalid|[\w-]+\.test|localhost)\b)[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,}\b"
    ),
}

# File names that never belong in a commit (build/run artefacts, local secrets).
BLOCKED_NAME = re.compile(
    r"(?i)(?:^|/)__pycache__/|\.(?:pyc|pyo|log|dmp|mdmp|etl|i64|idb|id0|id1|nam|til)$"
    r"|(?:^|/)\.env(?:\.[^/]*)?$|(?:^|/)private-patterns$"
)

ALLOW = re.compile(r"check_private:\s*allow\s+\S")
SCISSORS = "# ------------------------ >8 ------------------------"


def compile_generic():
    return [(name, re.compile(rx)) for name, rx in GENERIC.items()]


def git(*args):
    res = subprocess.run(["git", "-c", "core.quotepath=false", *args], cwd=ROOT,
                         capture_output=True, text=True, encoding="utf-8", errors="replace")
    if res.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {res.stderr.strip()}")
    return res.stdout


def private_file():
    try:
        p = Path(git("rev-parse", "--git-path", "info/private-patterns").strip())
    except RuntimeError:
        return None
    return (p if p.is_absolute() else ROOT / p).resolve()


def load_private(path):
    """Owner literals, one regex per line. Returns (patterns, errors)."""
    pats, errors = [], []
    if path is None or not path.exists():
        return None, errors
    for n, raw in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        try:
            pats.append((f"private-pattern#{n}", re.compile(line)))
        except re.error as e:
            errors.append(f"{path.name}:{n}: invalid regex ({e})")
    return pats, errors


class Checker:
    def __init__(self, private=()):
        self.generic = compile_generic()
        self.private = list(private)

    def scan_line(self, line):
        """List of (category, span) hits on one line."""
        hits = []
        if not ALLOW.search(line):
            for name, rx in self.generic:
                for m in rx.finditer(line):
                    hits.append((name, m.span()))
        for name, rx in self.private:
            for m in rx.finditer(line):
                if m.end() > m.start():
                    hits.append((name, m.span()))
        return hits

    def scan_name(self, path):
        hits = []
        if BLOCKED_NAME.search(path):
            hits.append(("blocked-file", (0, 0)))
        for name, rx in self.generic + self.private:
            for m in rx.finditer(path):
                hits.append((name, m.span()))
        return hits


def mask(line, spans, width=120):
    out, last = [], 0
    for a, b in sorted(s for s in spans if s[1] > s[0]):
        if a < last:
            a = last
        if b <= a:
            continue
        out.append(line[last:a])
        out.append("<masked>")
        last = b
    out.append(line[last:])
    text = "".join(out).strip()
    return text if len(text) <= width else text[: width - 3] + "..."


# Changed by VINT on 2026-12-30 to limit staged checks to this workspace.
def staged_added_lines():
    path, number = None, 0
    diff = git("diff", "--cached", "--relative", "--unified=0", "--no-color", "--no-ext-diff", "--text")
    for raw in diff.splitlines():
        if raw.startswith("+++ "):
            path = raw[6:] if raw.startswith("+++ b/") else None
        elif raw.startswith("@@"):
            m = re.search(r"\+(\d+)", raw)
            number = int(m.group(1)) if m else 0
        elif raw.startswith("+") and path is not None:
            yield path, number, raw[1:]
            number += 1


def staged_names():
    out = git("diff", "--cached", "--relative", "--name-only", "--diff-filter=ACMR", "-z")
    return [p for p in out.split("\0") if p]


def message_lines(text):
    for n, line in enumerate(text.splitlines(), 1):
        if line.startswith(SCISSORS):
            break
        if line.startswith("#"):
            continue
        yield n, line


def file_lines(path):
    try:
        data = path.read_bytes()
    except OSError:
        return
    if b"\0" in data[:8192]:
        return
    for n, line in enumerate(data.decode("utf-8", errors="replace").splitlines(), 1):
        yield n, line


def run(checker, args):
    findings = []  # (where, category, excerpt)

    def line_hits(where, line):
        hits = checker.scan_line(line)
        if hits:
            cats = sorted({c for c, _ in hits})
            findings.append((where, ",".join(cats), mask(line, [s for _, s in hits])))

    def name_hits(path):
        hits = checker.scan_name(path)
        if hits:
            cats = sorted({c for c, _ in hits})
            findings.append((path, ",".join(cats), "(file name) " + mask(path, [s for _, s in hits])))

    if args.message:
        text = Path(args.message).read_text(encoding="utf-8", errors="replace")
        for n, line in message_lines(text):
            line_hits(f"commit-message:{n}", line)
    elif args.paths or args.all:
        files = args.paths or [p for p in git("ls-files", "-z").split("\0") if p]
        for rel in files:
            rel = rel.replace("\\", "/")
            name_hits(rel)
            for n, line in file_lines(ROOT / rel):
                line_hits(f"{rel}:{n}", line)
    else:
        for rel in staged_names():
            name_hits(rel)
        for rel, n, line in staged_added_lines():
            line_hits(f"{rel}:{n}", line)
    return findings


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--message", metavar="FILE", help="check a commit message file")
    mode.add_argument("--paths", nargs="+", metavar="FILE", help="check whole files")
    mode.add_argument("--all", action="store_true", help="check every tracked file")
    ap.add_argument("--patterns", metavar="FILE",
                    help="private-pattern file (default: .git/info/private-patterns)")
    args = ap.parse_args(argv)

    pfile = Path(args.patterns) if args.patterns else private_file()
    private, errors = load_private(pfile)
    for e in errors:
        print(f"check_private: {e}", file=sys.stderr)
    if errors:
        return 2
    if private is None:
        print("check_private: warning: no .git/info/private-patterns; generic patterns only",
              file=sys.stderr)
        private = []

    try:
        findings = run(Checker(private), args)
    except (RuntimeError, OSError) as e:
        print(f"check_private: {e}", file=sys.stderr)
        return 2

    if findings:
        print(f"check_private: {len(findings)} private-data hit(s); replace with a placeholder "
              f"(<user>, <workspace>, %LOCALAPPDATA%, <luid>) or remove:")
        for where, cats, excerpt in findings:
            print(f"  {where}: {cats}: {excerpt}")
        print("Opt-out (generic patterns only): `check_private: allow <reason>` on the same line.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
