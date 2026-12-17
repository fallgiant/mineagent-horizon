"""Offline comparison of managed credits_lab attempts. No game or network access.

python3 -B tools/qa/survival_report.py --runs
python3 -B tools/qa/survival_report.py --version BUILD --require-fresh-seeds 3

Times start at spawn/resume_start. Medians include only attempts observing
the milestone. Counts and outcomes include censored and failed attempts.
First resume inventory is a baseline, never a new acquisition. Stalls are
observational estimates. Win verification trusts the local recorder and save.
The optional gate requires EVERY selected fresh attempt to win in one cohort,
with at least N different seeds. It cannot establish out-of-sample reliability.
"""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import re
from statistics import median

import credits
import credits_report
import credits_resume as resume
import pace
from credits import check

COHORT = ("origin", "version", "difficulty", "recovery", "fastStart", "budgetSeconds")


def natural(n):
    return type(n) is int and n >= 0


def verify_win(path, events, config, run):
    """Additional checks beyond the lightweight credits_report marker test."""
    resumed = run["origin"] == "resumed"
    game = path.parents[2] if resumed else path.parent
    launch, create = events[:2]
    victory, shutdown = events[-2:]
    kinds = [e["event"] for e in events]
    first = kinds.index("resume_start" if resumed else "spawn")
    start = events[first]
    middle = events[first+1:-2]
    check(kinds[:2] == (["resume_launch","resuming"] if resumed else ["launch","creating"])
          and kinds[-2:] == ["resumed_credits" if resumed else "credits","shutdown"]
          and all(k == "dimension" for k in kinds[2:first])
          and all(e["event"] in ("dimension","campaign","death") or resume.passive_trace(e)
                  for e in middle)
          and any(e["event"] == "campaign" for e in middle), "Invalid audit order")
    check((resumed and start["dimension"] == credits.END) or
          any(e["event"] == "dimension" and e["dimension"] == credits.END for e in middle),
          "No End entry after spawn")
    check(natural(shutdown["exitCode"]) and shutdown["exitCode"] == 0
          and natural(victory["inputSeq"]) and victory["inputSeq"] > 0
          and natural(victory["eventSeq"]) and victory["eventSeq"] > 0
          and natural(victory["respawns"]) and victory["respawns"] == run["deaths"]
          and victory["respawns"] <= (3 if run["recovery"] else 0)
          and all(e.get("screen") not in ("creative","gamemode-switcher")
                  and not e.get("creativeSeen") for e in middle), "Missing or unsafe campaign evidence")
    check(game.resolve() == game and launch["directory"] == str(game)
          and re.fullmatch(r"run-[a-z0-9_]{8}", game.name)
          and game.parent.name == config["instance"] in credits.ISOLATED
          and all(e["instance"] == config["instance"] for e in events)
          and config["version"] == launch["version"] and natural(config["seconds"])
          and config["seconds"] > 0 and re.fullmatch(r"native-7ec3f5b-[0-9a-f]+",launch["version"])
          and 0 < int(create["seed"]) < 2**63 and config["seed"] in (None,int(create["seed"]))
          and re.fullmatch(r"Credits_[0-9a-f]{20}",create["world"])
          and start["world"] == create["world"] == victory["world"]
          and start["playerFile"] == resume.profile("Player"), "Changed build, seed or identity")
    for e in (start,victory):
        check(e["difficulty"] == run["difficulty"] and e["commands"] is False and e["bonusChest"] is False
              and natural(e["inventoryStacks"]) and natural(e["ticks"]) and e["seenCredits"] is (e is victory)
              and e["dragonKilled"] is (e is victory), "Invalid world evidence")
    check(victory["ticks"] > start["ticks"] and victory["recovery"] is run["recovery"],
          "Inconsistent campaign history")
    owner = resume.profile(f"CreditsQA{game.parent.name[-1]}")
    if resumed:
        index = int(path.parent.name)
        previous = game if index == 1 else game/"resumes"/f"{index-1:04}"
        policy = config["inherited"]
        check(index >= 1 and index == launch["attempt"] and launch["evidence"] == str(path.parent)
              and natural(create["priorRespawns"]) and create["priorRespawns"] == policy["used"]
              and create["priorRespawns"] + victory["respawns"] <= (3 if run["recovery"] else 0)
              and config["resume"] == str(game) and policy["world"] == create["world"]
              and policy["seed"] == int(create["seed"]) and policy["ownerFile"] == owner
              and start["profile"] == victory["profile"] == owner
              and launch["previous"] == {name:resume.digest(previous/name)
                  for name in ("audit.jsonl","client.log","config.json")}, "Broken resume link")
    else:
        policy = config
        check(not config.get("resume") and not config.get("inherited") and start["ticks"] <= 1200
              and start["inventoryStacks"] == 0, "Not a fresh start")
    check(policy.get("recovery",False) is run["recovery"]
          and policy.get("fastStart" if resumed else "fast_start",False) is run["fastStart"],
          "Changed policy")
    root = game/"saves"/start["world"]
    check(root.resolve() == root and root.is_dir(), "Missing retained world")
    # Horizon can adopt the named profile at first shutdown, preserving both
    # records. Require the named owner to have seen credits in that case.
    link = dict(ownerFile=owner,playerFile=start["playerFile"]) if resumed or (
        root/"players/data"/owner).exists() else None
    saved = credits.persisted(root, int(create["seed"]), won=True, resume=link)
    check(saved["ticks"] >= victory["ticks"] and saved["difficulty"] == run["difficulty"]
          and saved["playerFile"] == victory["playerFile"], "Save predates or differs from win")


