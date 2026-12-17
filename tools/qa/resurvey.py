"""Offline gate for fresh credits_lab or credits_streak stdout (one run per file).

Flag repeated observed survey legs with no matching inventory gain or newly
actionable environmental target. Elapsed wall time includes interruptions
up to --gap seconds between survey observations. A new gather pin or casting
site is evidence of discovery only, never proof of successful collection.
Exit 1 for stalls, 2 for unusable input. A clean result says nothing about
winning or about actions that occurred between samples.
"""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path

STRATEGIES = {"surface_forage", "survey_bank", "survey_gravel_valley", "change_bearing",
              "approach_bank", "tree_waypoint", "field_waypoint", "flank_survey"}
FOOD = set(("carrot potato baked_potato beetroot melon_slice wheat hay_block bread sweet_berries "
            "glow_berries apple mushroom_stew rabbit_stew beetroot_soup dried_kelp chicken beef "
            "porkchop mutton rabbit salmon cod cooked_chicken cooked_beef cooked_porkchop "
            "cooked_mutton cooked_rabbit cooked_salmon cooked_cod").split())
ALIASES = {"gravel": {"flint", "flint_and_steel"}, "lava": {"lava_bucket", "nether_portal"},
           "water": {"water_bucket"}, "iron_ore": {"raw_iron", "iron_ingot"},
           "deepslate_iron_ore": {"raw_iron", "iron_ingot"}}


def short(name):
    if not isinstance(name, str) or not name:
        raise ValueError("invalid identifier")
    return name.removeprefix("minecraft:")


def xyz(p):
    return isinstance(p, list) and len(p) == 3 and all(type(n) is int for n in p)


def target(hint):
    ids = hint.get("lookFor")
    if not isinstance(ids, list) or not ids or hint.get("kind") not in ("scout", "forage"):
        raise ValueError("missing survey objective")
    blocks = {short(x) for x in ids}
    if hint["kind"] == "forage":
        return "food", blocks | FOOD
    label = "timber" if all(x.endswith(("_log", "_stem")) for x in blocks) else "+".join(sorted(blocks))
    return label, blocks.union(*(ALIASES.get(x, ()) for x in blocks))


def discovery(task, wanted):
    pin = task.get("observedAt")
    if not xyz(pin):
        return None
    if task.get("kind") == "gather":
        blocks = (task.get("arguments") or {}).get("blocks", [])
        if any(short(b) in wanted for b in blocks):
            return "gather", tuple(pin)
    if task.get("kind") == "cast_obsidian" and xyz(task.get("stand")):
        if wanted.intersection({"lava", "water", "obsidian"}):
            return "casting", tuple(pin)
    return None


def analyze(lines, seconds=60, legs=8, gap=30):
    run = {"stalls": [], "samples": 0, "legs": 0, "discoveries": 0, "gains": 0}
    window = previous = boundary = None
    pins = set()
    t = -1
    spawned = False

    def close(reason):
        nonlocal window
        if window and window["legs"] >= legs and window["end"] - window["start"] >= seconds:
            window.update(seconds=round(window["end"] - window["start"], 2), endedBy=reason)
            run["stalls"].append(window)
        window = None

    for number, line in enumerate(lines, 1):
        try:
            e = json.loads(line)
            kind = e["event"]
            if kind == "series" and number == 1:
                continue
            if kind in ("resume_launch", "resuming", "resume_start", "resumed_credits"):
                raise ValueError("resumed world")
            if kind == "launch":
                if "version" in run:
                    raise ValueError("multiple launches")
                run["version"] = e["version"]
            elif kind == "creating":
                run["seed"] = str(int(e["seed"]))
            elif kind == "spawn":
                if (spawned or e["commands"] is not False or e["bonusChest"] is not False
                        or e["inventoryStacks"] != 0 or e["seenCredits"] is not False
                        or e["dragonKilled"] is not False):
                    raise ValueError("not an empty fresh spawn")
                spawned = True
            elif kind in ("death", "dimension", "failed", "shutdown", "credits"):
                close(kind)
                pins.clear()
                previous = None
                run["lastEvent"] = kind
            if kind != "campaign":
                continue
            now = e["seconds"]
            if (not spawned or type(now) not in (int, float) or not math.isfinite(now)
                    or now < 0 or now < t or type(e["steps"]) is not int):
                raise ValueError("invalid campaign sequence")
            t = now
            run["samples"] += 1
            here = (e["dimension"], e["respawns"])
            if here != boundary:
                close("world_change")
                previous = None
                pins.clear()
                boundary = here
            inv = {short(k): v for k, v in e["inventory"].items()}
            if any(type(v) is not int or v < 0 for v in inv.values()):
                raise ValueError("invalid inventory")
            if window and now - window["end"] > gap:
                close("gap")
            if window:
                wanted = window["wanted"]
                if any(inv.get(k, 0) > previous.get(k, 0) for k in wanted):
                    run["gains"] += 1
                    close("inventory_gain")
                else:
                    found = discovery(e.get("next") or {}, wanted)
                    if found and found not in pins:
                        pins.add(found)
                        run["discoveries"] += 1
                        close("new_target")
            previous = inv
            if e["phase"] != "exploring" or e.get("strategy") not in STRATEGIES:
                continue
            hint = e.get("lastNext") or e.get("next") or {}
            if hint.get("kind") not in ("scout", "forage"):
                if e["strategy"] != "surface_forage":
                    continue
                raise ValueError("unclassified surface survey")
            label, wanted = target(hint)
            if not xyz(e["destination"]) or type(e["attempts"]) is not int:
                raise ValueError("invalid survey leg")
            if window and label != window["goal"]:
                close("goal_change")
            if not window:
                window = dict(goal=label, start=t, startSteps=e["steps"], legs=0,
                              strategies=Counter(), maxNearbyMatches=0, wanted=wanted)
            key = (e["attempts"], e["destination"])
            if key != window.get("key"):
                window["key"] = key
                window["legs"] += 1
                run["legs"] += 1
                window["strategies"][e["strategy"]] += 1
            window.update(end=t, endSteps=e["steps"],
                          maxNearbyMatches=max(window["maxNearbyMatches"], hint.get("nearbyMatches", 0)))
        except (KeyError, TypeError, ValueError, AttributeError, OverflowError) as err:
            raise ValueError(f"line {number}: {err}") from err
    if not run["samples"] or "seed" not in run or "version" not in run:
        raise ValueError("missing fresh campaign evidence")
    close("end_of_log")
    for item in run["stalls"]:
        del item["key"], item["wanted"]
    return run


def summarize(paths, **settings):
    report = {"runs": [], "errors": []}
    seeds = defaultdict(set)
    for path in paths:
        try:
            with path.open() as lines:
                r = analyze(lines, **settings)
            report["runs"].append(dict(file=str(path), **r))
            for span in r["stalls"]:
                seeds[span["goal"]].add(r["seed"])
        except (OSError, ValueError) as err:
            report["errors"].append(dict(file=str(path), error=str(err)))
    report["repeatedAcrossSeeds"] = {goal: len(s) for goal, s in seeds.items() if len(s) > 1}
    return report, 2 if report["errors"] else int(bool(seeds))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", type=Path)
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--legs", type=int, default=8)
    parser.add_argument("--gap", type=int, default=30)
    args = vars(parser.parse_args())
    paths = args.pop("paths")
    if min(args.values()) < 1 or args["legs"] < 2:
        parser.error("positive thresholds and at least two legs required")
    result, code = summarize(paths, **args)
    print(json.dumps(result, indent=2))
    raise SystemExit(code)
