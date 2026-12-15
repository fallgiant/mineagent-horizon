"""Read-only diagnostics for boat_lab and ocean_entry JSONL, including partial trials.

python3 -B tools/qa/voyage.py LOG [LOG ...]
python3 -B tools/qa/voyage.py --audit-reuse ocean_entry.jsonl

--audit-reuse checks the first two rides in a supplied ocean_entry trace.
It stops scoring at a sustained second ride, independent of later failures.
The inventory receipt and zero preparation counters come from sampled native
state. The log has no authoritative server pickup statistic, continuous craft
ledger or item identity after collection. No entry or full-run credit.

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


OAK = "minecraft:oak_boat"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def positive(n):
    return type(n) is int and n > 0


def ride(samples):
    first, last = samples[0], samples[-1]
    intervals = sum(math.dist(a[1], b[1]) >= .25 for a, b in zip(samples, samples[1:]))
    blocks = math.dist(first[1], last[1])
    if intervals >= 3 and blocks >= 6 and last[0]-first[0] >= 1.5:
        return dict(start=first[0], end=last[0], movingIntervals=intervals, displacement=round(blocks, 3))
    return None


def audit_reuse(lines):
    # Restrict this projection to Ocean's supplied one-hull kit. Ocean has
    # no inventory snapshots between the recovery receipt and the new ride.
    rows = [json.loads(line) for line in lines]
    require(rows and rows[0]["event"] == "trial" and rows[0]["case"] == "ocean_entry"
            and rows[0]["supplied"] is True and rows[0]["creditsEligible"] is False
            and rows[0]["reach"] is True and rows[0]["kit"] == dict(
                ender_eye=20, cooked_beef=32, diamond_pickaxe=1, oak_boat=1)
            and all(positive(n) for n in rows[0]["kit"].values())
            and sum(r["event"] == "trial" for r in rows) == 1, "Expected one supplied Ocean trial")
    frozen = previous = first_id = launch = exit_tick = receipt = second_tick = second_id = None
    first, second = [], []
    boarding = ("Launch", "Spawn", "Board", "Mount")
    for r in rows[1:]:
        event = r["event"]
        if frozen is None:
            require(event in ("eye", "survey", "progress", "frozen"), "Missing initial freeze")
            if event == "frozen":
                frozen = r["elapsed"]
            continue
        require(event == "ocean", "Interrupted before reuse")
        t, pos, b = r["elapsed"], point(r["player"], 3), r["boat"]
        require(type(t) in (int, float) and math.isfinite(t) and t >= frozen
                and (0 <= t-frozen <= MAX_GAP if previous is None else 0 < t-previous <= MAX_GAP), "Ocean sample gap")
        previous = t
        require(r["vehicleObserved"] is True and not r.get("supplyMenus") and "provision" not in r
                and all(type(b[k]) is int and b[k] == 0 for k in
                        ("preparation", "gatheredRequests", "timberLegs")),
                "Missing mount feed or nonzero preparation, timber or crafting evidence")
        ident, record, proof = r["vehicleId"], b["lastLaunch"], b["lastRecovery"]
        tick = record["tick"] if record else None
        if record:
            require(positive(tick), "Invalid launch tick")
        if ident is not None:
            require(positive(ident) and positive(b["id"]) and ident == b["id"] and r["vehicle"] == OAK
                    and type(r["vehicleYaw"]) in (int, float) and math.isfinite(r["vehicleYaw"])
                    and b["active"] is True and b["phase"] == "Sail" and b["returning"] is False
                    and record and record["dismount"] is None and record["result"] is None,
                    "Inconsistent mounted observation")
        else:
            require(r["vehicle"] is None and r["vehicleYaw"] is None, "Ambiguous dismount")
        if receipt is not None:
            require(proof == receipt and all(positive(proof[k]) for k in ("tick","launchTick","vehicleId"))
                    and type(proof["before"]) is int and type(proof["after"]) is int,
                    "Changed or missing receipt")
            if tick == launch:
                require(second_tick is None and ident is None and b["id"] == first_id
                        and b["recovery"] == "collected" and record["result"] == "landed"
                        and record["dismount"]["tick"] == exit_tick, "Stale or reused launch")
                continue
            require(tick is not None and tick > receipt["tick"] and second_tick in (None, tick),
                    "New launch must follow collection")
            second_tick = tick
            if ident is None:
                require(second_id is None and b["phase"] in boarding
                        and record["dismount"] is None, "Interrupted redeployment")
                continue
            require(ident != first_id and second_id in (None, ident), "Expected a distinct second hull")
            second_id = ident
            second.append((t, pos))
            if evidence := ride(second):
                return dict(nativeReuseObserved=True, serverPickupVerified=False,
                            creditsEligible=False, entryScored=False, item=OAK,
                            observedMaxima=dict(preparation=0, gatheredRequests=0, timberLegs=0),
                            version=rows[0]["version"], seed=rows[0]["seed"],
                            firstRide=dict(ride(first), vehicleId=first_id, launchTick=launch,
                                           dismountTick=exit_tick),
                            receipt=receipt, collectedAt=collected,
                            secondRide=dict(evidence, vehicleId=second_id, launchTick=tick),
                            failureReported=next((e.get("reason", "unspecified") for e in rows
                                                  if e["event"] == "failed"), None),
                            limitations="Sampled native counters and inventory receipt only. No server "
                            "pickup statistic, continuous craft ledger or unique item identity. "
                            "Later travel, input audit and shutdown are outside this evidence.")
            continue

        if first_id is None and ident is None:
            require(proof is None and (
                (not record and launch is None and b["id"] is None)
                or (record and b["phase"] in boarding and record["dismount"] is None
                    and record["result"] is None and launch in (None, tick))), "Missing initial ride")
            launch = tick
            continue
        if ident is not None:
            require(first_id in (None, ident) and launch in (None, tick) and exit_tick is None
                    and proof is None, "Changed first ride")
            first_id, launch = ident, tick
            first.append((t, pos))
            continue
        dismount = (record or {}).get("dismount") or {}
        require(ride(first) and tick == launch and b["id"] == first_id
                and dismount.get("reason") == "intermediate_bank" and positive(dismount["tick"])
                and exit_tick in (None, dismount["tick"]) and launch < dismount["tick"]
                and t-first[-1][0] <= 6 and r["onGround"] is True and r["inWater"] is False,
                "Missing sustained first ride or dry intermediate dismount")
        exit_tick = dismount["tick"]
        if proof is None:
            require(b["phase"] == "Recover" and b["recovery"] in ("recovering", "awaiting_pickup"),
                    "Lost first boat")
            continue
        trace = b["recoveryTrace"]
        require(b["recovery"] == "collected" and b["active"] is False and b["phase"] == "Idle"
                and b["outcome"] == record["result"] == "landed" and trace["hullGone"] is True
                and positive(trace["clicks"]) and positive(trace["lastClickTick"])
                and all(positive(proof[k]) for k in ("tick", "launchTick", "vehicleId"))
                and proof["launchTick"] == launch and proof["vehicleId"] == first_id
                and proof["item"] == OAK and type(proof["before"]) is type(proof["after"]) is int
                and (proof["before"], proof["after"]) == (0, 1)
                and exit_tick < trace["lastClickTick"] < proof["tick"], "Invalid recovery receipt")
        receipt, collected = proof, t
    raise ValueError("No sustained second ride after verified native recovery")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--audit-reuse", action="store_true")
    parser.add_argument("paths", nargs="+", type=Path)
    args = parser.parse_args()
    for path in args.paths:
        try:
            with path.open() as stream:
                report = audit_reuse(stream) if args.audit_reuse else analyze(stream)
                print(json.dumps(dict(path=str(path), **report), allow_nan=False))
        except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError) as exc:
            parser.error(f"{path}: {exc}")
