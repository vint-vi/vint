"""Generate or verify the engineering article index. Python 3.10+, standard library."""
import argparse
from functools import cache
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs/engineering"
INDEX = DOCS / "index.json"


@cache
def lines(path):
    return path.read_text(encoding="utf-8-sig").splitlines()


def article(path):
    text = path.read_text(encoding="utf-8")
    _, header, body = text.split("---\n", 2)
    meta = {}
    for field in header.strip().splitlines():
        key, value = field.split(":", 1)
        meta[key] = json.loads(value)
    if (meta["id"] != path.stem or not body.lstrip().startswith("# " + meta["title"] + "\n")
            or not re.fullmatch("[a-f0-9]{40}(?:[a-f0-9]{24})?", meta["revision"])
            or meta["kind"] not in {"source", "runbook", "observation", "plan"}
            or not all(isinstance(meta[k], list) and meta[k] for k in ("tags", "symbols"))):
        raise ValueError(f"Bad article metadata in {path}")
    meta["path"] = path.relative_to(ROOT).as_posix()
    meta["sections"] = re.findall(r"^## (.+)$", body, re.M)
    meta["switches"] = sorted(set(re.findall(r"\bVINT_[A-Z0-9_]+", body)))
    meta["related"] = []
    meta["sources"] = {}
    for link in re.findall(r"\]\(([^)]+)\)", body):
        if link.startswith("https://"):
            # Keep public references searchable. This offline check validates
            # only the source snippets and cross-links inside the repository.
            refs = meta.setdefault("references", [])
            if link not in refs:
                refs.append(link)
            continue
        name, _, anchor = link.partition("#")
        target = (path.parent / name).resolve()
        relative = target.relative_to(ROOT).as_posix()
        if not target.is_file():
            raise ValueError(f"{path.name} has a broken link to {link}")
        if target.parent == DOCS and target.suffix == ".md":
            if target.stem not in meta["related"]:
                meta["related"].append(target.stem)
            continue
        # Store the text at the referenced line to catch line drift on update.
        snippet = ""
        if anchor:
            if not re.fullmatch(r"L[1-9]\d*", anchor):
                raise ValueError(f"Invalid source line in {link}")
            number = int(anchor[1:])
            if number > len(lines(target)):
                raise ValueError(f"{path.name} links past the end of {relative}#{anchor}")
            snippet = lines(target)[number - 1].strip()
        meta["sources"][relative + ("#" + anchor if anchor else "")] = snippet
    return meta


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check without writing")
    args = parser.parse_args()
    articles = [article(p) for p in sorted(DOCS.glob("*.md")) if p.name != "README.md"]
    contents = (DOCS / "README.md").read_text(encoding="utf-8")
    for item in articles:
        if f"]({item['id']}.md)" not in contents:
            parser.error(f"Missing README link for {item['id']}")
    result = json.dumps({"schema": 1, "articles": articles}, ensure_ascii=False, indent=2) + "\n"
    if args.check:
        if not INDEX.exists() or INDEX.read_text(encoding="utf-8") != result:
            parser.error("Stale index or shifted source anchors. Review links and run python tools/kb.py")
    else:
        INDEX.write_text(result, encoding="utf-8", newline="\n")
    print(f"{len(articles)} articles, {sum(len(a['sources']) for a in articles)} source references")


if __name__ == "__main__":
    main()
