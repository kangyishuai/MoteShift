"""Use the same trusted project toolchain for checks and measurements."""

from __future__ import annotations

import os
from pathlib import Path


def workspace_environment(root: Path) -> dict[str, str]:
    env = dict(os.environ)
    local = root / "local" / "tools"
    # This machine may use an isolated rustup installation. CI only trusts its runner.
    if not env.get("CI") and (local / "rustup" / "toolchains").is_dir():
        env.update(CARGO_HOME=str(local / "cargo"), RUSTUP_HOME=str(local / "rustup"))
        bin_dir = str(local / "cargo" / "bin")
        if env["PATH"].split(os.pathsep, 1)[0] != bin_dir:
            env["PATH"] = os.pathsep.join([bin_dir, env["PATH"]])
    return env
