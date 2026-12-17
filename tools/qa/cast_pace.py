"""Offline diagnostics for supplied edge_cast_lab and edge_approach_lab JSONL.

python3 -B tools/qa/cast_pace.py ~/.cache/horizon-mineagent/logs/edge_*.jsonl

Phase boundaries use first observations. openingClicks uses native dispatch
ticks with confirmed receipts. Its horizontal distance sums chords between
click positions, a lower bound that excludes unsampled detours. Durations use
game ticks and nominal 20 TPS. Shore events are change-driven. A gap between
events need not be idle time. Never awards a pass or credits.
"""
import argparse
import json
import math
from pathlib import Path
from statistics import median


def cells(row, field):
    points = row[field]
    if not isinstance(points, list) or any(
        not isinstance(p, list) or len(p) != 3 or any(type(v) is not int for v in p)
        for p in points
    ):
        raise ValueError(f"invalid {field} coordinates")
    return {tuple(p) for p in points}


def rim(scene):
    """Use the observed aperture, excluding off-frame cooled support blocks."""
    gate = cells(scene, "gate")
    if len(gate) != 6:
        return None
    x, y, z = map(min, zip(*gate))
    dx = int(any(p[0] != x for p in gate))

    def at(i, h):
        return x + i*dx, y + h, z + i*(1-dx)

    if gate != {at(i, h) for i in range(2) for h in range(3)}:
        return None
    frame = {at(i, h) for i in (-1, 2) for h in range(3)}
    frame.update(at(i, h) for i in (0, 1) for h in (-1, 3))
    if frame <= cells(scene, "cooled"):
        return frame


PHASES = {
    "setupAndTravel": ("start", "casting"),
    "initialCooling": ("casting", "firstDryRecovery"),
    "scaffoldAndFirstCast": ("firstDryRecovery", "frame1"),
    "firstToSixth": ("frame1", "frame6"),
    "sixthToNinth": ("frame6", "frame9"),
    "lastBlock": ("frame9", "frame10"),
    "drainAndIgnite": ("frame10", "lit"),
    "transit": ("lit", "nether"),
}
DETAIL = {
    "castingToIgnition": ("casting", "lit"),
    "total": ("start", "nether"),
    "firstRunoff": ("recovery9", "dry9"),
    "finalPour": ("dry9", "frame10"),
    "secondRunoff": ("recovery10", "dry10"),
    "dryToIgnition": ("dry10", "lit"),
}


def opening_clicks(shore):
    """Anchor at the low water pour. Never renumber later scaffolds after lost samples."""
    result = dict(missing=None, waterTick=None, recoveryTick=None, sixth=None, seventh=None)
    clicks = {}
    for row in shore:
        trace = row.get("compactEdgeTrace") or {}
        for c in trace.get("clicks", []):
            # Each snapshot carries a rolling three-click window. A click
            # may first appear pending, then have multiple receipt samples.
            if c.get("confirmed") is not True:
                continue
            tick, observed = c.get("tick"), c.get("observedTick")
            if type(tick) is not int or type(observed) is not int or not 0 <= tick <= observed:
                continue
            key = (trace.get("started"), tick)
            if key in clicks and any(c.get(k) != clicks[key].get(k) for k in
                                     ("kind", "target", "support", "feet")):
                return dict(result, missing="conflicting click samples")
            clicks.setdefault(key, c)

    def point(p):
        return isinstance(p, list) and len(p) == 3 and all(type(v) is int for v in p)

    pours = [(run, c) for (run, _), c in clicks.items()
             if c.get("kind") == "water_bucket" and point(c.get("target"))
             and point(c.get("support")) and c["target"][1] == c["support"][1]
             and c.get("face") in ("east", "west", "south", "north")
             and type(c.get("feet")) is list and len(c["feet"]) == 3
             and type(c["feet"][1]) in (float, int)
             and abs(c["feet"][1]-c["target"][1]-1) < .01]
    if len(pours) != 1:
        return dict(result, missing="ambiguous opening" if pours else "opening water receipt")
    run, water = pours[0]
    a, b, d = water["support"]
    dx, dz = water["target"][0]-a, water["target"][2]-d
    if abs(dx)+abs(dz) != 1 or water.get("normal") != [dx, 0, dz] or water.get("crosshair") != water["support"]:
        return dict(result, missing="water face")
    result["waterTick"] = water["tick"]
    sequence = [water]

    def append(kind, target, support):
        candidates = [c for (start, tick), c in clicks.items()
                      if start == run and tick > sequence[-1]["tick"]
                      and tick >= sequence[-1]["observedTick"] and c.get("kind") == kind
                      and c.get("target") == target and c.get("support") == support]
        if len(candidates) != 1:
            return False
        sequence.append(candidates[0])
        return True

    if not append("recoverWater", water["target"], None):
        return dict(result, missing="water recovery receipt")
    for c, delta in zip(sequence, (1, -1)):
        if type(c.get("emptyBefore")) is not int or type(c.get("emptyAfter")) is not int \
                or c["emptyAfter"] - c["emptyBefore"] != delta:
            return dict(result, missing="water bucket delta")
    result["recoveryTick"] = sequence[-1]["tick"]

    def span():
        last = sequence[-1]
        out = dict(dispatchTick=last["tick"], confirmedTick=last["observedTick"],
                   dispatchTicks=last["tick"]-water["tick"], stanceChanges=None,
                   horizontalLowerBound=None)
        positions = [c.get("feet") for c in sequence]
        if all(isinstance(p, list) and len(p) == 3 and
               all(type(v) in (int, float) and math.isfinite(v) for v in p) for p in positions):
            pairs = list(zip(positions, positions[1:]))
            out["stanceChanges"] = sum(tuple(map(math.floor, u)) != tuple(map(math.floor, v))
                                       for u, v in pairs)
            out["horizontalLowerBound"] = round(sum(math.hypot(u[0]-v[0], u[2]-v[2])
                                                     for u, v in pairs), 3)
        return out

    # Local offsets relative to the plug. The far bank is perpendicular
    # to the plug-to-water normal for each of the four rim rotations.
    mould = [(1,1,1), (0,1,1), (0,2,1), (0,1,-2), (0,2,-2), (1,1,-2), (0,3,1)]
    for i, (x, y, z) in enumerate(mould, 1):
        tx, tz = a+x*dx-z*dz, d+x*dz+z*dx
        if not append("cobblestone", [tx,b+y,tz], [tx,b+y-1,tz]):
            return dict(result, missing=f"scaffold {i} receipt")
        if i >= 6:
            result["sixth" if i == 6 else "seventh"] = span()
    return result


