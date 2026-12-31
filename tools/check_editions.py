"""Run the offline edition queries in fresh processes for one Windows release job."""
import argparse
import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
HOSTS = {"regular": (ROOT, "vint-hle"), "native": (ROOT / "native", "enginehook-hle")}
TEST = "modules::xstore::tests::durable_queries_follow_the_edition_setting_for_only_the_two_supported_packs"


def check(host):
    workspace, package = HOSTS[host]
    command = ["cargo", "test", "--locked", "--offline", "-p", package, "--lib", "--", "--exact", TEST]
    for selection in (None, "ultimate", "vintage", "0", "1"):
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith("VINT_")}
        if selection is not None:
            env["VINT_OWNED_ADDONS"] = selection
        label = f"{package} with VINT_OWNED_ADDONS={selection or '<unset>'}"
        print(label, flush=True)
        result = subprocess.run(command, cwd=workspace, env=env, text=True, stdout=subprocess.PIPE)
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        # A stale exact test filter is a successful Cargo invocation with zero tests.
        if "test result: ok. 1 passed;" not in result.stdout:
            raise SystemExit(f"Missing or skipped edition check for {label}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=HOSTS)
    check(parser.parse_args().host)
