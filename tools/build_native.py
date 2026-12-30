"""Build the optional EngineHook-based renderer with its own locked toolchain."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

NATIVE = Path(__file__).resolve().parents[1] / "native"


def build(for_package=False):
    env = os.environ.copy()
    # EngineHook stages and removes DLLs relative to OUT_DIR. A shared
    # Cargo target or build directory could change the ordinary VINT runtime.
    target = Path(env.get("VINT_NATIVE_TARGET_DIR") or NATIVE / "target").resolve()
    if target == (NATIVE.parent / "target").resolve() or (target / "release" / "vint.exe").exists():
        raise RuntimeError("Select a separate VINT_NATIVE_TARGET_DIR for the native runtime")
    env["CARGO_TARGET_DIR"] = env["CARGO_BUILD_BUILD_DIR"] = str(target)
    # Both override the CPU flags in native/.cargo/config.toml.
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        env.pop(key, None)
    if for_package:
        # Encoded rustflags replace the target defaults. Keep the exact native CPU
        # flags and the separate target while removing machine-specific paths.
        config = tomllib.loads((NATIVE / ".cargo/config.toml").read_text(encoding="utf-8"))
        flags = config["target"]["x86_64-pc-windows-msvc"]["rustflags"]
        mappings = [(target, "/build"), (NATIVE.parent, "/vint"), (Path.home(), "/builder")]
        flags.extend(f"--remap-path-prefix={old}={new}" for old, new in mappings)
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
        env["CARGO_PROFILE_RELEASE_DEBUG"] = "0"
    env["CARGO_NET_OFFLINE"] = "true"  # also checked by the SDK staging script
    channel = tomllib.loads((NATIVE / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
    if shutil.which("rustup"):
        # A standalone Cargo can precede the rustup proxies on Windows.
        cargo = subprocess.check_output(
            ["rustup", "which", "--toolchain", channel, "cargo"], cwd=NATIVE, env=env, text=True
        ).strip()
        env["PATH"] = str(Path(cargo).parent) + os.pathsep + env.get("PATH", "")
        env["RUSTUP_TOOLCHAIN"] = channel
        # Windows resolves an unqualified program using the parent's search path.
        env["RUSTC"] = str(Path(cargo).with_name("rustc" + Path(cargo).suffix))
    else:
        cargo = "cargo"
    compiler = subprocess.check_output([env.get("RUSTC", "rustc"), "--version"], cwd=NATIVE, env=env, text=True)
    if compiler.split()[1] != channel:
        raise RuntimeError(f"native requires Rust {channel}, found {compiler.strip()}")
    return subprocess.run(
        [cargo, "build", "--release", "--offline", "--locked", "--bin", "vint-native"],
        cwd=NATIVE, env=env
    ).returncode


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--for-package", action="store_true", help="Remap local paths and omit debug information")
    args = parser.parse_args()
    try:
        sys.exit(build(for_package=args.for_package))
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"Native build failed. Check the installed Rust toolchain and native/vendor. {error}")
