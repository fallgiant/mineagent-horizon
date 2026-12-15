"""Read-only route diagnostics for fresh campaign JSONL, including unfinished runs.

python3 -B tools/qa/survey_report.py series-6.jsonl series-7.jsonl

Distances are chords between observed player blocks, not executed path lengths.
A return requires leaving a 16x8x16 cell by at least 32 horizontal blocks
from its center and then sampling that same cell again. The reported returning
distance sums chords whose two endpoints are both in previously departed cells.
A return can be intentional. There is no success verdict or inferred biome.
"""
import argparse
from collections import Counter
from itertools import groupby
import json
import math
from pathlib import Path
import sys


def number(x):
    return type(x) in (int, float) and math.isfinite(x)


def xz(row):
    x, _, z = row["position"]
    return x, z


def target(row):
    # Old scout hints persist through attacks, crafting and death.
    hint = row.get("next")
    if not hint and row["phase"] in ("exploring", "retrying"):
        hint = row.get("lastNext")
    if not isinstance(hint, dict) or hint.get("kind") != "scout":
        return ()
    ids = hint.get("lookFor")
    if not isinstance(ids, list) or not ids or not all(isinstance(i, str) and i for i in ids):
        return ()
    return tuple(sorted({i.removeprefix("minecraft:") for i in ids}))


def progress(rows, ids=()):
    result = {}
    for key in ("steps", "attempts", "lakeLegs"):
        values = [r.get(key) for r in rows]
        if all(type(v) is int and v >= 0 for v in values):
            result[key] = [values[0], values[-1]]
    inventories = [r.get("inventory") for r in rows]
    if all(isinstance(inv, dict) and all(type(n) is int and n >= 0 for n in inv.values())
           for inv in inventories):
        result["inventoryChanges"] = sum(a != b for a,b in zip(inventories, inventories[1:]))
        if ids:
            # IDs such as iron_ore may drop a different item. This describes
            # exact ID stock only, never whether a harvest succeeded.
            stock = [sum(n for key,n in inv.items() if key.removeprefix("minecraft:") in ids)
                     for inv in inventories]
            result["exactIdStock"] = dict(start=stock[0], maximum=max(stock), end=stock[-1])
    return result


def coverage(rows, ids=()):
    cells = {}
    nearby = set()
    walked = returning = 0.
    prev_returned = False
    previous = rows[0]
    longest = None
    for r in rows:
        p = xz(r)
        step = math.dist(p, xz(previous))
        walked += step
        for k in tuple(nearby):
            if math.dist(p, (k[0]+8, k[2]+8)) >= 32:
                nearby.remove(k)
        key = tuple(math.floor(x/w)*w for x,w in zip(r["position"],(16,8,16)))
        if key not in cells:
            cells[key] = dict(corner=key, first=r["seconds"], returns=0, path=walked)
        elif key not in nearby:
            info = cells[key]
            info["returns"] += 1
            info["lastReturn"] = r["seconds"]
            arc = walked - info["path"]
            if longest is None or arc > longest["sampledXZ"]:
                longest = dict(start=info["first"], end=r["seconds"], corner=key, sampledXZ=arc)
        nearby.add(key)
        returned = cells[key]["returns"] > 0
        if returned and prev_returned:
            returning += step
        previous, prev_returned = r, returned
    repeats = [dict(corner=c["corner"], returns=c["returns"], first=c["first"], lastReturn=c["lastReturn"])
               for c in cells.values() if c["returns"]]
    repeats.sort(key=lambda c: (-c["returns"], c["first"]))
    if longest:
        longest["sampledXZ"] = round(longest["sampledXZ"],2)
    net = math.dist(xz(rows[0]), xz(rows[-1]))
    y = [r["position"][1] for r in rows]
    terrain = dict(minY=min(y),maxY=max(y),
                   ascent=sum(max(0,b-a) for a,b in zip(y,y[1:])),
                   descent=sum(max(0,a-b) for a,b in zip(y,y[1:])))
    for key in ("inWater","onGround","eyeInWater"):
        flags = [r[key] for r in rows if type(r.get(key)) is bool]
        if flags:
            terrain[key] = dict(positive=sum(flags),observed=len(flags))
    return dict(start=rows[0]["seconds"], end=rows[-1]["seconds"], samples=len(rows),
                sampledXZ=round(walked,2), displacementXZ=round(net,2),
                displacementRatio=round(net/walked,3) if walked else None,
                farthestFromStartXZ=round(max(math.dist(xz(rows[0]),xz(r)) for r in rows),2),
                cells=len(cells), revisitedCells=len(repeats), topReturns=repeats[:5],
                chordsBetweenRevisitedCellsXZ=round(returning,2), longestReturn=longest,
                terrain=terrain, progress=progress(rows,ids), phases=dict(Counter(r["phase"] for r in rows)))


