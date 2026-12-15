"""Offline diagnostics for eye_lab.py --reach, including interrupted runs.

Run python3 -B tools/qa/route_report.py LOG.jsonl [LOG.jsonl ...].
One JSON object per log. Only post-solve travel samples are compared. Four
samples at the nominal five-second cadence give a roughly 15-second window.
Positions between observations are unknown. A detour may legitimately lose
ground. These labels describe observed geometry, never the cause or a pass.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path


def number(x):
    return type(x) in (int, float) and math.isfinite(x)


def point(x, size):
    if not isinstance(x, list) or len(x) != size or not all(map(number, x)):
        raise ValueError(f"expected {size} finite coordinates")
    return x


def context(row):
    nav = row.get("navigation")
    fields = {k: row[k] for k in ("phase", "failures", "steps", "health", "food") if k in row}
    if isinstance(nav, str):
        fields["navigation"] = nav
    executor = row.get("executor") or nav
    if isinstance(executor, dict):
        keys = ("state", "goal", "next", "pathLength", "index", "replans", "fruitlessReplans",
                "avoidedEdges", "lastReason", "segmentComplete", "nearbyThreats")
        fields["executor"] = {k: executor[k] for k in keys if k in executor}
    return fields


def window(rows):
    """Return one classification plus its measured evidence, in blocks."""
    start, end = rows[0], rows[-1]
    pos = [(r["player"][0], r["player"][2]) for r in rows]
    heights = [r["player"][1] for r in rows]
    net = math.dist(pos[0], pos[-1])
    span = max(math.dist(p, q) for p in pos for q in pos)
    walked = sum(math.dist(p, q) for p, q in zip(pos, pos[1:]))
    gain = start["remaining"] - end["remaining"]
    # Require a substantial reversal, not just lateral travel or a winding path.
    steps = [(b[0]-a[0], b[1]-a[1]) for a, b in zip(pos, pos[1:]) if math.dist(a, b) >= 1]
    reversals = sum(ax*bx + az*bz < -0.5*math.hypot(ax, az)*math.hypot(bx, bz)
                    for (ax, az), (bx, bz) in zip(steps, steps[1:]))
    if span < 1:
        label = "little_horizontal_displacement"
    elif walked >= 4 and net <= 0.4*walked and reversals:
        label = "oscillation"
    elif gain <= -3 and -gain >= 0.4*walked:
        label = "moving_away"
    elif gain >= 2:
        label = "toward_target"
    else:
        label = "limited_gain"
    return dict(pattern=label, start=start["elapsed"], end=end["elapsed"],
                startPlayer=start["player"], endPlayer=end["player"], remaining=end["remaining"],
                horizontalSpan=round(span, 3), netXZ=round(net, 3), sampledPathXZ=round(walked, 3),
                targetGain=round(gain, 3), verticalSpan=round(max(heights)-min(heights), 3),
                reversals=reversals, **context(end))


def summarize(path):
    target = None
    travel = []
    trial = {}
    arrival = None
    result = {}
    with path.open() as source:
        for line_number, line in enumerate(source, 1):
            if not line.strip():
                continue
            try:
                row = json.loads(line)
                if not isinstance(row, dict) or not isinstance(row.get("event"), str):
                    raise ValueError("expected event object")
                event = row["event"]
                if event == "trial":
                    if trial or target is not None or travel:
                        raise ValueError("multiple trials")
                    trial = row
                elif event == "frozen":
                    if target is not None or travel:
                        raise ValueError("late or duplicate frozen target")
                    target = point(row.get("target"), 2)
                elif event == "travel":
                    t, distance = row.get("elapsed"), row.get("remaining")
                    if arrival or not number(t) or t < 0 or (travel and travel[-1]["elapsed"] >= t):
                        raise ValueError("unexpected travel time or order")
                    x, _, z = point(row.get("player"), 3)
                    if not number(distance) or distance < 0:
                        raise ValueError("invalid remaining distance")
                    if target and not math.isclose(distance, math.dist((x, z), target), abs_tol=1e-5):
                        raise ValueError("remaining distance disagrees with frozen target")
                    travel.append(row)
                elif event == "arrived":
                    arrival = row
                elif event in ("passed", "failed"):
                    result = row
            except (ValueError, OverflowError) as error:
                raise ValueError(f"line {line_number}: {error}") from error

    patterns = Counter()
    episodes = []
    gaps = 0
    prior = None
    for i, row in enumerate(travel):
        if i and row["elapsed"] - travel[i-1]["elapsed"] > 8:
            gaps += 1
        if i < 3:
            continue
        rows = travel[i-3:i+1]
        if row["elapsed"] - rows[0]["elapsed"] < 12 or any(
                b["elapsed"] - a["elapsed"] > 8 for a, b in zip(rows, rows[1:])):
            prior = None
            continue
        sample = window(rows)
        label = sample["pattern"]
        patterns[label] += 1
        if label != "toward_target":
            if prior == label:
                episodes[-1].update(lastEnd=sample["end"], latest=context(row))
            else:
                episodes.append(dict(firstWindow=sample, lastEnd=sample["end"], latest=context(row)))
        prior = label
    report = dict(path=str(path), seed=trial.get("seed"), target=target, travelSamples=len(travel),
                  sampleGaps=gaps, windows=dict(patterns), episodes=episodes,
                  arrivalLogged=arrival is not None, recordedResult=result.get("event"),
                  recordedReason=result.get("reason"))
    if travel:
        report.update(firstRemaining=travel[0]["remaining"], lastRemaining=travel[-1]["remaining"],
                      closestRemaining=min(r["remaining"] for r in travel), lastStatus=context(travel[-1]))
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    failed = False
    for path in parser.parse_args().logs:
        try:
            print(json.dumps(summarize(path), allow_nan=False))
        except (ValueError, OSError) as error:
            failed = True
            print(json.dumps(dict(path=str(path), error=str(error))))
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
