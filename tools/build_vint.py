"""Build the Windows runner used by the launcher, with CPU PGO by default.

The training image and LLVM data stay in the build cache. A local gameplay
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
# Share of a saved profile's counts that LLVM may discard before the build stops.
# Provisional until measured on a real build.
STALE_LIMIT = 0.05
UNPROFILED = "no profile data available for function "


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


def run_logged(cmd, env):
    """Show Cargo's messages as they arrive and return them. Cargo repeats those of cached crates."""
    log = []
    with subprocess.Popen(cmd, cwd=ROOT, env=env, stderr=subprocess.PIPE, text=True,
                          encoding="utf-8", errors="replace") as process:
        for line in process.stderr:
            log.append(line)
            if UNPROFILED not in line and line.strip():
                sys.stderr.write(line)
    if process.returncode:
        raise subprocess.CalledProcessError(process.returncode, cmd)
    return "".join(log)


def compile_runner(work, name, extra, args, runner=None):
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
    (runner or run)(command, env=env)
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


def virage_input(folder, fingerprint):
    # The trainer writes the profile and marker, VIrage writes runs/<id>/run.json.
    raw = folder/"virage.profraw"
    if not (folder/"virage.complete").is_file() or not raw.is_file() or not raw.stat().st_size:
        raise ValueError("VIrage ended before the trainer saved a profile")
    reports = list(folder.glob("runs/*/run.json"))
    if len(reports) != 1:
        raise ValueError("training needs one VIrage run per folder")
    run = json.loads(reports[0].read_text(encoding="utf-8"))
    if run["build"]["executable_sha256"] != fingerprint:
        raise ValueError("training track needs the exact instrumented runner built with --prepare")
    # Background load spoils a score, never the execution counts.
    states = [run["status"], *(p["status"] for p in run["passes"])]
    if run["track"]["name"] != "virage-reference" or len(states) < 2 or not set(states) <= {"complete", "contaminated"}:
        raise ValueError("training needs every pass of the full virage-reference track")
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
    if folders:
        kinds = {"virage" if (p/"runs").is_dir() else "indoor" for p in folders}
        if len(kinds) != 1:
            raise ValueError("train on VIrage tracks or indoor walks, not both")
        source = kinds.pop()
    else:
        source = next((s for s in ("virage", "indoor") if (cache/(s+".txt")).is_file()), "offline")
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
            inputs = [(virage_input if source == "virage" else walk_input)(p, key) for p in folders]
        else:
            raw = tmp/"offline.profraw"
            env = {k: v for k, v in os.environ.items() if not k.upper().startswith("VINT_")}
            run([exe, "--pgo-exercise"], cwd=tmp, env=dict(env, LLVM_PROFILE_FILE=str(raw)))
            inputs = [raw]
        merged = tmp/"merged.profdata"
        run([tool, "merge", *([] if source == "indoor" else ["--sparse"]), *inputs, "-o", merged])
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


def saved_profile(tool, path):
    # A merged profile from an earlier commit, named after its own digest.
    if not path.is_absolute() or "%" in str(path):
        raise ValueError("give the saved profile's full path, without percent signs")
    path = path.resolve()
    if ROOT in path.parents:
        raise ValueError("keep saved profiles outside the repository")
    if not path.is_file():
        raise ValueError("the saved profile is missing")
    if path.name != digest(path) + ".profdata":
        raise ValueError("the saved profile does not match the SHA-256 in its name")
    verify_profile(tool, path)
    return "saved", path


def crate_ids(names):
    found = {}
    for symbol, crate in re.findall(r"Cs([0-9A-Za-z]*)_\d+(vint(?:_[a-z]+)?)(?![a-z_])", " ".join(names)):
        found.setdefault(crate, set()).add(symbol)
    return found


def check_names(tool, profile, log):
    # Build settings such as CARGO_PROFILE_RELEASE_DEBUG change the crate ids in
    # function names. LLVM then ignores the whole profile without a warning.
    functions = output([tool, "show", "--all-functions", profile])
    recorded = crate_ids(re.findall(r"(?m)^  (\S+):$", functions))
    built = crate_ids(re.findall(UNPROFILED + r"(\S+)", log))
    if not recorded or any(not ids & built.get(crate, set()) for crate, ids in recorded.items()):
        raise ValueError("the saved profile's function names do not match this build. "
                         "Record and build with the same compiler and Cargo profile settings")


def check_stale(tool, profile, log):
    # LLVM drops the counts of functions whose control flow changed and reports
    # each one. It says nothing about functions that were renamed or removed.
    dropped = {}
    for name, count in re.findall(r"\(hash mismatch\) (\S+) Hash = \d+ up to (\d+) count discarded", log):
        dropped[name] = max(int(count), dropped.get(name, 0))
    if log.count("(hash mismatch)") and not dropped:
        raise ValueError("cannot read LLVM's reports of stale functions")
    total = re.search(r"(?m)^Total count: ([1-9]\d*)", output([tool, "show", "--detailed-summary", profile]))
    if not total:
        raise ValueError("cannot read the saved profile's total count")
    share = sum(dropped.values())/int(total[1])
    print(f"Saved profile: {len(dropped)} stale functions held {share:.2%} of its counts", flush=True)
    if share > STALE_LIMIT:
        raise ValueError("the saved profile is out of date. Record a new one or use the generated training")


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
    saved = getattr(args, "profile", None)
    if saved and (session or args.no_pgo or args.prepare or args.learn):
        raise ValueError("--profile replaces every other kind of training")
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
    elif saved:
        tool = profdata()
        source, profile = saved_profile(tool, saved)
        print(f"Using {source} CPU profile {profile.stem}", flush=True)
        log = []
        exe = compile_runner(work, "use", [f"-Cprofile-use={profile}",
                                           "-Cllvm-args=-pgo-warn-missing-function"], args,
                             lambda cmd, env: log.append(run_logged(cmd, env)))
        check_names(tool, profile, "".join(log))
        check_stale(tool, profile, "".join(log))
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
        if args.learn:
            print(f"Merged profile {profile}", flush=True)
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
    train.add_argument("--prepare", action="store_true", help="only build the training runner")
    train.add_argument("--learn", type=Path, nargs="+", help="remember these completed VIrage tracks or house_run.py training walks")
    train.add_argument("--profile", type=Path, help="use this merged <sha256>.profdata from an earlier commit")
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
