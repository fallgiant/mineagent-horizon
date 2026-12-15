"""Read-only diagnostics for boat_lab and ocean_entry JSONL, including partial trials.

python3 -B tools/qa/voyage.py LOG [LOG ...]

Distances are horizontal blocks. Path length joins consecutive observed positions
on one hull. Net progress is the reduction in distance to the frozen prediction,
not the server reference. Preparation timings are differences between first
observations, including other work and travel. Inventory and event observations
do not establish provenance. Use each benchmark's --audit for verification.
"""
import argparse
import json
import math
from pathlib import Path

MAX_GAP = 1.5  # boat_lab.Evidence continuity threshold


def point(p, size):
    if not (isinstance(p, list) and len(p) == size and
            all(type(n) in (float, int) and math.isfinite(n) and abs(n) <= 30_000_000 for n in p)):
        raise ValueError("Invalid position")
    return p[::2] if size == 3 else p


def seconds(end, start):
    return round(end - start, 3) if end is not None and start is not None else None


def analyze(lines):
    segments, gaps, prep, launches = [], [], [], {}
    result = dict(diagnosticsOnly=True, samples=0, segments=segments, gaps=gaps,
                  preparations=prep, failureReported=None)
    target = prev = active = supply = None
    cursor = None
    timing_gaps = 0
    for line_no, line in enumerate(lines, 1):
        r = json.loads(line)
        event = r["event"]
        if line_no == 1:
            if event != "trial":
                raise ValueError("Expected one trial header")
            result.update({k: r.get(k) for k in ("case", "seed", "version")})
            continue
        if event == "trial":
            raise ValueError("One trial per file")
        if event == "frozen":
            if target is not None:
                raise ValueError("Repeated freeze")
            result["target"] = target = point(r["target"], 2)
        if event == "failed":
            result["failureReported"] = r.get("reason", "unspecified")
        if event not in ("water", "ocean"):
            continue
        t, pos, b = r["elapsed"], point(r["player"], 3), r["boat"]
        if target is None or type(t) not in (int, float) or not math.isfinite(t) or t < 0 or (prev and t <= prev["elapsed"]):
            raise ValueError(f"Invalid travel sequence on line {line_no}")
        result["samples"] += 1
        ident, hull = r.get("vehicleId"), r.get("vehicle")
        mounted = type(ident) is int and ident > 0 and isinstance(hull, str) and hull.endswith(("_boat", "_raft"))
        known = (r.get("vehicleObserved") is True and "vehicleId" in r and "vehicle" in r
                 and (mounted or (ident is None and hull is None)))
        launch = b.get("lastLaunch")
        tick = launch["tick"] if launch else None
        if launch:
            # The pilot updates the same record, including after an exit.
            launches[tick] = launch
        reasons = []
        dt = t-prev["elapsed"] if prev else None
        if prev and dt > MAX_GAP:
            reasons.append("sample_gap")
        if r.get("supplyMenus"):
            reasons.append("craft_menu")
        if not known:
            reasons.append("unknown_vehicle")
        if active and mounted and (ident, hull, tick) != (active["vehicleId"], active["vehicle"], active["launchTick"]):
            reasons.append("changed_mount_or_launch")
        if reasons:
            timing_gaps += 1
            gaps.append(dict(at=t, seconds=seconds(t,prev["elapsed"]) if prev else None, reasons=reasons))
        if active and (not mounted or reasons):
            if not reasons:
                active.update(unmountedAt=t, nextOutcome=b.get("outcome"))
            active = None
        if mounted and known:
            if active is None:
                active = dict(vehicleId=ident, vehicle=hull, launchTick=tick, start=t,
                              startXZ=pos, samples=0, pathBlocks=0., unmountedAt=None)
                segments.append(active)
            else:
                active["pathBlocks"] += math.dist(pos, active["endXZ"])
            active.update(end=t, endXZ=pos, samples=active["samples"]+1)
            if supply:
                supply["mountedAt"] = t
                supply = None

        provision = r.get("provision")
        if provision is not None:
            events = provision["events"]
            if ((cursor is None and events) or
                    (cursor is not None and (any(e["id"] != cursor+i for i, e in enumerate(events, 1))
                     or cursor+len(events) != provision["cursor"]))):
                gaps.append(dict(at=t, reasons=["provision_gap"]))
            cursor = provision["cursor"]
        elif result["case"] == "gather" and known and not mounted:
            gaps.append(dict(at=t, reasons=["missing_provision"]))
        # Outcome persists after landing. Only rising counters or active supply
        # states signal a new preparation. Never infer a harvest from requests.
        if known and not mounted and supply is None and (
                r.get("phase") == "boat_supply" or
                b.get("preparation", 0) > (prev["boat"].get("preparation", 0) if prev else 0)):
            supply = dict(start=t, minedEvents=None, firstMineAt=None, firstLogAt=None,
                          hullReceiptAt=None, launchAt=None, mountedAt=None)
            prep.append(supply)
        if supply:
            if provision:
                if provision["logs"] and supply["firstLogAt"] is None:
                    supply["firstLogAt"] = t
                if supply["minedEvents"] is None:
                    supply["minedEvents"] = 0
                for e in provision["events"]:
                    if e["type"] == "block_mined":
                        supply["minedEvents"] += 1
                        if supply["firstMineAt"] is None:
                            supply["firstMineAt"] = t
                    elif e["type"] == "crafting_completed":
                        data = e["data"]
                        if (data["phase"] == "completed" and data["failure"] is None and data["active"] is False
                                and any(c["item"].endswith(("_boat", "_raft")) and c["verifiedGain"] == 1
                                        for c in data["completed"]) and supply["hullReceiptAt"] is None):
                            supply["hullReceiptAt"] = t
            if b["phase"] in ("Launch", "Spawn", "Board", "Mount") and supply["launchAt"] is None:
                supply["launchAt"] = t
        prev = r

    if "case" not in result:
        raise ValueError("Empty log")
    result["continuityBreaks"] = timing_gaps
    result["launches"] = list(launches.values())
    result["provisionObserved"] = cursor is not None
    for seg in segments:
        first, last = seg["startXZ"], seg["endXZ"]
        seg.update(seconds=seconds(seg["end"], seg["start"]), pathBlocks=round(seg["pathBlocks"], 3),
                   displacement=round(math.dist(first, last), 3),
                   netProgress=round(math.dist(first, target)-math.dist(last, target), 3))
    for job in prep:
        job.update(toFirstLogSeconds=seconds(job["firstLogAt"], job["start"]),
                   toHullSeconds=seconds(job["hullReceiptAt"], job["start"]),
                   toMountSeconds=seconds(job["mountedAt"], job["start"]),
                   hullToMountSeconds=seconds(job["mountedAt"], job["hullReceiptAt"]))
        job["gaps"] = sum(job["start"] <= g["at"] <= (job["mountedAt"] or prev["elapsed"]) for g in gaps)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", type=Path)
    for path in parser.parse_args().paths:
        with path.open() as stream:
            print(json.dumps(dict(path=str(path), **analyze(stream)), allow_nan=False))
