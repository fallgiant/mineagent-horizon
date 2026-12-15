"""Read-only ocean_entry diagnostics. Never awards entry or a completion.

python3 -B tools/qa/shore_pace.py ~/.cache/horizon-mineagent/logs/ocean_entry{5,6,7}.jsonl

Times use elapsed seconds. Adjacent samples at most 1.5 s apart bound
ride/swim estimates. Grounded treads require a prior dispatch, an exact
dry landing and an observed adjacent upper stance. Missing frames can
undercount. A reported backtrack need not be a measured ascent.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path

from boat_pace import mounted, seconds
from eye_lab import point, remaining, RADIUS
from ocean_entry import dry, ENTRY_RADIUS


def cell(row):
    x, y, z = point(row["player"], 3)
    if dry(row) and abs(y-round(y)) < .02:
        return math.floor(x), round(y), math.floor(z)


def summarize(rows):
    trial = target = previous = surface = above = pending = low = last_y = None
    route, times, recoveries = Counter(), {}, {}
    peak_rise = requests = cuts = 0
    ground_low = None
    landed, returned, level = set(), set(), set()
    terminal = "incomplete"
    for row in rows:
        event = row["event"]
        if event == "trial":
            if trial or row.get("case") != "ocean_entry":
                raise ValueError("expected one ocean_entry trial")
            trial = row
        elif event == "frozen":
            if target or not trial:
                raise ValueError("unexpected solution")
            target = point(row["target"], 2)
            times["solution"] = seconds(row)
        elif event in ("failed", "passed"):
            terminal = row.get("reason", event)
        elif event == "ocean":
            t = seconds(row)
            if not target or t < times["solution"] or (previous and t <= seconds(previous)):
                raise ValueError("missing solution or reordered samples")
            player = point(row["player"], 3)
            dist = remaining(player, target)
            if dist <= RADIUS and player[1] >= 60:
                times.setdefault("column", t)
            b = row["boat"]
            launch = (b.get("lastLaunch") or {}).get("tick")
            status = b.get("recovery")
            if launch is not None and status is not None:
                r = recoveries.setdefault(launch, dict(start=t))
                if status != r.get("status"):
                    r.update(status=status, at=t, hullGone=(b.get("recoveryTrace") or {}).get("hullGone"))
            if previous:
                dt = t - seconds(previous)
                if dt > 1.5 or row.get("supplyMenus"):
                    route["gap"] += dt
                    above = pending = None
                elif mounted(row) and mounted(row) == mounted(previous):
                    route["mounted"] += dt
                elif all(r["phase"] == "swimming_ashore" and r["vehicleObserved"] is True
                         and r["vehicle"] is None and r["vehicleId"] is None for r in (row, previous)):
                    route["swimmingPhase"] += dt
            previous = row
            stage = (row.get("stronghold") or {}).get("ocean") or {}
            here = cell(row)
            if here and dist <= ENTRY_RADIUS and here[1] >= 60:
                times.setdefault("dryShore", t)
            if stage.get("entrance") is None:
                above = pending = None
                if surface is None:
                    continue
                # The policy drops its entrance and changes counter semantics
                # when it switches to local room search. Keep observing actual
                # feet without interpreting roomSearch as confirmed entry.
                if stage.get("roomSearch"):
                    times.setdefault("roomSearchRequested", t)
            else:
                surface = stage["surface"]
                n = stage["cuts"]
                if type(n) is not int or n < cuts or type(surface) is not int:
                    raise ValueError("invalid stair counters")
                cuts = n
                requests = max(requests, stage.get("backtracks", 0))
            if here:
                last_y = here[1]
                if here == pending and above and here[1] == above[1] and (
                        abs(here[0]-above[0]) + abs(here[2]-above[2]) == 1):
                    level.add(here)
                if here == pending and above and here[1] == above[1]-1 and (
                        abs(here[0]-above[0]) + abs(here[2]-above[2]) == 1):
                    landed.add(here)
                    times.setdefault("firstTread", t)
                    if low is None or here[1] < low:
                        low = here[1]
                        times["lowestTread"] = t
                if stage.get("backtrack") == list(here):
                    returned.add(here)
                if here[1] < surface and (ground_low is None or here[1] < ground_low):
                    ground_low = here[1]
                    times["lowestGround"] = t
                if ground_low is not None:
                    peak_rise = max(peak_rise, here[1]-ground_low)
                    if here[1] >= surface:
                        times.setdefault("resurfaced", t)
            if stage.get("entrance") is None:
                continue
            # Process the previous request first. A new cut often appears
            # in the same sample that confirms the preceding landing.
            q = stage.get("pending")
            if q is not None and n > 0:
                request = point(q, 3)
                if request != pending:
                    above = here
                # Preserve the observed upper stance while the player is
                # stepping over the edge but still reports the higher Y.
                if here and here[1] == request[1]+1 and (
                        abs(here[0]-request[0]) + abs(here[2]-request[2]) == 1):
                    above = here
                pending = request
                if not all(type(v) is int for v in pending):
                    raise ValueError("nonintegral pending tread")
            elif here or stage.get("backtrack") is not None:
                pending = None
    if not trial:
        raise ValueError("missing trial")
    if previous:
        times["lastSample"] = seconds(previous)
    if ground_low is not None:
        if "dryShore" in times:
            times["shoreToLowest"] = times["lowestGround"] - times["dryShore"]
        times["sinceLowest"] = times["lastSample"] - times["lowestGround"]
    return dict(diagnosticOnly=True, seed=trial.get("seed"), version=trial.get("version"),
                terminal=terminal, times={k:round(t,2) for k,t in times.items() if t is not None},
                intervals={k:round(t,2) for k,t in route.items()},
                recoveries=[dict(launchTick=k, status=r["status"], at=round(r["at"],2),
                                 observedSeconds=round(r["at"]-r["start"],2), hullGone=r["hullGone"])
                            for k,r in recoveries.items()],
                peakDispatched=cuts, distinctLevelLandings=len(level), distinctGroundedTreads=len(landed), lowestTreadY=low,
                lowestGroundedY=ground_low, lastGroundedY=last_y, maxRiseAfterDescent=peak_rise,
                reportedBacktracks=requests, distinctBacktrackLandings=len(returned))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    for path in parser.parse_args().logs:
        with path.open() as stream:
            print(json.dumps(dict(file=str(path), **summarize(json.loads(line) for line in stream))))
