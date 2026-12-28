"""Build the Windows runner used by the launcher, with CPU PGO by default.

The training image and LLVM data stay in the build cache. A local indoor
profile is usable only with the exact instrumented executable that wrote it.
Otherwise train on generated VINT workloads without loading a title.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

# Keep this file self-contained. The launcher runs a packaged copy with python -I.
ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"


def run(cmd, **kwargs):
    return subprocess.run(cmd, cwd=kwargs.pop("cwd", ROOT), check=True, **kwargs)


def output(cmd, **kwargs):
    return run(cmd, stdout=subprocess.PIPE, text=True, encoding="utf-8", **kwargs).stdout.strip()


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def profdata():
    info = output(["rustc", "-vV"])
    version = re.search(r"(?m)^release: ([\d.]+)", info)[1]
    llvm = re.search(r"(?m)^LLVM version: ([\d.]+)", info)[1]
    binary = Path("lib/rustlib")/TARGET/"bin/llvm-profdata.exe"
    if os.environ.get("VINT_PROFDATA"):
        choices = [Path(os.environ["VINT_PROFDATA"])]
    else:
        # A standalone rustc may precede rustup on PATH.
        rustup = Path(os.environ.get("RUSTUP_HOME", Path.home()/".rustup"))
        choices = [Path(output(["rustc", "--print", "sysroot"]))/binary,
                   rustup/"toolchains"/f"{version}-{TARGET}"/binary]
    for tool in choices:
        if tool.is_file() and re.search(r"LLVM version " + re.escape(llvm) + r"(?:\D|$)",
                                        output([tool, "--version"])):
            return tool.resolve()
    raise ValueError(f"need LLVM {llvm} llvm-profdata.exe. Install llvm-tools-preview "
                     "for the pinned Rust toolchain or set VINT_PROFDATA")


def flags(env, native):
    # Keep existing flags including CI's path remapping. The encoded form
    # preserves whitespace inside the absolute path to the LLVM profile.
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        result = [x for x in env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f") if x]
    else:
        result = env.get("RUSTFLAGS", "").split()
    if any(re.match(r"^(?:-C)?profile-(?:sample-use|generate|use)(?:=|$)", f) or
           "vint_pgo_train" in f for f in result):
        raise ValueError("remove inherited PGO flags before building the runner")
    if native:
        result.append("-Ctarget-cpu=native")
    return result


def compile_runner(work, name, extra, args):
    env = os.environ.copy()
    opts = flags(env, args.native) + extra
    env.pop("RUSTFLAGS", None)
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(opts)
    if args.thin:
        env["CARGO_PROFILE_RELEASE_LTO"] = "thin"
    command = ["cargo", "build", "--locked", "--release", "-p", "vint",
               "--target", TARGET, "--target-dir", work/name]
    if args.bench:
        command.extend(["--features", "bench"])
    run(command, env=env)
    return work/name/TARGET/"release/vint.exe"


def walk_input(folder, fingerprint):
    manifest = json.loads((folder/"manifest.json").read_text(encoding="utf-8"))
    if manifest.get("mode") != "train" or manifest.get("sha256") != fingerprint:
        raise ValueError("training walk needs the exact instrumented runner built with --prepare")
    if not (folder/"verified").is_file() or not (folder/"walk.json").is_file():
        raise ValueError("incomplete or unverified indoor walk")
    raw = folder/"walk.profraw"
    if not raw.stat().st_size:
        raise ValueError("empty walk profile")
    return raw


def verify_profile(tool, path):
    report = output([tool, "show", path])
    if "Instrumentation level: IR" not in report or not re.search(
            r"(?m)^Maximum function count: [1-9]\d*", report):
        raise ValueError("LLVM did not find usable instrumentation counts")


def training_profile(work, tool, exe, folders):
    key = digest(exe)
    cache = work/"profiles"/key
    cache.mkdir(parents=True, exist_ok=True)
    source = "indoor" if folders or (cache/"indoor.txt").is_file() else "offline"
    selected = cache/(source+".txt")
    if not folders and selected.is_file():
        saved = selected.read_text(encoding="ascii").strip()
        if not re.fullmatch("[0-9a-f]{64}", saved):
            raise ValueError(f"invalid {source} profile reference")
        profile = cache/(saved+".profdata")
        if digest(profile) != saved:
            raise ValueError(f"{source} profile changed")
        verify_profile(tool, profile)
        return source, profile

    # Never wildcard-merge the process exit files from setup or shutdown.
    # Sparse profiles leave unexercised functions unclassified.
    with tempfile.TemporaryDirectory(dir=cache) as tmp:
        tmp = Path(tmp)
        if folders:
            inputs = [walk_input(p, key) for p in folders]
        else:
            raw = tmp/"offline.profraw"
            env = {k: v for k, v in os.environ.items() if not k.upper().startswith("VINT_")}
            run([exe, "--pgo-exercise"], cwd=tmp, env=dict(env, LLVM_PROFILE_FILE=str(raw)))
            inputs = [raw]
        merged = tmp/"merged.profdata"
        run([tool, "merge", *([] if folders else ["--sparse"]), *inputs, "-o", merged])
        verify_profile(tool, merged)
        # A changed profile must change rustc's arguments so Cargo rebuilds.
        sha = digest(merged)
        profile = cache/(sha+".profdata")
        if not profile.exists():
            merged.replace(profile)
        if digest(profile) != sha:
            raise ValueError("profile cache mismatch")
        (tmp/"select").write_text(sha, encoding="ascii")
        (tmp/"select").replace(selected)
    return source, profile


def personal_profile(tool, trainer, session):
    # Require both an explicit stop in the trainer and the matching build.
    # LLVM writes on exit even when the player never started recording.
    marker = session/"capture.complete"
    raw = session/"personal.profraw"
    if not marker.is_file() or not re.fullmatch(r"[1-9]\d*", marker.read_text().strip()):
        raise ValueError("no completed capture: press Shift+F9 to start and again to stop before exiting")
    key = (session/"trainer.sha256").read_text().strip()
    if digest(trainer) != key or digest(session/"bin/vint.exe") != key:
        raise ValueError("the training build changed, start a new recording")
    if not raw.is_file() or not raw.stat().st_size:
        raise ValueError("missing LLVM recording")
    merged = session/"personal.profdata"
    run([tool, "merge", raw, "-o", merged])
    verify_profile(tool, merged)
    profile = session/(digest(merged)+".profdata")
    merged.replace(profile)
    return "personal", profile


def publish(exe, folder):
    folder.mkdir(parents=True, exist_ok=True)
    # Never edit through Cargo's hard links or install the training image.
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        for source in (exe.with_suffix(".pdb"), exe):
            if source != exe and not source.is_file():
                continue
            dest = folder/source.name
            if dest.is_file() and digest(dest) == digest(source):
                continue
            temp = Path(tmp)/source.name
            shutil.copyfile(source, temp)
            temp.replace(dest)


def build(args):
    work = args.cache.absolute()
    if any(mark in str(work) for mark in ("%", "\x1f")):
        raise ValueError("choose a build cache without LLVM filename templates or flag separators")
    run(["cargo", "run", "--quiet", "--locked", "-p", "vint-core", "--example", "walk_build",
         "--", "guard", work, work/"profiles", work/"discard", work/"train", work/"use", work/"plain"])
    session = getattr(args, "session", None)
    if session:
        session = session.absolute()
        if args.no_pgo or args.learn or args.bench or "%" in str(session):
            raise ValueError("personal training needs a dedicated normal release session")
        run(["cargo", "run", "--quiet", "--locked", "-p", "vint-core", "--example",
             "walk_build", "--", "guard", session, session/"bin", session/"result"])
        args.output = session/"result"
    if args.no_pgo:
        if args.prepare or args.learn:
            raise ValueError("--no-pgo cannot train or use profiles")
        exe = compile_runner(work, "plain", [], args)
    else:
        tool = profdata()
        discard = work/"discard"
        discard.mkdir(parents=True, exist_ok=True)
        if session and not args.prepare:
            # A shader-output timestamp can trigger a second link. Reuse the
            # exact image checked against the recording, never relink it.
            trainer = work/"train"/TARGET/"release/vint.exe"
        else:
            trainer = compile_runner(work, "train", ["--cfg=vint_pgo_train",
                                                    f"-Cprofile-generate={discard}"], args)
        if args.prepare:
            if session:
                (session/"bin").mkdir()
                shutil.copyfile(trainer, session/"bin/vint.exe")
                (session/"trainer.sha256").write_text(digest(trainer), encoding="ascii")
            print(f"Training runner {trainer}\nSHA-256 {digest(trainer)}")
            return
        source, profile = (personal_profile(tool, trainer, session) if session
                           else training_profile(work, tool, trainer, args.learn))
        print(f"Using {source} CPU profile {profile.stem}", flush=True)
        exe = compile_runner(work, "use", [f"-Cprofile-use={profile}"], args)
    version = output([exe, "--version"])
    if not version.endswith("(standard)" if args.no_pgo else "(PGO)"):
        raise ValueError("unexpected runner profile mode")
    publish(exe, args.output)
    print(f"{version} {args.output/'vint.exe'}\nSHA-256 {digest(exe)}")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    base = Path(os.environ.get("LOCALAPPDATA", tempfile.gettempdir()))
    checkout = hashlib.sha256(str(ROOT).lower().encode()).hexdigest()[:12]
    p.add_argument("--cache", type=Path, default=base/"vint"/"build"/checkout)
    p.add_argument("--output", type=Path, default=ROOT/"target/release")
    p.add_argument("--no-pgo", action="store_true", help="build an ordinary release for comparison")
    p.add_argument("--session", type=Path, help="private launcher capture directory, use --prepare first")
    train = p.add_mutually_exclusive_group()
    train.add_argument("--prepare", action="store_true", help="only build the indoor training runner")
    train.add_argument("--learn", type=Path, nargs="+", help="remember these completed house_run.py training walks")
    p.add_argument("--bench", action="store_true", help="include benchmark counters for local comparisons")
    p.add_argument("--native", action="store_true", help="target this CPU only (never distribute)")
    p.add_argument("--thin", action="store_true", help="measure ThinLTO instead of full LTO")
    args = p.parse_args()
    try:
        build(args)
    except (ValueError, OSError, subprocess.CalledProcessError) as e:
        print(f"Runner build failed: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
