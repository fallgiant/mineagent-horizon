"""Profile MineAgent campaign JSONL samples and session peak changes offline.

python3 -B tools/qa/timing.py ~/.cache/horizon-mineagent/logs/series-15.jsonl
Pass --json for all groups, reset boundaries and bracketed record changes.
The adapter reports the last completed tick and independent running maxima.
Credits samples occur on state changes or heartbeat, not once per game tick.
A record can only be bracketed by two samples. Matching endpoints cannot
establish what ran between them. Times are agent costs, not rendered FPS.
"""
import argparse
from collections import defaultdict
import json
import math
from pathlib import Path
from statistics import median
import sys

METRICS = ("snapshotUs", "brainUs", "tickUs")
PEAKS = dict(zip(METRICS, ("peakSnapshotUs", "peakBrainUs", "peakTickUs")))


def summarize(samples, budget):
    out = {"samples": len(samples)}
    for key in METRICS:
        values = sorted(t[key] for t in samples)
        out[key] = dict(median=median(values), p95=values[math.ceil(.95*len(values))-1],
                        maximum=values[-1], overBudget=sum(n > budget for n in values))
    return out


def context(row):
    nav = row.get("navigation") or {}
    task = nav.get("task")
    if isinstance(task, dict):
        task = "mine" if "mine" in task else "other"
    step = row.get("next") or row.get("lastNext") or {}
    return dict(seconds=row["seconds"], strategy=row.get("strategy"), phase=row.get("phase"),
                attempts=row.get("attempts"), steps=row.get("steps"), task=task,
                lookFor=step.get("lookFor"), position=row.get("position"), destination=row.get("destination"),
                planning=nav.get("planning"), expanded=nav.get("searchExpanded"), replans=nav.get("replans"))


def analyze(lines, budget=50_000):
    if type(budget) is not int or budget <= 0:
        raise ValueError("Expected a positive integer budget in microseconds")
    samples, baseline, records = [], [], []
    groups = defaultdict(list)
    previous = timing = instance = version = None
    missing = 0
    boundary = "start"
    for lineno, line in enumerate(lines, 1):
        if not line.strip():
            continue
        row = json.loads(line)
        if not isinstance(row, dict):
            raise ValueError(f"Expected an object on line {lineno}")
        if row.get("event") == "launch":
            version, previous, timing, boundary = row.get("version"), None, None, "launch"
            continue
        if row.get("event") != "campaign":
            continue
        t = row.get("agentTimingUs")
        if t is None:
            missing += 1
            previous, timing, boundary = None, None, "unobserved"
            continue
        stamp = row.get("seconds")
        if (not isinstance(t, dict) or type(stamp) not in (int, float) or not math.isfinite(stamp)
                or stamp < 0 or any(type(t.get(k)) is not int or t[k] < 0 for k in (*METRICS, *PEAKS.values()))
                or any(t[k] > t[peak] for k, peak in PEAKS.items())
                or any(row.get(k) is not None and not isinstance(row[k], str) for k in ("strategy", "phase"))
                or any(row.get(k) is not None and not isinstance(row[k], dict)
                       for k in ("navigation", "next", "lastNext"))):
            raise ValueError(f"Invalid timing sample on line {lineno}")
        now = context(row)
        if timing is not None:
            if row.get("instance") != instance:
                boundary = "changed-instance"
            elif stamp < previous["seconds"]:
                raise ValueError(f"Campaign clock regressed on line {lineno}")
            elif any(t[k] < timing[k] for k in PEAKS.values()):
                boundary = "reset"
        if boundary:
            baseline.append(dict(reason=boundary, seconds=stamp, version=version,
                                 initial={key: t[key] for key in PEAKS.values()}))
            boundary = None
        else:
            changed = {k: t[k] for k in PEAKS.values() if t[k] > timing[k]}
            if changed:
                matching = all(now[k] == previous[k] for k in ("phase", "strategy", "task", "lookFor"))
                records.append(dict(segment=len(baseline), before=previous, after=now,
                                    spanSeconds=round(stamp-previous["seconds"], 3),
                                    matchingEndpoints=matching, newMaxima=changed,
                                    tickExcessUs=max(0, changed.get("peakTickUs", 0)-budget)))
        groups[now["phase"], now["strategy"]].append(t)
        samples.append(t)
        previous, timing, instance = now, t, row.get("instance")
    if not samples:
        raise ValueError("No campaign timing samples")
    return dict(budgetUs=budget, missing=missing, sampled=summarize(samples, budget),
                maxima={k: max(t[k] for t in samples) for k in PEAKS.values()},
                sampledByContext=[dict(phase=k[0], strategy=k[1], **summarize(group, budget))
                                  for k, group in sorted(groups.items(), key=lambda pair:
                                      -max(t["tickUs"] for t in pair[1]))],
                segments=baseline, recordWindows=records,
                overBudgetTickRecords=sum(r["tickExcessUs"] > 0 for r in records),
                interpretation="Sparse samples. Interval endpoints do not identify the cause or spike frequency.")


def display(data):
    print(f'{data["path"]}  {data["sampled"]["samples"]} timed samples, {data["missing"]} missing, '
          f'{len(data["segments"])} segments, budget {data["budgetUs"]} us')
    print("Observed adapter maxima (us)", data["maxima"])
    print("Phase / strategy                            n    tick p95   tick max   brain max   over budget")
    for group in data["sampledByContext"]:
        label = f'{group["phase"] or "-"} / {group["strategy"] or "-"}'
        print(f'{label:<41} {group["samples"]:>4} {group["tickUs"]["p95"]:>11} {group["tickUs"]["maximum"]:>10} '
              f'{group["brainUs"]["maximum"]:>11} {group["tickUs"]["overBudget"]:>13}')
    print("New maxima between samples (us), excluding initial records")
    for record in data["recordWindows"]:
        a, b = record["before"], record["after"]
        label = " -> ".join(f'{v["phase"] or "-"}/{v["strategy"] or "-"}' for v in (a,b))
        print(f'{a["seconds"]:>8.2f}–{b["seconds"]:.2f}s  {label}  {record["newMaxima"]}'
              f'  tick excess {record["tickExcessUs"]} us')
    print(data["interpretation"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", type=Path, nargs="+")
    parser.add_argument("--budget-us", type=int, default=50_000)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    failed = False
    for path in args.paths:
        try:
            with path.open(encoding="utf-8") as source:
                result = dict(path=str(path), **analyze(source, args.budget_us))
            if args.json:
                print(json.dumps(result, allow_nan=False))
            else:
                display(result)
        except (ValueError, OSError) as exc:
            failed = True
            print(f"{path} — {exc}", file=sys.stderr)
    sys.exit(int(failed))
