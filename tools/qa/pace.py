"""Offline pace diagnostics. Pass credits_lab or credits_streak stdout JSONL files.

Times are audit seconds, including startup. Milestones are first observations
(resumes may inherit inventory). Spans require matching consecutive samples,
so they are estimates, not proof of a stuck bot. A leg is a change of observed
strategy/destination in exploration. Outcome labels only describe log events.
Smelting uses current phase and next.kind. Sample span measures elapsed
time between first and last matching samples. Estimated occupied time
extends through the next campaign sample, excluding open tails. Positive
inventory changes are observations, not proof of production. Exit deltas
can include subsequent crafts. Nominal cook time assumes 10 s per requested
iron ingot in a regular furnace at 20 TPS, even for unfinished requests.
Each kit clock starts at spawn, resume_start or the first observed live sample
after death. A fragment without an opening marker uses its first live sample.
elapsedToSeconds records first observed possession or Nether presence, not
acquisition. Null means unseen. Activity costs attribute each interval to its
opening sample, omitting death, dimension and unsampled tails. The pre-stone
breakdown stops at the first observed stone pickaxe (or the final observation).
Use credits_streak --audit on the series ledger for verification. Groups rank by mean longest step plateau.
"""
import argparse
from collections import Counter, defaultdict
import json
from itertools import chain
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


def smelt_key(e):
    if e.get("phase") != "smelting":
        return None
    task = e.get("next") or {}
    if task.get("kind") != "smelt":
        return None
    args = task.get("arguments") or {}
    count = args.get("count")
    if count is not None and (type(count) is not int or count < 1):
        raise ValueError
    return e.get("steps"), args.get("input"), args.get("output"), args.get("fuel"), count


def iron_delta(before, after):
    if not all(isinstance(e.get("inventory"), dict) for e in (before, after)):
        return None
    counts = [e["inventory"].get("minecraft:iron_ingot", 0) for e in (before, after)]
    if any(type(n) is not int or n < 0 for n in counts):
        raise ValueError
    return counts[1] - counts[0]


KIT_ITEMS = ("cobblestone", "stone_pickaxe", "raw_iron", "iron_ingot", "iron_pickaxe",
             "diamond", "diamond_pickaxe")
NETHER = ("minecraft:the_nether", "the_nether")


def activity(e):
    phase = e.get("phase")
    if phase == "foraging" and e.get("action") == "combat.start_entity":
        return "hunting"
    if phase == "exploring":
        strategy = e.get("strategy")
        if strategy in ("stone_stair", "shaft_down", "change_stair_origin", "escape_stone_loop",
                        "prospect_level", "tree_waypoint", "surface_forage"):
            return strategy
        return "otherTravel"
    return phase if phase in ("gathering", "crafting", "smelting", "foraging", "eating",
                              "evading_mobs", "retrying") else "other"


class KitTiming:
    """Keep a separate inventory clock for each observed life in this attempt."""

    def __init__(self):
        self.rows = []
        self.current = self.death = self.respawns = None

    def start(self, origin, t):
        self.current = dict(origin=origin, startSeconds=t, observedThroughSeconds=t,
                            respawnDelaySeconds=None if self.death is None else round(t-self.death, 3),
                            elapsedToSeconds=dict.fromkeys((*KIT_ITEMS, "nether")),
                            estimatedSecondsByActivity=Counter(), beforeStonePickaxe=Counter())
        self.rows.append(self.current)
        self.death = None

    def observe(self, e, previous, origin):
        kind, t = e["event"], e["seconds"]
        if kind == "death":
            self.current = self.respawns = None
            self.death = t
            return
        if kind in ("spawn", "resume_start"):
            self.start("initial" if kind == "spawn" else "resumed", t)
        elif kind == "campaign":
            if e.get("phase") == "awaiting_respawn" or (e.get("health") is not None and e["health"] <= 0):
                self.current = self.respawns = None
                if self.death is None:
                    self.death = t
                return
            count = e.get("respawns")
            if count is not None and (type(count) is not int or count < 0):
                raise ValueError
            # Older or partial logs can carry a respawn counter without a
            # death event. Never count both signals for the same recovery.
            changed = count is not None and self.respawns is not None and count != self.respawns
            if self.death is not None or changed:
                self.start("postDeath", t)
            elif self.current is None:
                self.start("resumed" if origin == "resumed" else "partial", t)
            elif previous is not None and previous["seconds"] >= self.current["startSeconds"]:
                cost = t - previous["seconds"]
                label = activity(previous)
                self.current["estimatedSecondsByActivity"][label] += cost
                if self.current["elapsedToSeconds"]["stone_pickaxe"] is None:
                    self.current["beforeStonePickaxe"][label] += cost
            if count is not None:
                self.respawns = count
        elif kind != "dimension":
            return
        if self.current is None:
            return
        kit = self.current
        kit["observedThroughSeconds"] = t
        elapsed = round(t - kit["startSeconds"], 3)
        times = kit["elapsedToSeconds"]
        if e.get("dimension") in NETHER and times["nether"] is None:
            times["nether"] = elapsed
        if kind == "campaign":
            inv = e.get("inventory") or {}
            for item in KIT_ITEMS:
                n = inv.get("minecraft:" + item, 0)
                if type(n) is not int or n < 0:
                    raise ValueError
                if n and times[item] is None:
                    times[item] = elapsed

    def finish(self):
        for kit in self.rows:
            for field in ("estimatedSecondsByActivity", "beforeStonePickaxe"):
                kit[field] = {key: round(value, 3) for key, value in kit[field].most_common()}
        return self.rows


