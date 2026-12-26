"""Parse both embedded classic scripts, without executing any UI code."""

from __future__ import annotations

import json
from pathlib import Path
import re
import stat
import subprocess

# Compile in the same script scope as the desktop, without the CommonJS wrapper
# that would allow e.g. top-level return. Do not echo the source or stack trace.
COMPILE = r"""
const {Script} = require("node:vm");
const [main, suffix] = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
function verify(name, source) {
    try {
        new Script(source, {filename: "desktop.js"});
    } catch (error) {
        if (!(error instanceof SyntaxError)) process.exit(2);
        const match = /^desktop\.js:([1-9][0-9]*)\r?\n/.exec(error.stack);
        process.stdout.write(name + ":" + (match ? match[1] : "?"));
        return false;
    }
    return true;
}
if (verify("normal", main) && verify("selftest", main + suffix)) process.stdout.write("ok");
"""

# Reject changes to the supported embedding syntax rather than guessing separators
# or maintaining another list of files. The Rust test checks both final documents.
SCRIPT = re.compile(r"^const SCRIPT: &str = concat!\(\n(.*?)^\);$", re.M | re.S)
INCLUDE = re.compile(r'include_str!\("\.\./ui/([a-z][a-z0-9-]*\.js)"\)')
SUFFIX = r'''let self_test = if testing {
        concat!("\n", include_str!("../ui/selftest.js"))
    } else {
        ""
    };
    Ok([head, CSS, middle, SCRIPT, self_test, tail].concat())'''


def read(root: Path, name: str) -> str:
    path = root
    for part in Path(name).parts:
        path /= part
        if (path.is_symlink() or not path.exists() or
                getattr(path.lstat(), "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            raise ValueError(f"Unsafe or missing desktop source: {name}")
    if not path.is_file():
        raise ValueError(f"Expected a file: {name}")
    return path.read_text(encoding="utf-8")


def scripts(root: Path) -> tuple[str, str, list[tuple[int, int, str]]]:
    desktop = read(root, "apps/desktop/src/desktop.rs")
    blocks = SCRIPT.findall(desktop)
    if len(blocks) != 1 or desktop.count(SUFFIX) != 1:
        raise ValueError("Check the desktop SCRIPT and self-test assembly in desktop.rs")
    fragments = []
    origins = []
    names = set()
    line = 1
    tokens = blocks[0].strip().removesuffix(",").split(",")
    for index, raw in enumerate(tokens):
        token = raw.strip()
        if token == r'"\n"':
            fragments.append("\n")
            line += 1
            continue
        match = INCLUDE.fullmatch(token)
        if not match or match[1] == "selftest.js" or match[1] in names:
            raise ValueError("Unknown or repeated desktop script include in desktop.rs")
        name = match[1]
        names.add(name)
        text = read(root, "apps/desktop/ui/" + name)
        fragments.append(text)
        last = line + len(re.findall(r"[\n\u2028\u2029]", text))
        # A terminating newline belongs to this file. The next line belongs
        # to the following file unless it is the end of the whole script.
        shared = index < len(tokens) - 1 and text.endswith(("\n", "\u2028", "\u2029"))
        origins.append((line, last - int(shared), name))
        line = last
    suffix = "\n" + read(root, "apps/desktop/ui/selftest.js")
    if not names or names | {"selftest.js"} != {p.name for p in (root / "apps/desktop/ui").glob("*.js")}:
        raise ValueError("Desktop script list and UI files differ")
    origins.append((line + 1, line + len(re.findall(r"[\n\u2028\u2029]", suffix)), "selftest.js"))
    main = "".join(fragments)
    if re.search(r"</script(?=[\t\n\f />])", main + suffix, re.I | re.ASCII):
        raise ValueError("Unexpected end tag in desktop script")
    return main, suffix, origins


def check(root: Path, env: dict[str, str]) -> None:
    main, suffix, origins = scripts(root)
    clean = {k: v for k, v in env.items() if not k.upper().startswith("NODE_")}
    try:
        result = subprocess.run(["node", "--input-type=commonjs", "--eval", COMPILE],
                                cwd=root, env=clean, timeout=15, capture_output=True,
                                input=json.dumps([main, suffix], ensure_ascii=False).encode("utf-8"))
    except subprocess.TimeoutExpired:
        raise ValueError("Desktop script parser timed out") from None
    if result.returncode == 0 and result.stdout == b"ok":
        return
    failure = re.fullmatch(rb"(normal|selftest):([1-9][0-9]{0,7})", result.stdout)
    if result.returncode == 0 and failure:
        mode, line = failure[1].decode("ascii"), int(failure[2])
        places = [f"{name}:{line - start + 1}" for start, end, name in origins if start <= line <= end]
        if places:
            raise ValueError(f"Desktop {mode} script syntax error at " + " or ".join(places))
    raise ValueError("Could not verify desktop scripts. Check Node.js and desktop.rs")
