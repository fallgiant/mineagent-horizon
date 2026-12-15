"""Read-only supplied End feasibility study. Pass one or more dimension JSONL files.

Pinned Horizon 7ec3f5b blocks/respawn_anchor.rs destroy_bed_on_use, mobs/dragon.rs
explosion_hits, hurt_from and checkCrystals. No mitigation, mod overrides or
intervening combat in the optimistic model. A nonlethal bed crossing 50 seated
damage requests takeoff before the next use. Flight's lethal animation clamps
HP to 1, but starting from full health still requires a 200-damage killing blow
sequence. The geometry screen is neither a simulator nor victory evidence.
"""
import argparse
from bisect import bisect_right
import json
import math
from pathlib import Path

from cycle_report import analyze
from cycle_review import PERCH, layout, pair, review
from dragon_report import compact, number

MAX_HP = 200
SPACING = 11  # Native use-to-use guard, not the server hurt timer.


def full_exposure(distance):
    if not 0 <= number(distance) <= 10:
        return 0.
    power = 1 - distance / 10
    return 35 * (power * power + power) + 1


def requirement(beds, recovered=0):
    if type(beds) is not int or not 1 <= beds <= 8 or number(recovered) < 0:
        raise ValueError("Invalid stock or healing")
    # The pre-final seated total must be <= 50. Parts share hurt cooldown.
    # With one bed only the final hit is possible. This is a necessary test.
    maximum = full_exposure(0)
    total = MAX_HP + recovered
    return dict(requiredMean=total/beds, minimumBeds=math.ceil(total/maximum),
                requiredBeforePerch=max(0, total - 50 - maximum),
                maximumPerBed=maximum, assumedHealing=recovered)


def geometry(parts, head, inbound, raised):
    """Use gates only, with the measured part positions at request time."""
    center = [x+.5 for x in head]
    eligible = False
    exposure = 0.
    for index, p in enumerate(parts):
        now = math.dist(center, p["pos"])
        later = math.dist(center, [x+v for x, v in zip(p["pos"], p["velocity"])])
        # Never sum overlapping head and neck. Use the greater full-exposure
        # amount at the projected impact, irrespective of which part qualified.
        exposure = max(exposure, full_exposure(later))
        if raised:
            eligible |= index == 0 and now <= 4.4 and later <= 3.55 and (not inbound or later <= now+.25)
        else:
            eligible |= now <= 5.2 and later <= 4.2 and (not inbound or later <= now+.1)
    return exposure if eligible else 0.


def spaced(points, stock, seated=False):
    """Best sampled head/neck amounts under controller cooldown and stock."""
    ticks = sorted(points)
    best = [(0., [])] * (len(ticks)+1)
    for _ in range(stock):
        prev, best = best, [(0., [])]
        for t in ticks:
            damage, path = prev[bisect_right(ticks, t-SPACING)]
            best.append(max(best[-1], (damage+points[t], path+[t]), key=lambda x:x[0]))
    peak = max(points.values(), default=0.)
    raw, selected = best[-1]
    return dict(eligibleReads=len(ticks), cadenceOnlyTicks=selected,
                bestSingle=peak, optimisticPartDamage=min(raw, 50+peak) if seated else raw)


def takeoff(rows):
    """Separate sampled melee distances after takeoff, never cycle evidence."""
    seen, distances, within = 0, [], 0
    for r in rows:
        d = r.get("dragon") or {}
        if r.get("event") != "sample" or d.get("phase") != 4:
            continue
        seen += 1
        c = r.get("dragonContact") or {}
        if c.get("phase") != 4 or type(d.get("id")) is not int or not c.get("reach"):
            continue
        parts = [(c.get(k) or {}) for k in ("head", "neck")]
        if not all(p.get("id") == d["id"] + i and p.get("distance") is not None
                   for i, p in enumerate(parts, 1)):
            continue
        distance = min(number(p["distance"]) for p in parts)
        if distance < 0:
            raise ValueError("Negative part distance")
        distances.append(distance)
        within += distance <= number(c["reach"])
    return dict(cycleEligible=False, phase4Samples=seen, matched=len(distances),
                minimumMeleeDistance=min(distances, default=None),
                inReachSamples=within if distances else None, safeDurationUnknown=True)


