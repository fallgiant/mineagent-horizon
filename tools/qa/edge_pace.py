"""Offline breakdown of successful compact portal lab JSONL files.

Wall times describe first sampled observations, so the shore sampling period
limits precision. Tick gaps include movement, aiming, selection and settling.
They do not establish how many ticks a different policy would save.
"""
import argparse
import json
import math
from pathlib import Path


def click_gaps(shore):
    """Merge rolling trace windows. Omit estimates for incomplete sequences."""
    clicks = {}
    for row in shore:
        for c in (row.get("compactEdgeTrace") or {}).get("clicks", []):
            if c.get("confirmed"):
                clicks[c["tick"]] = c
    series = [clicks[t] for t in sorted(clicks)]
    kinds = [c["kind"] for c in series]
    if any(kinds.count(k) != n for k, n in (
            ("collectLava", 10), ("cast", 10), ("recoverWater", 3),
            ("water_bucket", 3), ("ignite", 1))):
        return None
    first = kinds.index("collectLava")
    ninth = [i for i, kind in enumerate(kinds) if kind == "cast"][8]
    window = series[first:ninth+1]
    if len(window) != 19 or not all(c["kind"] in ("collectLava", "cast") for c in window):
        return None
    totals = dict(moved=0, stationary=0, confirmation=0)
    for i, c in enumerate(window):
        delay = c["observedTick"] - c["tick"]
        if delay < 0:
            raise ValueError("Reversed confirmation")
        totals["confirmation"] += delay
        if i:
            prev = window[i-1]
            gap = c["tick"] - prev["observedTick"]
            if gap < 0:
                raise ValueError("Overlapping click records")
            moved = math.dist(c["feet"], prev["feet"]) >= .5
            totals["moved" if moved else "stationary"] += gap
    return totals


def report(rows):
    if not rows or rows[-1].get("event") != "verdict" or rows[-1].get("passed") is not True:
        raise ValueError("Need a successful final verdict")
    if any(r["event"] == "verdict" for r in rows[:-1]):
        raise ValueError("Expected a single run")
    v = rows[-1]
    frame = set(map(tuple, v["frame"]))
    if len(frame) != 10:
        raise ValueError("Expected ten unique frame cells")
    shore = [r for r in rows if r["event"] == "shore"]
    counts = [(r["seconds"], len(frame.intersection(map(tuple, r["cooled"])))) for r in shore]
    if any(b[0] < a[0] for a, b in zip(counts, counts[1:])):
        raise ValueError("Shore times out of order")
    # Lake cooling can form additional obsidian outside the frame.
    marks = [0, v.get("approachSeconds", 0), v["firstWaterSeconds"]]
    for n in (1, 9, 10):
        if not any(count >= n for _, count in counts):
            raise ValueError("Missing frame evidence")
        marks.append(next(t for t, count in counts if count >= n))
    marks.extend([v["ignitionSeconds"], v["entrySeconds"]])
    if not all(math.isfinite(m) for m in marks) or marks != sorted(marks):
        raise ValueError("Invalid milestone order")
    phases = ["approach", "firstWater", "firstFrameBlock", "blocks2to9",
              "lastBlock", "ignite", "transit"]
    return dict(version=v["version"], case=v.get("case", v.get("quarterTurns")),
                seconds={k: round(b-a, 3) for k, a, b in zip(phases, marks, marks[1:])},
                entrySeconds=marks[-1], firstLavaThroughNinthCastTicks=click_gaps(shore))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    args = parser.parse_args()
    for path in args.logs:
        try:
            with path.open(encoding="utf-8") as f:
                result = report([json.loads(line) for line in f if line.strip()])
        except (OSError, ValueError, TypeError, KeyError) as exc:
            parser.error(f"{path}: {exc}")
        print(json.dumps(dict(log=path.name, **result), allow_nan=False))


if __name__ == "__main__":
    main()
