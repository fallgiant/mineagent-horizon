#!/usr/bin/env python3
"""Compare the pinned bridge and adapter names with offline Horizon MCP tools/list."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
PIN = ROOT / "reference/fleet-20261215"


def pinned(reference, path):
    sums = dict(line.split(maxsplit=1)[::-1] for line in (PIN / "SHA256SUMS").read_text().splitlines())
    data = (reference / path).read_bytes()
    if hashlib.sha256(data).hexdigest() != sums[path]:
        raise ValueError(f"{path} differs from the checked-in fleet pin")
    return data.decode()


def index(names):
    result = {}
    for name in names:
        if not isinstance(name, str) or not name:
            raise ValueError(f"invalid tool name {name!r}")
        wire = name.replace(".", "_")
        if wire in result:
            raise ValueError(f"duplicate MCP spelling for {result[wire]} and {name}")
        result[wire] = name
    if not result:
        raise ValueError("empty tool list")
    return result


def horizon():
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}
    with tempfile.TemporaryDirectory() as target:
        reply = subprocess.run(
            ["cargo", "run", "--quiet", "--offline", "--locked", "--target-dir", target],
            cwd=ROOT / "mcp", input=json.dumps(request) + "\n", text=True,
            stdout=subprocess.PIPE, check=True, timeout=120,
        )
    tools = json.loads(reply.stdout)["result"]["tools"]
    return index(t["name"] for t in tools)


def compare(reference):
    bridge = json.loads(pinned(reference, "mcp-server/tool-catalog.json"))
    adapter = pinned(reference, "mcp-server/src/index.ts")
    virtual = re.findall(r'^    name: "([^"]+)",', adapter.split("const virtual:", 1)[1].split("];", 1)[0], re.M)
    if len(virtual) != 4:
        raise ValueError("unexpected pinned adapter declarations")
    names = [t["name"] for t in bridge]
    expected = index(names + virtual)
    actual = horizon()
    report = {}
    for label, group in (("bridge", names), ("adapter", virtual)):
        keys = index(group)
        report[label] = {
            "matched": sorted(keys[k] for k in keys.keys() & actual.keys()),
            "missing": sorted(keys[k] for k in keys.keys() - actual.keys()),
        }
    report["horizon_only"] = sorted(actual[k] for k in actual.keys() - expected.keys())
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, default=PIN, help="expanded fleet-20261215 directory")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    try:
        report = compare(args.reference)
    except (OSError, ValueError, KeyError, IndexError, subprocess.SubprocessError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(report, indent=2))
        return
    for label in ("bridge", "adapter"):
        matched, missing = report[label]["matched"], report[label]["missing"]
        print(f"{label} names matched {len(matched)}/{len(matched) + len(missing)}")
        for name in missing:
            print("  -", name)
    print("Horizon only (MCP spelling)")
    for name in report["horizon_only"]:
        print("  +", name)


if __name__ == "__main__":
    main()
