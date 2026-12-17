"""Profile MineAgent campaign JSONL samples and session peak changes offline.

python3 -B tools/qa/timing.py ~/.cache/horizon-mineagent/logs/series-15.jsonl
Pass --json for all groups, reset boundaries and bracketed record changes.
The adapter reports the last completed tick and independent running maxima.
Credits samples occur on state changes or heartbeat, not once per game tick.
Newer adapters provide exact completed-tick counters and peak contexts.
Legacy peak windows only bracket observations. Timings measure agent work,
not rendered FPS. The 50 ms counter is independent of --budget-us.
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


SEQUENCES = {"peakSnapshotUs": "peakSnapshotSequence", "peakBrainUs": "peakBrainSequence",
             "peakTickUs": "peakTickSequence"}
SLOW = "lastOver50msSequence"


def timing_detail(value, metrics):
    """Ignore malformed optional diagnostics without affecting live campaign control."""
    if not isinstance(value, dict):
        return None
    keys = ("completedTicks", "ticksOver50ms", *SEQUENCES.values(), SLOW)
    if any(type(value.get(k)) is not int or value[k] < 0 for k in keys):
        return None
    ticks, slow = value["completedTicks"], value["ticksOver50ms"]
    rows = value.get("contexts")
    if not ticks or slow > ticks or bool(slow) != bool(value[SLOW]) or not isinstance(rows, list) or not 1 <= len(rows) <= 4:
        return None
    known = {}
    for r in rows:
        if not isinstance(r, dict) or any(type(r.get(k)) is not int or r[k] < 0 for k in ("sequence", "tick", *METRICS)):
            return None
        seq = r["sequence"]
        if not 1 <= seq <= ticks or seq in known:
            return None
        known[seq] = r
    if set(known) != {value[k] for k in (*SEQUENCES.values(), SLOW) if value[k]}:
        return None
    for metric, peak in PEAKS.items():
        sample = known.get(value[SEQUENCES[peak]])
        if not sample or sample[metric] != metrics.get(peak):
            return None
    # Timings truncate to whole microseconds. The adapter tests nanoseconds.
    if slow and known[value[SLOW]]["tickUs"] < 50_000:
        return None
    return value


def counter_segment(detail, seconds, segment):
    return dict(segment=segment, firstSeconds=seconds, startTicks=detail["completedTicks"],
                startOver50ms=detail["ticksOver50ms"], overrunSamples=[])


def update_counter(counter, detail, seconds):
    ticks, slow = detail["completedTicks"], detail["ticksOver50ms"]
    delta = slow-counter.get("ticksOver50ms", slow)
    if not 0 <= delta <= ticks-counter.get("completedTicks", ticks):
        raise ValueError("Inconsistent adapter tick counters")
    by_seq = {r["sequence"]: r for r in detail["contexts"]}
    if delta:
        counter["overrunSamples"].append(dict(seconds=seconds, newOverruns=delta,
                                              last=by_seq[detail[SLOW]]))
    counter.update(lastSeconds=seconds, completedTicks=ticks, ticksOver50ms=slow,
                   observedTicks=ticks-counter["startTicks"], observedOver50ms=slow-counter["startOver50ms"],
                   peaks={k: by_seq[detail[seq]] for k,seq in SEQUENCES.items()},
                   lastOver50ms=by_seq.get(detail[SLOW]))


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
    samples, baseline, records, counters = [], [], [], []
    counter = None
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
        detail = timing_detail(row.get("agentTimingDetail"), t)
        now = context(row)
        if timing is not None:
            if row.get("instance") != instance:
                boundary = "changed-instance"
            elif stamp < previous["seconds"]:
                raise ValueError(f"Campaign clock regressed on line {lineno}")
            elif detail and counter and (detail["completedTicks"] < counter["completedTicks"]
                                         or detail["ticksOver50ms"] < counter["ticksOver50ms"]):
                boundary = "counter-reset"
            elif any(t[k] < timing[k] for k in PEAKS.values()):
                boundary = "reset"
        if boundary or not detail:
            counter = None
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
        if detail:
            if counter is None:
                counter = counter_segment(detail, stamp, len(baseline))
                counters.append(counter)
            update_counter(counter, detail, stamp)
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
                segments=baseline, recordWindows=records, adapterCounters=counters,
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
    for counters in data["adapterCounters"]:
        print(f'Adapter lifetime {counters["ticksOver50ms"]}/{counters["completedTicks"]} ticks over 50 ms, '
              f'between samples {counters["observedOver50ms"]}/{counters["observedTicks"]}')
        for metric, key in PEAKS.items():
            ctx = counters["peaks"][key]
            print(f'  {key} {ctx[metric]} us, pass {ctx["sequence"]}, game tick {ctx["tick"]}, '
                  f'{ctx.get("beforePhase")}/{ctx.get("beforeTask")} -> {ctx.get("phase")}/{ctx.get("task")}, '
                  f'strategy {ctx.get("strategy")}, step {ctx.get("step")}, resource {ctx.get("resource")}')
            terrain = ctx.get("brainTerrain")
            if isinstance(terrain, dict) and all(type(terrain.get(k)) is int and terrain[k] >= 0
                                                 for k in ("hits", "fetches", "unknown", "evictions")):
                print(f'    Brain terrain {terrain["fetches"]} fetches ({terrain["unknown"]} unknown), '
                      f'{terrain["hits"]} cache hits, {terrain["evictions"]} evictions')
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
