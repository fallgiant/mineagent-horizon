"""Offline pace diagnostics. Pass one credits_lab JSONL file per attempt.

Times are audit seconds, including startup. Milestones are first observations
(resumes may inherit inventory). Spans require matching consecutive samples,
so they are estimates, not proof of a stuck bot. A leg is a change of observed
strategy/destination in exploration. Outcome labels only describe log events.
Use credits_report for verification. Groups rank by mean longest step plateau.
"""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path

ITEMS = ("crafting_table stone_pickaxe iron_ingot iron_pickaxe shield bucket "
         "water_bucket flint_and_steel diamond diamond_pickaxe obsidian blaze_rod "
         "ender_pearl ender_eye").split()
LEG_LIMIT = 4096


def rank(rows, entry, field, limit):
    rows.append(entry)
    rows.sort(key=lambda row: -row[field])
    del rows[limit:]


def analyze(lines, top=5):
    marks = {}
    spans = {name: [] for name in ("sameSteps", "samePhase", "stationaryNavigation")}
    run = dict(origin="unknown", version="unknown", outcome="unfinished", milestones=marks,
               samples=0, deaths=0, healthLost=0, minHealth=None, drops=[], legs=0,
               repeatedLegs=[], legLimitReached=False, **spans)
    starts = {}
    legs = Counter()
    last_leg = previous = None
    last_time = 0
    invalid = False

    def span(name, key, event):
        old, start = starts.get(name, (None, None))
        if old != key:
            if start is not None and previous["seconds"] > start["seconds"]:
                nav = start.get("navigation") or {}
                entry = dict(start=start["seconds"], seconds=round(previous["seconds"]-start["seconds"], 3),
                             phase=start.get("phase"), steps=start.get("steps"), dimension=start.get("dimension"),
                             position=start.get("position"), strategy=start.get("strategy"),
                             destination=start.get("destination"), reason=nav.get("lastReason"))
                rank(spans[name], entry, "seconds", top)
            starts[name] = (key, event if key is not None else None)

    def boundary():
        nonlocal previous, last_leg
        for name in spans:
            span(name, None, None)
        previous = last_leg = None

    for number, line in enumerate(lines, 1):
        try:
            e = json.loads(line)
            kind, t = e["event"], e["seconds"]
            if not isinstance(kind, str) or not math.isfinite(t) or t < last_time:
                raise ValueError
            last_time = t
            if kind in ("launch", "resume_launch") and number != 1:
                raise ValueError
            if kind in ("launch", "creating", "spawn", "credits"):
                origin = "fresh"
            elif kind in ("resume_launch", "resuming", "resume_start", "resumed_credits"):
                origin = "resumed"
            else:
                origin = run["origin"]
            if run["origin"] not in ("unknown", origin):
                raise ValueError
            run["origin"] = origin
            if kind in ("launch", "resume_launch"):
                run["version"] = str(e["version"])
            elif kind in ("creating", "resuming"):
                run["seed"] = e.get("seed")
            elif kind in ("death", "dimension", "resume_start"):
                boundary()
                if kind == "death":
                    run["deaths"] += 1
                elif e.get("dimension"):
                    marks.setdefault(e["dimension"], t)
            elif kind == "failed":
                run.update(outcome="failed", reason=str(e.get("reason", ""))[:200])
            elif kind in ("credits", "resumed_credits"):
                marks.setdefault(kind, t)
            elif kind == "shutdown" and run["outcome"] != "failed":
                run["outcome"] = "shutdown" if e.get("exitCode") == 0 else "abnormal_shutdown"
            if kind != "campaign":
                continue

            dim, phase, steps = e.get("dimension"), e.get("phase"), e.get("steps")
            if previous and (previous.get("dimension") != dim or previous.get("respawns") != e.get("respawns")):
                boundary()
            inv = e.get("inventory") or {}
            for item in ITEMS:
                if inv.get("minecraft:"+item, 0) > 0:
                    marks.setdefault(item, t)
            if all(inv.get("minecraft:iron_"+piece, 0) > 0 for piece in ("helmet", "chestplate", "leggings", "boots")):
                marks.setdefault("iron_set", t)
            hp = e.get("health")
            if hp is not None:
                if not math.isfinite(hp):
                    raise ValueError
                if run["minHealth"] is None or hp < run["minHealth"]:
                    run["minHealth"] = hp
                before = previous and previous.get("health")
                if before is not None and hp < before:
                    run["healthLost"] += before-hp
                    rank(run["drops"], dict(seconds=t, loss=round(before-hp, 3), health=hp,
                         phase=phase, position=e.get("position"), dimension=dim), "loss", top)

            nav, pos = e.get("navigation") or {}, e.get("position")
            moving = nav.get("state") not in (None, "idle", "finished") and pos is not None
            leg = None
            if phase == "exploring" and e.get("destination") is not None:
                leg = (dim, e.get("strategy"), tuple(e["destination"]))
                hash(leg)
            span("sameSteps", steps, e)
            span("samePhase", phase, e)
            span("stationaryNavigation", (pos, steps, phase, nav.get("index"), nav.get("blocksBroken"))
                 if moving else None, e)
            if leg is not None and leg != last_leg:
                run["legs"] += 1
                if leg in legs or len(legs) < LEG_LIMIT:
                    legs[leg] += 1
                else:
                    run["legLimitReached"] = True
                last_leg = leg
            run["samples"] += 1
            previous = e
        except (ValueError, KeyError, TypeError, AttributeError, OverflowError):
            invalid = True
            run["invalidLine"] = number
            break
    boundary()
    if invalid:
        run["outcome"] = "invalid"
    run["seconds"] = last_time
    run["repeatVisits"] = None if run["legLimitReached"] else run["legs"]-len(legs)
    run["healthLost"] = round(run["healthLost"], 3)
    strategies = Counter()
    for (_, strategy, _), visits in legs.items():
        strategies[strategy] += visits
    run["legsByStrategy"] = [dict(strategy=s, legs=n) for s, n in strategies.most_common(top)]
    run["repeatedLegs"] = [dict(dimension=d, strategy=s, destination=p, visits=n)
                           for (d, s, p), n in legs.most_common(top) if n > 1]
    return run


