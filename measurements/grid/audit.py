"""Audit one pinned corpus with spec check. No command in the corpus is run."""
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

CLI = Path("target/debug/ledgerbook").resolve()
ROOT = Path("../../..").resolve()


def check(path):
    result = subprocess.run([CLI, "--json", "spec", "check", path],
                            capture_output=True, timeout=15)
    if result.returncode == 0:
        return json.loads(result.stdout)
    if result.returncode != 2:
        raise RuntimeError(f"spec check exited {result.returncode}")
    return json.loads(result.stderr)["error"]["code"]


def controls(path):
    header = ('spec = 1\nmeasurement = "control"\ncommand = ["unused"]\n'
              'output = "none"\ntimeout = "1s"\nrepeat = 2\n')
    for count in (1000, 1001):
        path.write_text(header + "[grid]\nx = " + json.dumps(list(range(count))))
        result = check(path)
        if count == 1000:
            if len(result["cells"]) != count or result["recorded_runs"] != 2000:
                raise ValueError("the boundary or repeat count changed")
        elif result != "spec_too_large":
            raise ValueError("the first oversized grid was not refused by size")
    path.write_text(header + '[[cell]]\nname="a"\n[[cell]]\nname="b"\n[grid]\nx=[1,2,3]\n')
    if len(check(path)["cells"]) != 6:
        raise ValueError("named variants must multiply the grid")


def audit(path, revision):
    def git(*args):
        return subprocess.check_output(["git", "-C", ROOT, *args])

    counts = []
    oversized = invalid = other = 0
    for name in git("ls-tree", "-r", "--name-only", revision, "measurements").decode().splitlines():
        if not name.endswith(".toml") or "firebox" in name.lower():
            continue
        data = git("show", f"{revision}:{name}")
        if b"firebox" in data.lower():
            continue
        doc = tomllib.loads(data.decode())
        if doc.get("spec") != 1:
            other += 1
            continue
        path.write_bytes(data)
        result = check(path)
        if result == "spec_too_large":
            oversized += 1
        elif isinstance(result, str):
            invalid += 1
        else:
            size = len(result["cells"])
            expected = math.prod(len(v) for v in doc.get("grid", {}).values())
            expected *= len(doc.get("cell", [])) or 1
            if size != expected:
                raise ValueError(f"cell count mismatch for {name}")
            counts.append(size)
    if not counts:
        raise ValueError("empty corpus")
    counts.sort()
    return dict(valid=len(counts), other=other, invalid=invalid, oversized=oversized,
                p95=counts[math.ceil(0.95 * len(counts)) - 1], largest=max(counts),
                above_half=sum(n > 500 for n in counts), at_limit=counts.count(1000))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / "candidate.toml"
        controls(path)
        if sys.argv[1] == "--check":
            print("controls passed")
        else:
            print(json.dumps(audit(path, sys.argv[1])))