def context(e):
    nav = e.get("navigation") or {}
    job = e.get("jobFailure") or {}
    return dict(phase=e.get("phase"), steps=e.get("steps"), strategy=e.get("strategy"),
                position=e.get("position"), dimension=e.get("dimension"), food=e.get("food"),
                health=e.get("health"), inventory=e.get("inventory"), lastPhase=e.get("lastPhase"),
                navigation=nav.get("lastReason"), jobFailure=job.get("error") or job.get("reason"),
                next=e.get("next") or e.get("lastNext"))


def attempt(path):
    resumed = path.parent.parent.name == "resumes"
    row = dict(path=str(path), origin="resumed" if resumed else "fresh", result="invalid",
               milestones={}, baseline=[], version=None, seed=None)
    try:
        config = json.loads((path.parent/"config.json").read_bytes())
        if isinstance(config.get("version"), str):
            row["version"] = config["version"]
        lines = path.read_bytes().splitlines()
        events = [json.loads(line) for line in lines]
        check(isinstance(events[0]["version"],str), "Unknown build")
        check(events[0]["version"] == row["version"], "Audit build differs from config")
        check(natural(config["seconds"]), "Invalid time budget")
        row["budgetSeconds"] = config["seconds"]
        p = pace.analyze(lines, top=1)
        check(p["outcome"] != "invalid" and p["origin"] == row["origin"]
              and all(type(e["seconds"]) in (int,float) and math.isfinite(e["seconds"]) for e in events),
              "Invalid attempt type or time ordering")
        summary = credits_report.summarize(path)
        check(summary["result"] != "invalid" and summary["seconds"] == p["seconds"],
              "Audit invalid or changed while reading")
        check(p.get("seed") is None or (isinstance(p["seed"],str)
              and str(int(p["seed"])) == p["seed"] and 0 < int(p["seed"]) < 2**63), "Invalid seed")
        row.update(duration=p["seconds"], seed=p.get("seed"), deaths=p["deaths"], samples=p["samples"],
                   reason=summary.get("reason"), deathCauses=[e.get("cause") for e in events if e["event"]=="death"])
        create = next((e for e in events if e["event"] in ("creating","resuming")), {})
        start = next((e for e in events if e["event"] in ("spawn","resume_start")), {})
        check(start.get("difficulty") in (None,"normal","easy","hard")
              and type(create.get("recovery",False)) is bool and type(create.get("fastStart",False)) is bool,
              "Invalid survival policy")
        row.update(world=create.get("world"), difficulty=start.get("difficulty"),
                   recovery=create.get("recovery",False), fastStart=create.get("fastStart",False))
        samples = [e for e in events if e["event"]=="campaign"]
        if samples:
            check(all(isinstance(e.get("inventory"), dict)
                      and all(natural(n) for n in e["inventory"].values()) for e in samples),
                  "Invalid inventory observation")
            check(start and samples[0]["seconds"] >= start["seconds"], "No spawn before samples")
            row["last"] = context(samples[-1])
            row["baselineInventory"] = samples[0].get("inventory") if resumed else {}
            row["plateaus"] = {}
            for kind in ("sameSteps","stationaryNavigation"):
                if p[kind]:
                    span = p[kind][0]
                    snapshot = next(e for e in samples if e["seconds"] == span["start"])
                    row["plateaus"][kind] = dict(seconds=span["seconds"], context=context(snapshot),
                                                start=round(span["start"]-start["seconds"],3))
            for key,t in p["milestones"].items():
                if key in ("credits","resumed_credits") or t < start["seconds"]:
                    continue
                if resumed and t <= samples[0]["seconds"]:
                    row["baseline"].append(key)
                else:
                    row["milestones"][key] = round(t-start["seconds"],3)
        result = summary["result"]
        if result in ("credits","resumed_credits"):
            row["result"] = "unverified"
            verify_win(path,events,config,row)
            row["milestones"][result] = round(events[-2]["seconds"]-start["seconds"],3)
        row["result"] = result
    except (OSError, EOFError, ValueError, KeyError, TypeError, AttributeError,
            IndexError, RuntimeError, OverflowError, StopIteration) as exc:
        row["reason"] = f"{type(exc).__name__}: {exc}"[:220]
    return row