def analyze(lines, top=5):
    marks = {}
    kits = KitTiming()
    spans = {name: [] for name in ("sameSteps", "samePhase", "stationaryNavigation")}
    run = dict(origin="unknown", version="unknown", outcome="unfinished", milestones=marks,
               samples=0, deaths=0, healthLost=0, minHealth=None, drops=[], legs=0,
               repeatedLegs=[], legLimitReached=False, **spans)
    smelt = run["smelting"] = dict(batches=0, unclassifiedSamples=0, openTails=0,
                                   sampleSpanSeconds=0, estimatedOccupiedSeconds=0,
                                   ironBatches=0, unknownIronCounts=0, requestedIron=0, nominalIronSeconds=0,
                                   ironGainsWithin=0, ironGainsAtExit=0, longest=[])
    batch = None
    starts = {}
    legs = Counter()
    last_leg = previous = None
    last_time = 0
    invalid = False

    def observe_smelt(e):
        nonlocal batch
        key = smelt_key(e) if e is not None else None
        if e and e.get("phase") == "smelting" and not key:
            smelt["unclassifiedSamples"] += 1
        if batch:
            same = key == batch["key"]
            if e and batch["iron"]:
                delta = iron_delta(previous, e)
                if delta is None:
                    batch["missingInventoryPairs"] += 1
                elif same:
                    batch["ironGainsWithin"] += max(0, delta)
                else:
                    batch["exitIronDelta"] = delta
            if same:
                batch["samples"] += 1
                return
            span_sec = previous["seconds"] - batch["start"]
            estimate = e["seconds"] - batch["start"] if e else None
            batch.pop("key")
            batch.update(sampleSpanSeconds=round(span_sec, 3),
                         estimatedOccupiedSeconds=round(estimate, 3) if e else None)
            smelt["batches"] += 1
            smelt["sampleSpanSeconds"] += span_sec
            if e:
                smelt["estimatedOccupiedSeconds"] += estimate
            else:
                smelt["openTails"] += 1
            if batch["iron"]:
                smelt["ironBatches"] += 1
                smelt["unknownIronCounts"] += int(batch["count"] is None)
                smelt["requestedIron"] += batch["count"] or 0
                smelt["ironGainsWithin"] += batch["ironGainsWithin"]
                smelt["ironGainsAtExit"] += max(0, batch["exitIronDelta"] or 0)
            rank(smelt["longest"], batch, "sampleSpanSeconds", top)
            batch = None
        if key:
            step, source, output, fuel, count = key
            batch = dict(key=key, start=e["seconds"], samples=1, steps=step, input=source,
                         output=output, fuel=fuel, count=count, position=e.get("position"),
                         iron=output in ("minecraft:iron_ingot", "iron_ingot"),
                         ironGainsWithin=0, exitIronDelta=None, missingInventoryPairs=0)

    def span(name, key, event):
        old, start = starts.get(name, (None, None))
        if old != key:
            if start is not None and previous["seconds"] > start["seconds"]:
                nav = start.get("navigation") or {}
                entry = dict(start=start["seconds"], seconds=round(previous["seconds"]-start["seconds"], 3),
                             phase=start.get("phase"), steps=start.get("steps"), dimension=start.get("dimension"),
                             position=start.get("position"), reason=nav.get("lastReason"),
                             nextKind=(start.get("next") or {}).get("kind"))
                if start.get("phase") == "exploring":
                    entry.update(strategy=start.get("strategy"), destination=start.get("destination"))
                rank(spans[name], entry, "seconds", top)
            starts[name] = (key, event if key is not None else None)

    def boundary():
        nonlocal previous, last_leg
        observe_smelt(None)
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
                kits.observe(e, None, origin)
                continue

            if e.get("next") is not None and not isinstance(e["next"], dict):
                raise ValueError
            dim, phase, steps = e.get("dimension"), e.get("phase"), e.get("steps")
            if previous and (previous.get("dimension") != dim or previous.get("respawns") != e.get("respawns")):
                boundary()
            kits.observe(e, previous, origin)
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
            observe_smelt(e)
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
    smelt["nominalIronSeconds"] = smelt["requestedIron"] * 10
    for name in ("sampleSpanSeconds", "estimatedOccupiedSeconds"):
        smelt[name] = round(smelt[name], 3)
    run["kits"] = kits.finish()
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