def summarize(rows):
    fixture = verdict = frame = previous = None
    shore, marks = [], {}
    for row in rows:
        event = row["event"]
        if event == "fixture":
            if fixture is not None:
                raise ValueError("multiple fixtures")
            fixture = row
        if fixture is None or verdict is not None:
            raise ValueError("unexpected trial boundary")
        if event == "verdict":
            verdict = row
        if event not in ("shore", "sample"):
            continue
        tick = row["tick"]
        if type(tick) is not int or tick < 0 or previous is not None and tick < previous:
            raise ValueError("invalid tick sequence")
        previous = tick
        if event == "sample":
            marks.setdefault("start", tick)
            if row["dim"] == "minecraft:the_nether":
                marks.setdefault("nether", tick)
        if row.get("phase") == "speedcasting":
            marks.setdefault("casting", tick)
        if event == "shore" and frame is None:
            shore.append(row)
            frame = rim(row)
            if frame:
                marks["lit"] = tick
    if fixture is None:
        raise ValueError("empty trial")
    wet = False
    for row in shore:
        tick = row["tick"]
        water = cells(row, "water")
        wet |= bool(water)
        recovered = row["items"].get("water_bucket", 0) == 1
        if frame:
            n = len(cells(row, "cooled") & frame)
            if not n and wet and recovered and not water:
                marks.setdefault("firstDryRecovery", tick)
            if n:
                marks.setdefault(f"frame{n}", tick)
            if n in (9, 10) and recovered:
                marks.setdefault(f"recovery{n}", tick)
                if not water:
                    marks.setdefault(f"dry{n}", tick)

    def spans(pairs):
        return {name: (marks[b]-marks[a])/20 if a in marks and b in marks
                and marks[b] >= marks[a] else None for name, (a, b) in pairs.items()}

    verdict = verdict or {}
    return dict(diagnosticOnly=True, version=verdict.get("version"),
                case=fixture.get("case", "shore"), turn=fixture.get("turn"),
                recordedPass=verdict.get("passed"), reason=verdict.get("reason"),
                openingClicks=opening_clicks(shore), observedTicks=marks, phaseSeconds=spans(PHASES), detailSeconds=spans(DETAIL))


def reports(rows):
    # --turn all writes multiple trials followed by a rotation summary.
    batch = []
    for row in rows:
        if row["event"] == "rotation_summary":
            continue
        batch.append(row)
        if row["event"] == "verdict":
            yield summarize(batch)
            batch = []
    if batch:
        yield summarize(batch)


def medians(results):
    # Keep versions, travel fixtures and recorded failures separate.
    groups = {}
    for row in results:
        if row["recordedPass"] is True:
            groups.setdefault((row["version"], row["case"]), []).append(row)
    for (version, case), group in groups.items():
        stats = {}
        for key in ("phaseSeconds", "detailSeconds"):
            for name in group[0][key]:
                values = [r[key][name] for r in group if r[key][name] is not None]
                if values:
                    stats[name] = dict(n=len(values), median=round(median(values), 3))
        for ordinal in ("sixth", "seventh"):
            values = [r["openingClicks"][ordinal]["dispatchTicks"] for r in group
                      if r["openingClicks"][ordinal] is not None]
            if values:
                stats[f"waterTo{ordinal.title()}Scaffold"] = dict(n=len(values), median=round(median(values)/20, 3))
        yield dict(diagnosticOnly=True, version=version, case=case,
                   recordedPasses=len(group), nominalSeconds=stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    args = parser.parse_args()
    results = []
    for path in args.logs:
        with path.open() as file:
            trials = list(reports(json.loads(line) for line in file if line.strip()))
        if not trials:
            parser.error(f"no trials in {path}")
        for trial in trials:
            print(json.dumps(dict(log=str(path), **trial)))
            results.append(trial)
    for summary in medians(results):
        print(json.dumps(summary))


if __name__ == "__main__":
    main()
