"""Read-only diagnostics for offshore_lab JSONL. Does not score attempts.

python3 -B tools/qa/offshore_report.py ~/.cache/horizon-mineagent/logs/offshore*.jsonl
Add --samples for the sampled path. Each output line describes one trial.
The recovery course runs north to a straight bank at Z=-97, Y=170.
Forward means +Z (back out into the basin), lateral means +X, and depth
is positive below the bank. Times are observed seconds from campaign start.
Native tick counters are separate. All distances are sampled, in blocks.
"""
import argparse
import json
import math
from pathlib import Path


def point(values):
    if not isinstance(values, list) or len(values) != 3 or not all(
            type(x) in (int, float) and math.isfinite(x) for x in values):
        raise ValueError("Invalid position")
    return values


def location(pos, anchor):
    x, y, z = point(pos)
    return dict(forward=z-anchor[2], lateral=x-anchor[0], depth=170-y, beyondBank=z+97,
                horizontalFromAnchor=math.hypot(x-anchor[0], z-anchor[2]))


def delta(a, b):
    return dict(horizontal=math.hypot(a[0]-b[0], a[2]-b[2]), distance=math.dist(a, b),
                lateral=a[0]-b[0], forward=a[2]-b[2], below=b[1]-a[1])


def compact(value):
    if isinstance(value, dict):
        return {k: compact(v) for k,v in value.items()}
    if isinstance(value, list):
        return [compact(v) for v in value]
    return round(value, 4) if type(value) is float else value


def summarize(rows, samples=False):
    header = rows[0]
    if header.get("case") != "offshore_pickup" or header.get("fixture") != "boat_pickup":
        raise ValueError("Expected offshore_lab fixture")
    out = dict(diagnosticOnly=True, attempt=header["attempt"], version=header["version"],
               sawPickupCheck=False, shutdownExit=None, recordedOutcome=None)
    path, transitions, drops = [], [], {}
    anchor = fetch = previous = last_status = None
    hull_tick = receipt = terminal = None
    max_gap = 0.
    for r in rows:
        event = r["event"]
        if event == "pickup_check":
            out["sawPickupCheck"] = True
        if event == "shutdown":
            out["shutdownExit"] = r["exitCode"]
        if event == "attempt":
            out["recordedOutcome"] = r["outcome"]
        if event != "water":
            continue
        t = r["elapsed"]
        if type(t) not in (float, int) or not math.isfinite(t) or t < 0 or previous is not None and t <= previous:
            raise ValueError("Invalid or non-monotonic elapsed time")
        previous = t
        b = r["boat"]
        trace = b.get("recoveryTrace") or {}
        if not trace or terminal is not None:
            continue
        if not trace.get("hullGone") and b["phase"] == "Recover":
            continue
        # A stopped controller can retain the last item's coordinates
        # indefinitely. Never use a stale terminal trace as a fresh sighting.
        home = point(trace["anchor"])
        if anchor is not None and home != anchor:
            raise ValueError("Recovery anchor changed")
        anchor = home
        if path:
            max_gap = max(max_gap, t-path[-1]["seconds"])
        status = b.get("recovery")
        p = point(r["player"])
        if trace.get("surfaceFetchTick") is not None and fetch is None:
            fetch = t
            out["surfaceFetchTick"] = trace["surfaceFetchTick"]
            out["surfaceOffset"] = trace.get("surfaceOffset")
        hull_tick = trace.get("lastClickTick")
        entry = dict(seconds=t, status=status, player=location(p, anchor),
                     afterFetchSeconds=None if fetch is None else t-fetch,
                     inWater=r["inWater"], onGround=r["onGround"], stock=r["oakBoats"],
                     shallowTicks=trace.get("shallowInterceptTicks"), dropRejected=trace.get("dropRejected"))
        if b["phase"] == "Recover":
            item = trace.get("nearbyItem")
            if item:
                ident, pos = item["id"], point(item["position"])
                if type(ident) is not int:
                    raise ValueError("Invalid item identity")
                d = drops.setdefault(ident, dict(id=ident, first=pos, firstSeconds=t, observations=0))
                d.update(last=pos, lastSeconds=t, drift=delta(pos, d["first"]), observations=d["observations"]+1)
                entry.update(itemId=ident, item=location(pos, anchor), gap=delta(pos, p))
                if trace.get("lastHull") is not None:
                    entry["fromHull"] = delta(pos, point(trace["lastHull"]))
        else:
            terminal = entry
            receipt = b.get("lastRecovery")
        if status != last_status:
            transitions.append(dict(status=status, seconds=t))
            last_status = status
        path.append(entry)

    def first(predicate):
        return next((r for r in path if predicate(r)), None)

    tracked = [r for r in path if "gap" in r]
    fetching = [r for r in tracked if r["afterFetchSeconds"] is not None]
    returning = first(lambda r: r["status"] == "returning_dry")
    peak = max(path, key=lambda r:r["player"]["forward"], default=None)
    fetch_tick = out.get("surfaceFetchTick")
    out.update(anchor=anchor, lastClickTick=hull_tick, observedFetchSeconds=fetch,
               recoverySamples=len(path), maxSampleGap=max_gap if len(path)>1 else None,
               transitions=transitions, items=list(drops.values()),
               firstWater=first(lambda r:r["inWater"] is True),
               firstGain=first(lambda r:r["stock"] == 1),
               firstReturnSignal=returning, furthestOut=peak,
               firstInwardMotion=first(lambda r: r["seconds"]>peak["seconds"]
                                       and r["player"]["forward"] < peak["player"]["forward"]-.01),
               deepestPlayer=max(path,key=lambda r:r["player"]["depth"],default=None),
               deepestItem=max(tracked,key=lambda r:r["item"]["depth"],default=None),
               nearestItem=min(tracked,key=lambda r:r["gap"]["distance"],default=None),
               nearestDuringFetch=min(fetching,key=lambda r:r["gap"]["distance"],default=None),
               closestHorizontalDuringFetch=min(fetching,key=lambda r:r["gap"]["horizontal"],default=None),
               terminal=terminal,
               collectionTicksAfterFetch=(receipt["tick"]-fetch_tick
                   if receipt and fetch_tick is not None and terminal["status"] == "collected" else None))
    if samples:
        out["samples"] = path
    return compact(out)


def reports(lines, samples=False):
    rows = []
    for line in lines:
        if not line.strip():
            continue
        r = json.loads(line)
        if r["event"] == "trial" and rows:
            yield summarize(rows, samples)
            rows = []
        if not rows and r["event"] != "trial":
            raise ValueError("Missing trial header")
        rows.append(r)
    if not rows:
        raise ValueError("Empty trace")
    yield summarize(rows, samples)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    parser.add_argument("--samples", action="store_true")
    args = parser.parse_args()
    for log in args.logs:
        with log.open() as lines:
            for report in reports(lines, args.samples):
                print(json.dumps(dict(file=log.name, **report), allow_nan=False))
