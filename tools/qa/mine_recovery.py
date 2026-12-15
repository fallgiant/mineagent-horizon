"""Score mine exits offline, one JSON report per credits JSONL file.

python3 -B tools/qa/mine_recovery.py LOG.jsonl [LOG.jsonl ...]
Exit 0 only if each latest segment recovered, 1 for incomplete or unsuccessful
evidence, 2 for malformed input. This scores a local task, never a game win.
A climb needs two samples at least one second apart two blocks above the start.
Recovery additionally needs a completed step and new requested supplies. The
final stationary window can override earlier progress. A four-block descent
from a climb is counted once until the player regains the crest. Positions between
samples, daylight and item provenance cannot be inferred from this trace.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path


RETURN = {"cut_return_step", "reach_return_step", "leave_stone_stair", "no_dry_forage_route"}
MINE = {"stone_stair", "prospect_level", "change_stair_origin"}
BOUNDARY = {"launch", "resume_launch", "spawn", "resume_start", "death", "dimension", "shutdown",
            "failed", "credits", "resumed_credits"}


def finite(x):
    return type(x) in (float, int) and math.isfinite(x)


def sample(row):
    pos = row.get("position")
    if not isinstance(pos, list) or len(pos) != 3 or not all(map(finite, pos)):
        raise ValueError("expected finite position [x,y,z]")
    for key in ("steps", "attempts", "respawns"):
        value = row.get(key, 0 if key == "respawns" else None)
        if type(value) is not int or value < 0:
            raise ValueError(f"invalid {key}")
    if not isinstance(row.get("dimension", "overworld"), str):
        raise ValueError("invalid dimension")
    inv = row.get("inventory")
    if not isinstance(inv, dict) or any(type(n) is not int or n < 0 for n in inv.values()):
        raise ValueError("invalid inventory")
    row = dict(row, inventory={k.removeprefix("minecraft:"): v for k, v in inv.items()})
    hint = row.get("lastNext") or row.get("next") or {}
    ids = hint.get("lookFor", []) if isinstance(hint, dict) else None
    if not isinstance(ids, list) or not all(isinstance(i, str) for i in ids):
        raise ValueError("invalid lookFor")
    row["targets"] = tuple(i.removeprefix("minecraft:") for i in ids)
    # The planner sometimes widens an existing wood survey to include stems.
    row["search"] = ("wood",) if any(i.endswith(("_log", "_stem")) for i in row["targets"]) else tuple(sorted(row["targets"]))
    return row


def supplies(inventory, targets):
    if any(item.endswith(("_log", "_stem")) for item in targets):
        # Crafting four planks from one already carried log adds no timber.
        return sum(n * (4 if k.endswith(("_log", "_stem")) else 1)
                   for k, n in inventory.items() if k.endswith(("_planks", "_log", "_stem")))
    products = {"water": "water_bucket", "lava": "lava_bucket", "gravel": "flint",
                "carrots": "carrot", "potatoes": "potato", "beetroots": "beetroot", "melon": "melon_slice"}
    keys = {products.get(item, item) for item in targets}
    if "flint" in keys:
        keys.add("flint_and_steel")
    return sum(inventory.get(k, 0) for k in keys)


def score(rows, stop):
    first, last = rows[0], rows[-1]
    targets = first["targets"]
    start = first["position"]
    end = last["position"]
    initial = supplies(first["inventory"], targets)
    tail = first
    high_since = None
    gain = falls = 0
    peak = start[1]
    drawdown = 0
    below_crest = False
    for row in rows:
        y = row["position"][1]
        peak = max(peak, y)
        if peak >= start[1] + 2:
            drawdown = max(drawdown, peak - y)
            if not below_crest and peak - y >= 4:
                falls += 1
                below_crest = True
            elif y >= peak - 1:
                below_crest = False
        if row["steps"] != tail["steps"] or math.dist(row["position"], tail["position"]) >= 1:
            tail = row
        if row["position"][1] < start[1] + 2:
            high_since = None
            gain = 0
        else:
            if high_since is None:
                high_since = row["seconds"]
            if row["steps"] > first["steps"]:
                gain = max(gain, supplies(row["inventory"], targets) - initial)
    still = last["seconds"] - tail["seconds"]
    retries = last["attempts"] - tail["attempts"]
    climbed = high_since is not None and last["seconds"] - high_since >= 1
    if still >= 20 and retries >= 5:
        result = "trapped"
    elif stop in {"death", "reset", "failed", "shutdown", "launch", "resume_launch"}:
        result = "aborted"
    elif climbed and gain:
        result = "recovered"
    elif below_crest:
        result = "backslid"
    elif climbed:
        result = "climbed"
    else:
        result = "incomplete"
    return dict(result=result, stop=stop, samples=len(rows), targets=targets,
                startSeconds=first["seconds"], endSeconds=last["seconds"],
                elapsed=round(last["seconds"] - first["seconds"], 2),
                start=start, end=end, horizontal=round(math.hypot(end[0]-start[0], end[2]-start[2]), 2),
                elevation=end[1]-start[1], peakGain=peak-start[1], maxDescent=drawdown, descents=falls,
                steps=last["steps"]-first["steps"], attempts=last["attempts"]-first["attempts"],
                stationarySeconds=round(still, 2), stationaryRetries=retries,
                supplyGain=gain, inventoryDelta={k: last["inventory"].get(k, 0)-first["inventory"].get(k, 0)
                    for k in sorted(first["inventory"].keys() | last["inventory"].keys())
                    if last["inventory"].get(k, 0) != first["inventory"].get(k, 0)})


def summarize(events):
    segments, active = [], []
    previous_time = -1
    terminal = None

    def close(reason):
        if active:
            segments.append(score(active, reason))
            active.clear()

    for row in events:
        if not isinstance(row, dict) or not isinstance(row.get("event"), str):
            raise ValueError("expected event object")
        kind = row["event"]
        if kind in ("launch", "resume_launch"):
            previous_time = -1
        if kind in BOUNDARY:
            close(kind)
            terminal = kind
        if kind != "campaign":
            continue
        t = row.get("seconds")
        if not finite(t) or t < 0 or t < previous_time:
            raise ValueError("invalid or reversed campaign timestamp")
        previous_time = t
        row = sample(row)
        strategy = row.get("strategy")
        if strategy is not None and not isinstance(strategy, str):
            raise ValueError("invalid strategy")
        if row.get("dead") is True or row.get("health") == 0:
            close("death")
            terminal = "death"
            continue
        if active:
            prev = active[-1]
            if any(row.get(k) != prev.get(k) for k in ("instance", "dimension", "respawns")) or any(
                    row[k] < prev[k] for k in ("steps", "attempts")):
                close("reset")
            elif strategy in MINE:
                close("mining")
            elif strategy in RETURN and row["targets"] and row["search"] != active[0]["search"]:
                close("new_search")
        if row.get("dimension", "overworld").removeprefix("minecraft:") != "overworld":
            continue
        if active or strategy in RETURN:
            active.append(row)
            terminal = None
    close("eof")
    result = segments[-1]["result"] if segments else "no_recovery"
    if terminal in {"failed", "death", "resume_launch", "launch", "spawn", "resume_start"} and result == "recovered":
        result = "aborted"
    return dict(result=result, counts=dict(Counter(s["result"] for s in segments)), segments=segments)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args(argv)
    status = 0
    for path in args.logs:
        try:
            with path.open(encoding="utf-8") as source:
                report = summarize(json.loads(line) for line in source)
            status = max(status, int(report["result"] != "recovered"))
        except (ValueError, OSError, OverflowError) as exc:
            report = dict(result="invalid", error=str(exc))
            status = 2
        print(json.dumps(dict(log=path.name, **report), allow_nan=False))
    return status


if __name__ == "__main__":
    raise SystemExit(main())