def report(paths, top=5):
    runs = []
    groups = defaultdict(list)
    for path in paths:
        with path.open("rb") as stream:
            row = analyze(stream, top)
        row["path"] = str(path)
        runs.append(row)
        groups[row["origin"], row["outcome"], row["version"]].append(row)

    def stats(values):
        return dict(count=len(values), mean=round(sum(values)/len(values), 3) if values else None)

    summary = []
    for (origin, outcome, version), rows in groups.items():
        measured = [r for r in rows if r["samples"] and outcome != "invalid"]
        marks = defaultdict(list)
        for row in rows:
            if outcome != "invalid":
                for name, t in row["milestones"].items():
                    marks[name].append(t)
        group = dict(origin=origin, outcome=outcome, version=version, runs=len(rows),
                     milestones={name: stats(times) for name, times in marks.items()})
        for name in ("sameSteps", "samePhase", "stationaryNavigation"):
            group[name] = stats([r[name][0]["seconds"] if r[name] else 0 for r in measured])
        group["legs"] = stats([r["legs"] for r in measured])
        group["repeatVisits"] = stats([r["repeatVisits"] for r in measured if r["repeatVisits"] is not None])
        for name in ("minHealth", "healthLost", "deaths"):
            group[name] = stats([r[name] for r in measured if name == "deaths" or r["minHealth"] is not None])
        summary.append(group)
    summary.sort(key=lambda g: (g["origin"], g["outcome"], -(g["sameSteps"]["mean"] or 0)))
    return dict(groups=summary, runs=runs)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", type=Path, nargs="+")
    parser.add_argument("--top", type=int, default=5, help="ranked entries per metric per attempt")
    args = parser.parse_args()
    if args.top < 1:
        parser.error("--top must be positive")
    print(json.dumps(report(args.paths, args.top), indent=2, allow_nan=False))