def stats(rows):
    times = defaultdict(list)
    for r in rows:
        if r["result"] != "invalid":
            for key,t in r["milestones"].items():
                times[key].append(t)
    plateaus = [r["plateaus"]["sameSteps"]["seconds"] for r in rows
                if r["result"] != "invalid" and "sameSteps" in r.get("plateaus", {})]
    return dict(attempts=len(rows), results=Counter(r["result"] for r in rows),
                longestStepPlateauSeconds=max(plateaus,default=None),
                baseline=Counter(k for r in rows for k in r["baseline"]),
                milestones={k:dict(observed=len(ts),medianSeconds=round(median(ts),3))
                            for k,ts in sorted(times.items())})


def report(root, version=None, include_runs=False, required=2):
    paths = sorted([*root.glob("mineagent-credits-*/run-*/audit.jsonl"),
                    *root.glob("mineagent-credits-*/run-*/resumes/*/audit.jsonl")])
    rows = [attempt(p) for p in paths]
    if version:
        rows = [r for r in rows if r["version"] == version]
    groups = defaultdict(list)
    for r in rows:
        groups[tuple(r.get(k) for k in COHORT)].append(r)
    summary = []
    for key, members in groups.items():
        seeds = defaultdict(list)
        for r in members:
            seeds[r["seed"]].append(r)
        summary.append(dict(zip(COHORT,key), **stats(members),
                            seeds=[dict(seed=s,**stats(rs)) for s,rs in seeds.items()]))
    fresh = [r for r in rows if r["origin"]=="fresh"]
    wins = [r for r in fresh if r["result"]=="credits"]
    unique = len({r["seed"] for r in wins})
    passed = (len(wins) == len(fresh) == len({r["world"] for r in wins}) and unique >= required
              and len([g for g in summary if g["origin"]=="fresh"]) == 1)
    result = dict(fresh=stats(fresh), resumed=stats([r for r in rows if r["origin"]=="resumed"]),
                  cohorts=summary, repeatedFreshWins=dict(passed=passed, minimumSeeds=required,
                  verifiedAttempts=len(wins), distinctWinningSeeds=unique))
    if include_runs:
        result["runs"] = rows
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version")
    parser.add_argument("--runs", action="store_true")
    parser.add_argument("--require-fresh-seeds", type=int)
    args = parser.parse_args()
    if args.require_fresh_seeds is not None and args.require_fresh_seeds < 2:
        parser.error("require at least two distinct seeds")
    data = report(credits.LAB_ROOT,args.version,args.runs,args.require_fresh_seeds or 2)
    print(json.dumps(data,allow_nan=False))
    return int(bool(args.require_fresh_seeds) and not data["repeatedFreshWins"]["passed"])


if __name__=="__main__":
    raise SystemExit(main())
