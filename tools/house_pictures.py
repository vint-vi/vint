"""Make a private, offline comparison of two untimed indoor picture runs."""
import argparse
import json
import re
import struct
from pathlib import Path
from urllib.parse import quote

from house_run import ROOT, check_path, require


def read(folder):
    check_path(folder)
    manifest = json.loads((folder/"manifest.json").read_text(encoding="utf-8"))
    require(manifest["mode"] == "pictures" and manifest.get("seed_sha256")
            and (folder/"verified").read_text() == "source and seed unchanged",
            "need a verified pictures run")
    records = json.loads((folder/"pictures.json").read_text())
    require(len(records) == 34, "incomplete series")
    scenes = [records[0]["scene"]]*10 + ["room"]*10 + ["pan"]*6 + ["recovery"]*8
    require(scenes[0] in ("sofa", "deck", "living"), "unknown spawn")
    result = []
    previous = -1
    for scene, shot in zip(scenes, records):
        name = shot["file"]
        require(re.fullmatch(r"walk-[0-9]+\.png", name) and shot["scene"] == scene
                and int(name[5:-4]) == shot["frame"] > previous, "unexpected picture or order")
        previous = shot["frame"]
        path = folder/name
        check_path(path)
        with path.open("rb") as f:
            require(f.read(8) == b"\x89PNG\r\n\x1a\n", "missing PNG")
            f.seek(16)
            require(struct.unpack(">II", f.read(8)) == (3840, 2160), "expected a 4K capture")
            f.seek(-8, 2)
            require(f.read(4) == b"IEND", "unfinished PNG")
        result.append(dict(scene=scene, frame=previous, url=quote(folder.name)+"/"+name))
    return manifest, result


def compare(a, b):
    for key in ("sha256", "history", "game", "seed_sha256", "fps_cap"):
        require(a[key] == b[key], "different "+key)
    require(a["game"]["upscaler_mode"] == "native" and a["fps_cap"] == 60,
            "expected 4K Native AA with the walk cap")
    skip = {"VINT_INPUT_LIVE", "VINT_DRIVE_DIR", "VINT_DRIVE_DONE", "VINT_DATA_DIR"}
    changes = {"VINT_HUSTLER_GI", "VINT_HUSTLER_REFLECTIONS"}
    for k in (a["env"].keys() | b["env"].keys()) - skip:
        x, y = a["env"].get(k), b["env"].get(k)
        if k in changes:
            require(x in (None, "0") and y == "1", "expected stability off then on")
        else:
            require(x == y, "unmatched "+k)
    require(changes <= b["env"].keys() and a["env"]["VINT_FRAME_GENERATION"] == "off",
            "expected both stability switches and no frame generation")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("control", type=Path)
    p.add_argument("trial", type=Path)
    p.add_argument("output", type=Path)
    args = p.parse_args()
    root = args.output.parent.resolve()
    require(root == args.control.parent.resolve() == args.trial.parent.resolve()
            and root != ROOT and not root.is_relative_to(ROOT)
            and args.output.suffix == ".html", "use sibling captures and a private HTML output")
    a, left = read(args.control)
    b, right = read(args.trial)
    compare(a, b)
    require(left[0]["scene"] == right[0]["scene"], "different spawns")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    with args.output.open("x", encoding="utf-8") as f:
        f.write(template.replace("/*CAPTURES*/null", json.dumps([left, right])))
    print("Verified 34 pairs. Open", args.output)


if __name__ == "__main__":
    main()