def study(rows):
    summary = analyze(rows)
    if summary["suite"] == "end":
        return dict(diagnosticOnly=True, creditsEligible=False, supplied=True,
                    route=summary["route"], takeoff=takeoff(rows))
    event = next((r for r in rows if r["event"] == "cycle_trace"), None)
    if summary["suite"] != "cycle" or not event:
        raise ValueError("A supplied bed trial with a passive cycle trace is required")
    audit = review(event)
    inventory = rows[0]["inventory"]
    stock = inventory["white_bed"]
    kit = next((kind for kind in ("iron", "diamond")
                if all(inventory.get(f"{kind}_{slot}") == 1
                       for slot in ("helmet", "chestplate", "leggings", "boots"))), None)
    minimum = requirement(stock)
    frames = []
    by_tick = {}
    for r in event["trace"]:
        if r["tick"] == audit["firstWindowClosedAt"]:
            break
        if r.get("phase") not in (2, 3, *PERCH):
            continue
        by_tick.setdefault(r["tick"], []).append(r)
        if r.get("phase") != 2:
            frames.append(r)
    recovered = 0.
    intervals = 0
    for left, right in zip(frames, frames[1:]):
        if (0 <= right["tick"] - left["tick"] <= 8 and left.get("hp") is not None
                and right.get("hp") is not None and left.get("boss") == right.get("boss")):
            recovered += max(0., number(right["hp"]) - number(left["hp"]))
            intervals += 1
    refs = audit["placements"]
    hits = [dict(lastBedTick=p["lastSeen"], phase=p["lastPhase"],
                 drop=p["observedDrop"]) for p in refs if p.get("observedDrop")]
    samples = (event.get("opportunities") or {}).get("samples", [])
    lanes = {}
    accepted = set()
    late = 0
    for s in samples:
        t, end, phase = s.get("requestTick"), s.get("observedByTick"), s.get("phase")
        if (phase not in (3, *PERCH) or type(t) is not int or type(end) is not int
                or not 0 <= end-t <= 8 or t not in by_tick or end not in by_tick
                or type(s.get("boss")) is not int or not (parts := pair(s))):
            continue
        if any(r.get("phase") != phase or r.get("boss") != s["boss"]
               for tick in range(t, end+1) for r in by_tick.get(tick, [])):
            continue
        if frames and t - frames[0]["tick"] > 400:
            late += 1
            continue
        accepted.add(t)
        for ref in refs:
            name = layout(ref["foot"])
            lane = lanes.setdefault(name, {stage:{"same": {}, "rotated": {}} for stage in ("inbound", "scan", "growl", "flame")})
            group = lane[{3:"inbound", 6:"scan", 7:"growl", 5:"flame"}[phase]]
            x, y, z = ref["head"]
            for i in range(4):
                value = geometry(parts, [x,y,z], phase == 3, name == "cap")
                if value:
                    for key in (("same", "rotated") if i == 0 else ("rotated",)):
                        group[key][t] = max(value, group[key].get(t, 0))
                x, z = -z, x
    windows = {}
    for name, lane in lanes.items():
        windows[name] = {}
        for phase, modes in lane.items():
            windows[name][phase] = {k: spaced(v, stock, phase != "inbound") for k,v in modes.items()}
    span = frames[-1]["tick"]-frames[0]["tick"] if frames else None
    return dict(diagnosticOnly=True, creditsEligible=False, supplied=True,
                takeoff=takeoff(rows), suppliedArmor=kit, beds=stock, lateReads=late,
                outcome=summary["state"], route=summary["route"], native=summary["native"],
                serverDamage=summary["serverDamage"], observedBedDrops=hits,
                noHealing=minimum, observedRise=recovered if intervals else None,
                sameRiseRequirement=requirement(stock,recovered) if intervals else None,
                traceSpanTicks=span, healingAtMostIfClocksMatch=math.ceil(span/10) if span is not None else None,
                witnessGaps=audit["witnessGaps"], bracketedPartReads=len(accepted),
                windowClosed=audit["firstWindowClosedAt"] is not None, sampledWindows=windows,
                limits="Separate windows cannot be added. Same uses any witnessed bed site, rotated also tries "
                       "quarter turns without travel time. Cadence ticks ignore the seated takeoff limit, damage "
                       "is capped by 50 plus one sampled peak for seated windows. Ignores cover, setup, health, "
                       "displacement and hazards. Missing ticks can hide contacts. Read times are asynchronous. "
                       "HP rises are net observations, bed disappearance does not prove damage source. "
                       "Crystal cadence and the 400-tick cutoff assume aligned clocks. No reliability inference.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args()
    for path in args.logs:
        try:
            with path.open() as src:
                result = study([json.loads(line) for line in src])
            print(json.dumps(compact(dict(file=str(path), **result)), allow_nan=False))
        except (ValueError, KeyError, IndexError, AttributeError, TypeError, OSError) as exc:
            parser.error(f"{path}: {exc}")


if __name__ == "__main__":
    main()
