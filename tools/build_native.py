"""Build the optional EngineHook-based renderer with its own locked toolchain."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tomllib

NATIVE = Path(__file__).resolve().parents[1] / "native"


def build():
    env = os.environ.copy()
    # Both override the CPU flags in native/.cargo/config.toml.
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        env.pop(key, None)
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
    try:
        sys.exit(build())
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"Native build failed. Check the installed Rust toolchain and native/vendor. {error}")
