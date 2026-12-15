"""Read-only timing diagnostics for boat_lab and older eye_lab reach logs.

Run python3 -B tools/qa/boat_pace.py LOG.jsonl [LOG.jsonl ...].
Provision estimates require two boat_supply travel samples at most seven
seconds apart. An isolated sample is evidence of activity but has no duration.
The preparation counter may stay nonzero during ordinary travel. Its changes,
verified crafts and mounts are separate observations. Ambiguous intervals
are left unattributed. This does not audit or score a crossing.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path


def seconds(row):
    t = row.get("elapsed")
    if type(t) not in (float, int) or not math.isfinite(t) or t < 0:
        raise ValueError("invalid elapsed time")
    return t


def mounted(row):
    kind, ident = row.get("vehicle"), row.get("vehicleId")
    if (row.get("vehicleObserved") is True and type(ident) is int and ident > 0
            and isinstance(kind, str) and kind.endswith(("_boat", "_raft"))):
        return ident, kind
    return None


def travel_context(rows):
    """Match water intervals to consecutive, equal campaign phase samples."""
    travel = iter(r for r in rows if r["event"] == "travel")
    left, right = None, next(travel, None)
    previous = None
    for row in rows:
        if row["event"] != "water":
            continue
        if previous is not None:
            while right and seconds(right) <= seconds(previous):
                left, right = right, next(travel, None)
            if (left and right and seconds(row) <= seconds(right)
                    and seconds(right) - seconds(left) <= 7
                    and left.get("phase") == right.get("phase")):
                yield left.get("phase")
            else:
                yield None
        previous = row


def phase(a, b, context):
    if seconds(b) - seconds(a) > 1.5:
        return "gap"
    if any(r.get("vehicleObserved") is not True for r in (a, b)):
        return "unknown"
    if mounted(a):
        return "ride" if mounted(a) == mounted(b) else "transition"
    if a.get("vehicle") is not None or a.get("vehicleId") is not None:
        return "unknown"
    boat = a["boat"]
    if boat.get("phase") in ("Launch", "Spawn", "Board", "Mount"):
        return "mount"
    if mounted(b):
        return "bankAndMount" if boat.get("outcome") == "approaching_bank" else "transition"
    if boat.get("outcome") == "approaching_bank":
        return "bankWalk"
    if a.get("inWater") and b.get("inWater") and b.get("vehicle") is None:
        return "inWater"
    if context == "boat_supply":
        return "provision"
    if math.dist(a["player"][::2], b["player"][::2]) >= 0.25:
        return "travel" if context == "endgame" else "unclassifiedMovement"
    if boat.get("preparation", 0) > 0:
        return "uncertain"
    return "other"


def summarize(rows):
    trial, frozen, arrival, last, previous = {}, None, None, None, None
    totals, legs, crafts, seen = Counter(), [], [], set()
    terminal, reason, last_vehicle = "incomplete", None, None
    samples = 0
    mounts, bank = [], None
    counters, supply_samples = [], []
    rows = list(rows)
    contexts = travel_context(rows)
    for row in rows:
        event = row["event"]
        if event == "trial":
            if trial or last is not None:
                raise ValueError("multiple trials")
            trial = row
        elif event in ("frozen", "travel", "water", "arrived"):
            t = seconds(row)
            if arrival is not None or (last is not None and t < last):
                raise ValueError("out of order observations")
            last = t
            if event == "frozen":
                if frozen is not None:
                    raise ValueError("duplicate frozen target")
                frozen = t
            elif event == "travel" and row.get("phase") == "boat_supply":
                supply_samples.append(round(t, 3))
            elif event == "arrived":
                arrival = t
            elif event == "water":
                samples += 1
                x, _, z = row["player"]
                if not all(type(v) in (float, int) and math.isfinite(v) for v in (x, z)):
                    raise ValueError("bad position")
                for item in (row.get("provision") or {}).get("events", []):
                    if item["type"] != "crafting_completed" or item["id"] in seen:
                        continue
                    seen.add(item["id"])
                    for product in item["data"]["completed"]:
                        if product["verifiedGain"] > 0:
                            crafts.append(dict(at=round(t, 3), item=product["item"],
                                               gain=product["verifiedGain"], eventId=item["id"]))
                count = row["boat"].get("preparation")
                old = previous["boat"].get("preparation") if previous else None
                if count is not None and count != old:
                    counters.append(dict(at=round(t, 3), previous=old, current=count))
                if mounted(row) and last_vehicle != mounted(row):
                    mounts.append(dict(at=round(t, 3), vehicle=mounted(row),
                                       bankToBoardSpan=round(t-bank, 3) if bank is not None else None))
                    bank = None
                elif not mounted(row) and row.get("vehicleObserved") is True:
                    if row["boat"].get("outcome") == "approaching_bank":
                        if bank is None:
                            bank = t
                    elif row["boat"].get("phase") == "Idle":
                        bank = None
                if row.get("vehicleObserved") is True:
                    last_vehicle = mounted(row)
                if previous:
                    start = seconds(previous)
                    if t <= start:
                        raise ValueError("non-increasing water sample time")
                    label = phase(previous, row, next(contexts))
                    totals[label] += t - start
                    if label in ("ride", "provision", "bankWalk", "mount", "bankAndMount", "travel"):
                        key = mounted(previous) if label == "ride" else None
                        if not legs or (legs[-1]["phase"], legs[-1]["end"], legs[-1]["vehicle"]) != (label, start, key):
                            legs.append(dict(phase=label, start=start, vehicle=key, sampledXZ=0.))
                        leg = legs[-1]
                        leg.update(end=t, seconds=t-leg["start"])
                        leg["sampledXZ"] += math.dist(previous["player"][::2], (x, z))
                previous = row
        elif event in ("failed", "passed"):
            terminal, reason = event, row.get("reason")
    for leg in legs:
        for k in ("start", "end", "seconds", "sampledXZ"):
            leg[k] = round(leg[k], 3)
    return dict(seed=trial.get("seed"), case=trial.get("case"), recordedTerminal=terminal, recordedReason=reason,
                arrivalSeconds=round(arrival, 3) if arrival is not None else None,
                afterSolveSeconds=round(arrival-frozen, 3) if None not in (arrival, frozen) else None,
                lastObservedSeconds=round(last, 3) if last is not None else None, waterSamples=samples,
                sampledSeconds={k: round(v, 3) for k, v in totals.items()} if samples > 1 else None,
                provisionEstimateSeconds=round(totals["provision"], 3) if "provision" in totals else None,
                supplySampleTimes=supply_samples, preparationCounterChanges=counters,
                legs=legs, observedMounts=mounts, craftCompletions=crafts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    failed = False
    for path in parser.parse_args().logs:
        try:
            with path.open() as source:
                report = summarize(json.loads(line) for line in source if line.strip())
        except (ValueError, TypeError, OSError, KeyError, AttributeError) as exc:
            report = dict(readError=str(exc))
            failed = True
        print(json.dumps(dict(path=str(path), **report)))
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
