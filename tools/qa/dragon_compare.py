"""Read-only sampled comparison of supplied End trials.

python3 -B tools/qa/dragon_compare.py dimension15.jsonl [candidate.jsonl ...]

Milestones are first observations at or below 150, 100 and 50 HP from
trial start. Healing can erase progress. Deltas describe observation times,
not exact hit times. Adjacent samples over 2.5s apart never imply activity.
Arrows spent are inventory decrements while alive, including crystal shots.
Head engagement requires active targeting at both ends of an interval.
Even then an arrow decrement does not establish its target or a hit.
"""
import argparse
from collections import defaultdict
import json
from pathlib import Path

from dragon_report import GAP, compact, number, summarize

PHASES = ("holding", "strafe", "approach", "landing", "takeoff", "flaming",
          "scanning", "attacking", "charging", "dying", "hover")


def counts():
    return dict(seconds=0, engagedSeconds=0, arrowsSpent=0, arrowsGained=0,
                arrowsWhileEngaged=0, loss=0, healing=0)


def analyze(rows):
    summarize(rows)  # Includes single supplied trial, timestamp and End scope checks.
    samples = [r for r in rows if r["event"] == "sample"]
    phases = defaultdict(counts)
    marks = dict.fromkeys(("25", "50", "75"))
    boss_id = last_seen = prev = None
    gap_loss = gaps = missing = stock_unknown = 0
    for r in samples:
        t = r["seconds"]
        boss = r.get("dragon") or {}
        ident, hp, phase = (boss.get(k) for k in ("id", "health", "phase"))
        if ident is not None:
            if type(ident) is not int or boss_id not in (None, ident):
                raise ValueError("Invalid or changed dragon ID")
            boss_id = ident
        if hp is not None and not 0 <= number(hp) <= 200:
            raise ValueError("Invalid boss HP")
        arrows = r.get("arrows")
        if arrows is not None and (type(arrows) is not int or arrows < 0):
            raise ValueError("Invalid arrow stock")
        alive = r["hp"] > 0 and r["screen"] != "dead"
        seen = ident is not None and hp is not None
        active = (alive and seen and r.get("targetId") == ident + 1
                  and r.get("attackState") not in (None, "", "idle"))
        label = (PHASES[phase] if seen and type(phase) is int and 0 <= phase < len(PHASES)
                 else "unknown")
        dt = t - prev["t"] if prev else 0
        connected = prev and dt <= GAP and prev["seen"] and seen
        if seen:
            if last_seen and not connected:
                gap_loss += last_seen["hp"] - hp
                gaps += 1
            for pct in marks:
                if hp <= 200 - 2 * int(pct) and marks[pct] is None:
                    marks[pct] = dict(seconds=t, priorSeconds=last_seen and last_seen["seconds"],
                                      continuous=bool(connected))
            last_seen = dict(seconds=t, hp=hp)
        else:
            missing += 1
        if prev:
            bucket = ("untracked" if not connected else
                      "unknown" if "unknown" in (label, prev["label"]) else
                      label if label == prev["label"] else "transition")
            v = phases[bucket]
            v["seconds"] += dt
            engaged = connected and active and prev["active"]
            if engaged:
                v["engagedSeconds"] += dt
            if connected:
                loss = prev["hp"] - hp
                v["loss"] += max(0, loss)
                v["healing"] += max(0, -loss)
            if (alive and prev["alive"] and dt <= GAP
                    and arrows is not None and prev["arrows"] is not None):
                spent = prev["arrows"] - arrows
                v["arrowsSpent"] += max(0, spent)
                v["arrowsGained"] += max(0, -spent)
                if engaged:
                    v["arrowsWhileEngaged"] += max(0, spent)
            else:
                stock_unknown += dt
        prev = dict(t=t, seen=seen, active=active, label=label, hp=hp, arrows=arrows, alive=alive)
    totals = {k: sum(v[k] for v in phases.values()) for k in counts()}
    return dict(bedCycle=rows[0].get("bedCycle"), samples=len(samples),
                resultRecorded=any(r["event"] == "result" for r in rows),
                start=samples[0]["seconds"], end=samples[-1]["seconds"],
                lastSeen=last_seen, trackingAtEnd=prev["seen"], missingSamples=missing,
                trackingGaps=gaps, gapNetLoss=gap_loss, firstObserved=marks,
                stockUnknownSeconds=stock_unknown, totals=totals, byPhase=dict(phases))


def compare(base, trial):
    delta = {}
    for pct, a in base["firstObserved"].items():
        b = trial["firstObserved"][pct]
        delta[pct] = b["seconds"] - a["seconds"] if a and b and a["continuous"] and b["continuous"] else None
    # Preserve absolute totals alongside changes. A shorter run can spend fewer
    # arrows simply because fewer seconds were observed in a given phase.
    phases = {}
    for label in sorted(set(base["byPhase"]) | set(trial["byPhase"])):
        before = base["byPhase"].get(label, counts())
        after = trial["byPhase"].get(label, counts())
        phases[label] = {key: after[key] - before[key] for key in counts()}
    return dict(firstObservedSecondsDelta=delta, byPhaseDelta=phases,
                sameBedMode=base["bedCycle"] is not None and base["bedCycle"] == trial["bedCycle"],
                observationSpanDelta=trial["totals"]["seconds"] - base["totals"]["seconds"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args()
    baseline = None
    for path in args.logs:
        try:
            with path.open() as f:
                report = analyze([json.loads(line) for line in f])
        except (ValueError, KeyError, TypeError, AttributeError, OSError) as exc:
            parser.error(f"{path}: {exc}")
        if baseline is None:
            baseline = report
        else:
            report["vsBaseline"] = compare(baseline, report)
        print(json.dumps(compact(dict(file=str(path), **report)), allow_nan=False))


if __name__ == "__main__":
    main()
