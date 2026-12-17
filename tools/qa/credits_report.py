"""Read isolated run audits without contacting any client. Exit 0 only for a clean winning batch."""
import argparse
from collections import Counter
import json
from pathlib import Path
import credits


def summarize(path):
    resumed = path.parent.parent.name == "resumes"
    trial = path.parents[2] if resumed else path.parent
    row = dict(run=trial.name, result="unfinished", milestones={}, deaths=0)
    if resumed:
        row["resumeAttempt"] = path.parent.name
    marks = row["milestones"]
    spawn = victory = None
    for line in path.read_text().splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            row["result"] = "invalid"
            return row
        kind = e.get("event")
        t = e.get("seconds", 0)
        row["seconds"] = t
        if kind in ("resume_launch", "resuming", "resume_start", "resumed_credits") and not resumed:
            row["result"] = "invalid"
            return row
        if kind in ("launch", "creating", "spawn", "credits") and resumed:
            row["result"] = "invalid"
            return row
        if kind in ("launch", "resume_launch"):
            row.update(instance=e["instance"], version=e["version"])
        elif kind in ("creating", "resuming"):
            row.update(seed=e["seed"], recovery=e.get("recovery", False), fastStart=e.get("fastStart",False))
        elif kind in ("spawn", "resume_start"):
            spawn = e
            if resumed and spawn.get("dimension") == credits.END:
                marks.setdefault(credits.END, t)
        elif kind == "campaign":
            row["phase"] = e.get("phase")
            row["steps"] = e.get("steps", 0)
            row["strategy"] = e.get("strategy")
            inv = e.get("inventory", {})
            for item in ("crafting_table", "wooden_pickaxe", "stone_pickaxe", "iron_ingot", "iron_pickaxe", "shield", "bucket",
                         "water_bucket", "flint_and_steel", "diamond", "diamond_pickaxe", "obsidian", "blaze_rod",
                         "ender_pearl", "ender_eye"):
                if inv.get("minecraft:"+item, 0):
                    marks.setdefault(item, t)
            if inv.get("minecraft:obsidian", 0) >= 10:
                marks.setdefault("ten_obsidian", t)
            if all(inv.get("minecraft:iron_"+piece, 0) for piece in ("helmet","chestplate","leggings","boots")):
                marks.setdefault("iron_set", t)
        elif kind == "death":
            row["deaths"] += 1
        elif kind == "dimension":
            marks.setdefault(e["dimension"], t)
        elif kind in ("credits", "resumed_credits"):
            victory = e
        elif kind == "failed":
            reason = e.get("reason", "")
            row["result"] = "interrupted" if reason.startswith("KeyboardInterrupt") else "failed"
            row["reason"] = reason[:100]
        elif kind == "shutdown" and row["result"] == "unfinished":
            row["result"] = "unverified"
            if (spawn and victory and e.get("exitCode") == 0 and victory.get("ok") is True
                    and victory.get("screen") == "win" and credits.END in marks
                    and (resumed or spawn.get("inventoryStacks") == 0) and not spawn.get("dragonKilled")
                    and not spawn.get("seenCredits") and victory.get("dragonKilled") and victory.get("seenCredits")
                    and spawn.get("playerFile") and spawn["playerFile"] == victory.get("playerFile")
                    and spawn.get("world") == victory.get("world") and victory.get("seed") == row.get("seed")):
                row["result"] = "resumed_credits" if resumed else "credits"
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", help="Filter by exact native build")
    parser.add_argument("--runs", action="store_true", help="Include per-run milestone times")
    args = parser.parse_args()
    rows = [summarize(p) for p in sorted(credits.LAB_ROOT.glob("mineagent-credits-*/run-*/audit.jsonl"))]
    rows = [r for r in rows if not args.version or r.get("version") == args.version]
    attempts = [summarize(p) for p in sorted(credits.LAB_ROOT.glob("mineagent-credits-*/run-*/resumes/*/audit.jsonl"))]
    attempts = [r for r in attempts if not args.version or r.get("version") == args.version]
    results = Counter(r["result"] for r in rows)
    report = dict(trials=len(rows), results=results,
                  milestones=Counter(m for r in rows for m in r["milestones"]))
    report["resumed"] = dict(attempts=len(attempts), results=Counter(r["result"] for r in attempts))
    if args.runs:
        report["runs"] = rows
        report["resumed"]["runs"] = attempts
    print(json.dumps(report, separators=(",", ":")))
    return 0 if rows and results["credits"] == len(rows) else 1


if __name__ == "__main__":
    raise SystemExit(main())