def attempts(stream, top):
    """Separate the independent clocks in a streak without reading linked files."""
    def parse(line):
        try:
            value = json.loads(line)
            return value if isinstance(value, dict) else {}
        except (ValueError, UnicodeError):
            return {}

    first = next(stream, None)
    if first is None:
        yield analyze((), top)
        return
    if parse(first).get("event") != "series":
        yield analyze(chain((first,), stream), top)
        return

    # A launch starts a new world. Never combine health, travel or inventory
    # across worlds. The terminal summary is not an audit or a timing sample.
    pending = next(stream, None)
    ordinal = 0
    while pending is not None:
        ordinal += 1

        def world():
            nonlocal pending
            yield pending
            pending = None
            for line in stream:
                event = parse(line)
                if event.get("event") == "launch":
                    pending = line
                    break
                if set(event) == {"verifiedConsecutiveCredits", "seeds"}:
                    if next(stream, None) is not None:
                        yield line  # trailing data after a summary is invalid
                    break
                yield line

        lines = world()
        launch = parse(pending).get("event") == "launch"
        row = analyze(lines, top)
        if not launch or row["outcome"] == "invalid":
            row["outcome"] = "invalid"
            yield dict(row, ordinal=ordinal)
            return
        yield dict(row, ordinal=ordinal)


def report(paths, top=5):
    runs = []
    groups = defaultdict(list)
    for path in paths:
        with path.open("rb") as stream:
            for row in attempts(stream, top):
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
        kits = defaultdict(list)
        for row in measured:
            for kit in row["kits"]:
                kits[kit["origin"]].append(kit)
        group["kits"] = {
            key: dict(lives=len(lives), elapsedToSeconds={
                item: stats([kit["elapsedToSeconds"][item] for kit in lives
                             if kit["elapsedToSeconds"][item] is not None])
                for item in (*KIT_ITEMS, "nether")})
            for key, lives in kits.items()
        }
        for name in ("sameSteps", "samePhase", "stationaryNavigation"):
            group[name] = stats([r[name][0]["seconds"] if r[name] else 0 for r in measured])
        group["legs"] = stats([r["legs"] for r in measured])
        group["repeatVisits"] = stats([r["repeatVisits"] for r in measured if r["repeatVisits"] is not None])
        for name in ("minHealth", "healthLost", "deaths"):
            group[name] = stats([r[name] for r in measured if name == "deaths" or r["minHealth"] is not None])
        group["smelting"] = {name: stats([r["smelting"][name] for r in measured])
                             for name in ("batches", "sampleSpanSeconds", "estimatedOccupiedSeconds",
                                          "ironBatches", "requestedIron", "ironGainsWithin",
                                          "ironGainsAtExit", "openTails")}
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
