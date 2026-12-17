"""Read-only snapshots of overnight manifests or direct QA transcripts.

Run python3 -B tools/qa/fleet_progress.py [--json] [JSONL ...].
Seconds are relative to spawn or resume_start, through the last observation
of play. OPEN means no terminal evidence, not that a process is alive. Item
times are first observations (possibly inherited in a resume). A plateau is
a span of samples with unchanged step count; travel can still be productive.
Short routes report the longest observed repeat of a 3–12 block segment
with no inventory, goal or step change. This is diagnostic only.
Only an exact managed single-world audit can earn verified-win. This report
never evaluates a streak. Paths, identities, seeds and arbitrary log text
are deliberately excluded from both output formats.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import sys

LOGS = Path.home()/".cache/horizon-mineagent/logs"
LAB = Path.home()/".local/state/horizon-mineagent/credits-lab"
# Never echo labels from the transcript, even in error conditions.
LABELS = set("""
tools food combat armor iron eyes survive ranged return end stronghold fortress pearls dragon portal
gathering crafting foraging mission exploring checking_pickup smelting equipping clearing_worksite
eating casting retrying planning evading_mobs replanning awaiting_respawn reassessing waiting_for_safety
gathering_wool endgame recycling_gravel escaping packing island_departure barter trading mining navigating
move_workshop approach_herd no_dry_survey_route change_stair_origin stone_stair change_bearing prospect_level
shaft_down cut_return_step shaft_up leave_stone_stair survey_gravel_valley surface_forage approach_gravel
reach_return_step recover_footing approach_bank no_dry_forage_route tree_waypoint leave_forage_pocket
leave_sand_shelf relocate_portal leave_canopy lake_exit_blocked lava_survey_overlap deep_lake_probe
descend_bank_valley survey_bank rejoin_lake_probe leave_bank_pocket lake_search_exhausted leave_wet_bank
gather craft scout smelt clear_worksite eat forage cast_obsidian escape build_portal enter_portal
speedcast speedcasting water_search lava_search obsidian_search enter_end end_portal find_fountain hunt_enderman prepare_rest approach_field
""".split())
ITEMS = dict(stone="stone_pickaxe", shield="shield", iron="iron_ingot",
             water="water_bucket", ignition="flint_and_steel", diamond="diamond_pickaxe",
             obsidian="obsidian", rods="blaze_rod", pearls="ender_pearl", eyes="ender_eye")
WORLDS = {"minecraft:the_nether":"nether", "minecraft:the_end":"end",
          "the_nether":"nether", "the_end":"end"}
START = {"launch", "resume_launch"}
CLOCK = {"spawn", "resume_start"}
STOP = {"failed", "shutdown", "credits", "resumed_credits"}


def natural(n):
    return n if type(n) is int and 0 <= n <= 10**9 else 0


def label(value):
    return value if isinstance(value, str) and value in LABELS else "other"


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError
    return obj


def verified(directory, digest):
    """Use the existing read-only single-world verifier, never its series audit."""
    try:
        import credits_streak as streak
        game = Path(directory)
        if (game.parent.parent != LAB or game.resolve() != game or not game.name.startswith("run-")
                or game.parent.name not in streak.credits.ISOLATED):
            return False
        config = json.loads(streak.credits_resume.regular(game/"config.json").read_bytes(),
                            object_pairs_hook=unique)
        series, index = config.pop("series"), config.pop("ordinal")
        if (config.pop("inherited") is not None or not natural(index) or index > streak.REQUIRED
                or not series.startswith("streak-") or config["instance"] != game.parent.name):
            return False
        streak.validate_policy(config)
        audit = streak.credits_resume.regular(game/"audit.jsonl")
        if hashlib.sha256(audit.read_bytes()).digest() != digest:
            return False
        streak.verify(game, config, series, index, set())
        return True
    except Exception:
        return False


class ShortRoutes:
    """Recognize A→B→A→B→A from observed feet, never planned waypoints.

    Keep just 16 distinct recent cells and at most 120 candidate pairs.
    Intermediate samples may deviate one diagonal block from the segment.
    A wide detour or a change of objective starts a new observation.
    """
    def __init__(self):
        self.reset()

    def reset(self):
        self.points = {}
        self.pairs = {}
        self.key = self.last = None

    @staticmethod
    def near(a, b, p):
        delta = tuple(y-x for x, y in zip(a, b))
        offset = tuple(y-x for x, y in zip(a, p))
        length2 = sum(v*v for v in delta)
        along = min(length2, max(0, sum(v*w for v, w in zip(delta, offset))))
        return sum((v*length2 - w*along)**2 for v, w in zip(offset, delta)) <= 2*length2**2

    def observe(self, r, dt, goal, stock, report):
        pos = r.get("position")
        if (r.get("phase") not in {"exploring", "mission", "retrying", "foraging"}
                or goal.get("kind") not in ("scout", "forage")
                or not isinstance(pos, list) or len(pos) != 3
                or any(type(v) is not int for v in pos) or not isinstance(r.get("inventory"), dict)
                or type(r.get("steps")) is not int or type(r.get("attempts")) is not int):
            self.reset()
            return
        p = tuple(pos)
        attempts = report["attempts"]
        key = (r.get("dimension"), r["steps"], r.get("respawns"), report["stage"],
               goal["kind"], goal.get("lookFor"), stock)
        # Typical movement samples are 1–3 seconds apart. Do not bridge
        # unobserved gaps, even when the same island reappears afterward.
        if self.key != key or dt - self.last[0] > 15 or attempts < self.last[1]:
            self.points.clear()
            self.pairs.clear()
        self.key, self.last = key, (dt, attempts)
        if self.points and next(reversed(self.points)) == p:
            return
        self.points.pop(p, None)
        if len(self.points) >= 16:
            del self.points[next(iter(self.points))]
        self.points[p] = self.last
        for a, b in list(self.pairs):
            if a not in self.points or b not in self.points or not self.near(a, b, p):
                del self.pairs[a, b]
                continue
            start, base, legs, previous = self.pairs[a, b]
            if p not in (a, b) or previous == p:
                continue
            legs += 1
            self.pairs[a, b] = start, base, legs, p
            if legs < 4 or legs % 2 or attempts - base < 4 or dt <= start:
                continue
            duration = round(dt-start, 2)
            if duration > (report.get("shortRoute") or {}).get("seconds", 0):
                report["shortRoute"] = dict(seconds=duration, roundTrips=legs//2,
                    blocks=round(sum((x-y)**2 for x,y in zip(a,b))**0.5, 1),
                    retries=attempts-base, stage=report["stage"], lastReturnSeconds=dt)
        for a, (start, base) in self.points.items():
            if (p, a) in self.pairs or (a, p) in self.pairs:
                continue
            if (9 <= sum((x-y)**2 for x, y in zip(a, p)) <= 144
                    and all(self.near(a, p, q) for q, (t, _) in self.points.items() if t > start)):
                self.pairs[a, p] = start, base, 1, p


class Attempt:
    def __init__(self, tag):
        self.data = dict(id=tag, stage="-", phase="-", steps=0, attempts=0, activeSeconds=0,
                         deaths=0, lakeLegs=0, lakeStalls=0, milestones={}, peak={},
                         plateauSeconds=0, currentRetries=0, currentAction="-",
                         longestSeconds=0, bottleneck="-", retries=0)
        self.digest = hashlib.sha256()
        self.events = Counter()
        self.start = self.last = self.anchor = self.directory = None
        self.cost = Counter()
        self.supplied = self.resumed = self.invalid = False
        self.last_event = None
        self.supplied_result = None
        self.routes = ShortRoutes()

    def add(self, r, line):
        key = r.get("event", "")
        self.digest.update(line)
        self.events[key] += 1
        self.last_event = key
        self.supplied |= r.get("supplied") is True
        self.resumed |= key in {"resume_launch", "resuming", "resume_start", "resumed_credits"}
        if key == "launch":
            self.directory = r.get("directory")
        if key == "failed" and r.get("reason") == "KeyboardInterrupt: SIGTERM":
            self.data["failure"] = "terminated"
        if key == "shutdown" and r.get("exitCode") != 0:
            self.data["failure"] = "shutdown"
        if self.supplied and key not in START | CLOCK | {"campaign"}:
            if key in {"verdict", "diagnostic"} and type(r.get("passed")) is bool:
                self.supplied_result = "supplied-pass" if r["passed"] else "failed"
            return
        t = r.get("seconds")
        if type(t) not in (float, int) or not 0 <= t < 10**8 or (self.last is not None and t < self.last):
            self.invalid = True
            return
        self.last = t
        if key in CLOCK or (key == "campaign" and self.start is None):
            if self.start is not None:
                self.invalid = True
            self.start = t
        d = self.data
        if self.start is None or key in STOP:
            return
        dt = round(t - self.start, 2)
        d["activeSeconds"] = dt
        marks = d["milestones"]
        dimension = WORLDS.get(r.get("dimension"))
        if dimension:
            marks.setdefault(dimension, dt)
        if key in {"death", "dimension"}:
            self.anchor = None
            self.routes = ShortRoutes()
            d.update(plateauSeconds=0, currentRetries=0, currentAction="-")
            d["deaths"] += int(key == "death")
        if key != "campaign":
            return
        stock = {k.removeprefix("minecraft:"):natural(v)
                 for k, v in (r.get("inventory") or {}).items()}
        if any(v and (k.endswith(("_log", "_planks")) or k in {"crimson_stem", "warped_stem"})
               for k, v in stock.items()):
            marks.setdefault("wood", dt)
        for name, item in ITEMS.items():
            if n := stock.get(item):
                marks.setdefault(name, dt)
                if name in ("obsidian", "rods", "pearls", "eyes"):
                    d["peak"][name] = max(d["peak"].get(name, 0), n)
        if sum(stock.get(k, 0) for k in ("bucket", "water_bucket", "lava_bucket")) >= 2:
            marks.setdefault("buckets", dt)
        if all(stock.get(k) for k in ("bucket", "water_bucket", "flint_and_steel")):
            marks.setdefault("castKit", dt)
        if stock.get("obsidian", 0) >= 10:
            marks.setdefault("frameStock", dt)
        plan = r.get("planSnapshot") or r.get("previousPlanSnapshot") or {}
        goal = r.get("next") or r.get("lastNext") or {}
        action = goal.get("kind")
        stage = plan.get("stage")
        if action in {"fortress", "barter", "enter_portal", "build_portal", "stronghold", "enter_end"}:
            stage = action
        elif action == "speedcast":
            stage = action
            marks.setdefault("castAttempt", dt)
        elif action == "scout" and stage == "eyes" and isinstance(goal.get("lookFor"), list):
            # The eyes planner also prepares portal materials in the Overworld.
            for resource in ("obsidian", "lava", "water"):
                if resource in goal["lookFor"]:
                    stage = resource + "_search"
                    break
        if stage == "stronghold":
            marks.setdefault("strongholdSearch", dt)
        if stage or action:
            d["stage"] = label(stage or action)
        d.update(phase=label(r.get("phase")), attempts=natural(r.get("attempts")),
                 lakeLegs=natural(r.get("lakeLegs")), lakeStalls=natural(r.get("lakeStalls")))
        self.routes.observe(r, dt, goal, stock, d)
        steps = natural(r.get("steps"))
        if self.anchor is None or steps != d["steps"]:
            self.anchor = (dt, d["attempts"])
            self.cost.clear()
        else:
            self.cost[self.previous] += dt - self.previous_time
        self.previous = label(r.get("strategy") if d["phase"] in ("exploring", "retrying")
                              and r.get("strategy") else action if d["phase"] == "endgame" else d["phase"])
        self.previous_time = dt
        d.update(steps=steps, plateauSeconds=round(dt-self.anchor[0], 2),
                 currentRetries=max(0, d["attempts"]-self.anchor[1]), currentAction=self.previous)
        if d["plateauSeconds"] > d["longestSeconds"]:
            d.update(longestSeconds=d["plateauSeconds"], bottleneck=self.cost.most_common(1)[0][0],
                     retries=d["currentRetries"])

    def finish(self):
        e = self.events
        origin = ("supplied" if self.supplied else "resume" if self.resumed else
                  "fresh" if e["launch"] and e["creating"] and e["spawn"] else "unknown")
        if self.invalid:
            result = "invalid"
        elif e["failed"] or e["rejected_input"] or "failure" in self.data:
            result = "failed"
        elif self.supplied_result:
            result = self.supplied_result
        elif e["credits"] or e["resumed_credits"]:
            result = ("verified-win" if origin == "fresh" and self.last_event == "shutdown"
                      and not self.data.get("partialTail")
                      and verified(self.directory, self.digest.digest()) else "unverified-credits")
        else:
            result = "closed" if e["shutdown"] else "open"
        return dict(self.data, origin=origin, result=result)


def snapshot(path, tag, manifest=True):
    """Read one physical file at a time, ignoring a partial writer tail."""
    current, ordinal, found = None, 0, False
    try:
        if not path.is_file():
            raise OSError
        with path.open("rb") as stream:
            for line in stream:
                if not line.endswith(b"\n"):
                    if current:
                        current.data["partialTail"] = True
                    break
                row = json.loads(line, object_pairs_hook=unique)
                key = row.get("event")
                if manifest and key is None and "transcript" in row and not current:
                    child, seq = Path(row["transcript"]), natural(row.get("series"))
                    sub = f"{tag}.{seq}"
                    if (not seq or child.parent.parent != LAB or not child.parent.name.startswith("overnight-")
                            or child.name != f"series-{seq}.jsonl" or child.resolve() != child):
                        yield dict(id=sub, result="invalid")
                    else:
                        yield from snapshot(child, sub, False)
                    found = True
                    continue
                if (key == "series" and current is None or key == "exhausted" and manifest
                        or key is None and set(row) == {"verifiedConsecutiveCredits", "seeds"}):
                    continue
                if not key:
                    if manifest and ("result" in row or "retirement" in row):
                        continue
                    raise ValueError
                if key in START and current:
                    yield current.finish()
                    current = None
                if current is None:
                    found = True
                    ordinal += 1
                    current = Attempt(f"{tag}/{ordinal}")
                current.add(row, line)
    except (OSError, AttributeError, TypeError, ValueError, RecursionError, RuntimeError, OverflowError):
        if current:
            current.invalid = True
        else:
            yield dict(id=tag, result="invalid")
            return
    if current:
        yield current.finish()
    elif not found:
        yield dict(id=tag, result="empty")


def report(paths):
    for i, path in enumerate(paths, 1):
        match = re.fullmatch(r"overnight-([0-9]{1,4})\.jsonl", path.name)
        tag = "O"+match[1] if match else f"input{i}"
        yield from snapshot(path, tag)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("files", nargs="*", type=Path)
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args(argv)
    paths = args.files or sorted(LOGS.glob("overnight-*.jsonl"),
                                 key=lambda p:(len(p.name), p.name))
    rows = list(report(paths))
    if args.json:
        print(json.dumps(rows, allow_nan=False))
    else:
        print("Lane.series/world  Origin  Outcome  Active(s)  Stage/phase  Steps/attempts  "
              "Lake legs/stalls  Current plateau(s)/retries  Longest plateau(s)/retries  Repeated route(s)/round trips/span  First observed(s) [peak]")
        for d in rows:
            if "origin" not in d:
                print(d["id"], d["result"])
                continue
            times = " ".join(f"{k}={v:g}" + (f"[{d['peak'][k]}]" if k in d["peak"] else "")
                             for k, v in sorted(d["milestones"].items(), key=lambda x:x[1]))
            result = d['result'] + ("/"+d['failure'] if "failure" in d else "")
            repeated = "-"
            if loop := d.get("shortRoute"):
                repeated = (f"{loop['stage']}={loop['seconds']:g}/{loop['roundTrips']}/"
                            f"{loop['blocks']:g}blocks@{loop['lastReturnSeconds']:g}s")
            print(f"{d['id']}  {d['origin']}  {result}  {d['activeSeconds']:g}  "
                  f"{d['stage']}/{d['phase']}  {d['steps']}/{d['attempts']}  "
                  f"{d['lakeLegs']}/{d['lakeStalls']}  "
                  f"{d['currentAction']}={d['plateauSeconds']:g}/{d['currentRetries']}  "
                  f"{d['bottleneck']}={d['longestSeconds']:g}/{d['retries']}  {repeated}  {times}")
    return int(not rows or any(d["result"] == "invalid" for d in rows))


if __name__ == "__main__":
    sys.exit(main())