def stationary(rows):
    # Only observed, motionless scout intervals with no recorded step or
    # inventory change. Crafting, smelting and missing observations are excluded.
    start = 0
    for i in range(1,len(rows)+1):
        a = rows[start]
        if i < len(rows) and math.dist(a["position"],rows[i]["position"]) <= 2:
            continue
        part = rows[start:i]
        if len(part) >= 4 and part[-1]["seconds"] - a["seconds"] >= 15:
            p = progress(part)
            if p.get("inventoryChanges") == 0 and "steps" in p and len({r["steps"] for r in part}) == 1:
                yield dict(start=a["seconds"], end=part[-1]["seconds"], near=a["position"],
                           samples=len(part), phases=dict(Counter(r["phase"] for r in part)),
                           reportedStrategies=dict(Counter(r["strategy"] for r in part
                                                         if isinstance(r.get("strategy"),str))))
        start = i


def report(path):
    runs, breaks, meta = [], Counter(), {}
    previous = None
    partial = False
    with Path(path).open() as source:
        for n,line in enumerate(source,1):
            if not line.strip():
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError:
                if not line.endswith("\n"):
                    partial = True
                    break
                raise ValueError(f"invalid JSON at line {n}") from None
            if not isinstance(row,dict) or not isinstance(row.get("event"),str):
                raise ValueError(f"invalid event at line {n}")
            event = row["event"]
            if event in ("launch","creating","spawn"):
                if runs or event in meta:
                    raise ValueError("multiple trials")
                meta[event] = True
                for k in ("seed","version"):
                    if isinstance(row.get(k),str):
                        meta[k] = row[k]
            if event != "campaign":
                if event in ("death","shutdown","failed","verdict"):
                    breaks[event] += 1
                    previous = None
                continue
            t, pos = row.get("seconds"),row.get("position")
            if (not number(t) or t < 0 or runs and t <= runs[-1][-1]["seconds"]
                    or not isinstance(pos,list) or len(pos)!=3 or not all(map(number,pos))
                    or not isinstance(row.get("phase"),str) or not isinstance(row.get("dimension"),str)):
                raise ValueError(f"invalid or unordered campaign observation at line {n}")
            if previous:
                gap = t-previous["seconds"]
                reason = next((k for k in ("instance","dimension","respawns") if row.get(k)!=previous.get(k)), None)
                if not reason and (gap > 15 or math.dist(pos, previous["position"]) > 10*gap+8):
                    reason = "gap_or_jump"
                if reason:
                    breaks[reason] += 1
                    previous = None
            if not previous:
                runs.append([])
            runs[-1].append(row)
            previous = row
    if not runs:
        raise ValueError("no campaign observations")
    routes, searches = [], []
    for index,run in enumerate(runs):
        routes.append(dict(segment=index, dimension=run[0]["dimension"], **coverage(run)))
        for ids, group in groupby(run, key=target):
            samples = list(group)
            if ids and len(samples) >= 2:
                searches.append(dict(segment=index, lookFor=ids, **coverage(samples,ids),
                                     stationary=list(stationary(samples))))
    return dict(source=str(path),metadata=meta,partialLastLine=partial,boundaries=dict(breaks),
                segments=routes,surveys=searches)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    failed = False
    for path in parser.parse_args().logs:
        try:
            print(json.dumps(report(path),allow_nan=False))
        except (ValueError,OSError) as exc:
            print(f"{path}: {exc}",file=sys.stderr)
            failed = True
    sys.exit(int(failed))
