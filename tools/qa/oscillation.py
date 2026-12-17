"""Read-only check for local strategy cycles in credits_lab JSONL.

Require three observed repeats of a two- to four-strategy pattern, identical
inventory counts, and at most eight blocks of spread on each axis. Elapsed
time runs from the first decision to the last flip, excluding any trailing
wait. Step and attempt counters are evidence, not progress. This measures
observed cycling only. Single-strategy stalls belong to resurvey.py.
Exit 1 for a cycle, 2 for invalid input, 0 otherwise.
"""
import argparse
from collections import deque
import json
import math
from pathlib import Path


def point(row):
    t = row["seconds"]
    if type(t) not in (float, int) or not math.isfinite(t) or t < 0:
        raise ValueError("invalid seconds")
    for key in ("steps", "attempts", "respawns"):
        if type(row[key]) is not int or row[key] < 0:
            raise ValueError("invalid " + key)
    if not isinstance(row["dimension"], str) or not row["dimension"]:
        raise ValueError("invalid dimension")
    if row["strategy"] is not None and not isinstance(row["strategy"], str):
        raise ValueError("invalid strategy")
    xyz = row["position"]
    if not isinstance(xyz, list) or len(xyz) != 3 or any(type(x) is not int for x in xyz):
        raise ValueError("invalid position")
    assets = row["inventory"]
    if not isinstance(assets, dict) or any(type(n) is not int or n < 0 for n in assets.values()):
        raise ValueError("invalid inventory")
    return {k: row[k] for k in ("seconds", "steps", "attempts", "strategy", "position", "dimension")}


def bounds(legs):
    low = [min(leg["low"][i] for leg in legs) for i in range(3)]
    high = [max(leg["high"][i] for leg in legs) for i in range(3)]
    return low, high


def local(low, high):
    return all(b-a <= 8 for a, b in zip(low, high))


def analyze(lines):
    report = {"samples": 0, "cycles": []}
    recent = deque(maxlen=12)
    active = previous = None

    def finish():
        nonlocal active
        if active and active["seconds"] >= 15:
            report["cycles"].append(active)
        active = None

    for n, line in enumerate(lines, 1):
        try:
            row = json.loads(line)
            event = row["event"]
            if event in ("launch", "spawn", "death", "dimension", "credits", "failed", "shutdown"):
                finish()
                recent.clear()
                previous = None
            if event != "campaign":
                continue
            p = point(row)
            if previous and p["seconds"] < previous["seconds"]:
                raise ValueError("clock reversed")
        except (KeyError, TypeError, ValueError) as exc:
            raise ValueError(f"line {n}: {exc}") from exc
        report["samples"] += 1
        if not p["strategy"] or previous and (
            p["seconds"] - previous["seconds"] > 20
            or any(row.get(k) != previous.get(k) for k in ("dimension", "respawns", "instance", "inventory"))
        ):
            finish()
            recent.clear()
        previous = row
        if not p["strategy"]:
            continue
        leg = dict(first=p, low=p["position"], high=p["position"])
        if recent and recent[-1]["first"]["strategy"] == p["strategy"]:
            recent[-1]["low"], recent[-1]["high"] = bounds([recent[-1], leg])
            if active and not local(*bounds([active, leg])):
                finish()
            continue
        recent.append(leg)
        if active:
            pattern = active["pattern"]
            lo, hi = bounds([active, *list(recent)[-2:]])
            if local(lo, hi) and p["strategy"] == pattern[(active["flips"]+1) % len(pattern)]:
                active.update(low=lo, high=hi, last=p, flips=active["flips"]+1,
                              seconds=round(p["seconds"]-active["first"]["seconds"], 3))
                continue
            finish()
            recent.clear()
            recent.append(leg)
        for period in (2, 3, 4):
            if len(recent) < 3*period:
                break
            tail = list(recent)[-3*period:]
            labels = [x["first"]["strategy"] for x in tail]
            lo, hi = bounds(tail)
            if labels == labels[:period]*3 and local(lo, hi):
                first = tail[0]["first"]
                active = dict(pattern=labels[:period], first=first, last=p, low=lo, high=hi,
                              flips=len(tail)-1, seconds=round(p["seconds"]-first["seconds"], 3))
                break
    finish()
    if not report["samples"]:
        raise ValueError("no campaign samples")
    return report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    args = parser.parse_args(argv)
    failed = False
    for path in args.logs:
        try:
            with path.open() as stream:
                report = analyze(stream)
        except (ValueError, OSError) as exc:
            parser.error(f"{path}: {exc}")
        print(json.dumps(dict(path=str(path), **report), allow_nan=False))
        failed |= bool(report["cycles"])
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
