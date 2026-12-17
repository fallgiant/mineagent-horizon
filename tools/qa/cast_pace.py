"""Offline diagnostics for supplied edge_cast_lab and edge_approach_lab JSONL.

python3 -B tools/qa/cast_pace.py ~/.cache/horizon-mineagent/logs/edge_*.jsonl

Boundaries are first observations, not exact action timestamps. Durations use
game ticks and nominal 20 TPS. Shore events are change-driven. A gap between
events need not be idle time. Never awards a pass or credits.
"""
import argparse
import json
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
                observedTicks=marks, phaseSeconds=spans(PHASES), detailSeconds=spans(DETAIL))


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
