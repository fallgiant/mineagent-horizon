"""Score a supplied iron End *fallback* with existing arena observations.

Example from the repository root, on a free isolated lane

python3 -B tools/qa/isolated_lane.py --mib 2300 --seconds 1800 -- \
  python3 -B -u tools/qa/dimension_lab.py VERSION --suite cycle --iron-kit \
  --warm-start --elevated-cycle --require-fallback --seconds 1200

This deliberately runs through a failed bed window. A pure bed victory does
not exercise recovery. Only dimension_lab's final post-shutdown verdict can
pass. Neither the measurements here nor the supplied win count as fresh.
"""
import math

from field import check


def pair(beds):
    if not beds or len(beds) != 2:
        return False
    a, b = beds
    return a[1] == b[1] and abs(a[0]-b[0]) + abs(a[2]-b[2]) == 1


def measure(rows, *, mixed=False):
    """Return observed milestones, including partial progress on a failed trial.

    A crystal needs a matching post-terminal draw, ammunition decrement
    and the arena's local fire->air observation. A later HP decrease must
    occur in a short gap-free pair of boss observations around a distinct
    attack or ammo loss. Temporal association does not prove shot identity.
    """
    result, = [r for r in rows if r["event"] == "result"]
    witness, = [r for r in rows if r["event"] == "cycle_trace"]
    trace = witness["trace"]
    check(trace and all(a["tick"] <= b["tick"] for a,b in zip(trace,trace[1:])),
          "Invalid boss witness")
    if mixed:
        # Cold arrival starts before the boss is tracked. Retain every
        # observation from the first sighting, even if it is invalid.
        check(rows[0].get("mixedFight") is True, "Missing mixed declaration")
        first_seen = next((i for i,r in enumerate(trace)
                           if r["boss"] is not None or r["hp"] is not None or r["beds"]), None)
        check(first_seen is not None, "No mixed boss witness")
        trace = trace[first_seen:]
    boss = trace[0]["boss"]
    check(type(boss) is int and trace[0]["hp"] == 200
          and all(r["boss"] in (None, boss) and (r["hp"] is None or r["boss"] == boss
                  and 0 <= r["hp"] <= 200) for r in trace), "Changed or invalid boss")
    samples = [r for r in rows if r["event"] == "sample"]
    check(samples and all(a["seconds"] < b["seconds"] for a,b in zip(samples,samples[1:])),
          "Invalid arena samples")
    losses = {}
    spent = 0
    for r in rows:
        if r["event"] == "cycle_ammo_loss":
            check(type(r["lost"]) is int and r["lost"] > 0 and r["seconds"] not in losses,
                  "Invalid ammunition receipt")
            spent += r["lost"]
            check(spent == r["arrowsSpent"], "Ammunition total mismatch")
            losses[r["seconds"]] = r["lost"]
    previous = rows[0]["inventory"]["arrow"]
    for r in samples:
        check(losses.pop(r["seconds"], 0) == max(0, previous-r["arrows"]), "Unmatched ammunition loss")
        previous = r["arrows"]
    check(not losses and result["campaign"]["dragonCycle"].get("arrowsSpent", 0) == spent,
          "Unmatched ammunition total")
    report = dict(bedTick=None, terminalTick=None, terminalReason=None, cleared=None,
                  afterClearDamage=0, firstDamageTick=None, evidence=None, arrowsSpent=spent)
    def tick(r):
        return (r.get("observations") or {}).get("clientTick")
    tail = [r for r in samples if type(tick(r)) is int]
    check(all(tick(a) <= tick(b) for a,b in zip(tail,tail[1:])), "Invalid client clocks")
    first = next((r for r in tail if (r.get("dragonCycle") or {}).get("terminal") is True), None)
    if first is None:
        return report
    start = tick(first)
    state = first["dragonCycle"]
    report.update(terminalTick=start, terminalReason=state["status"])
    bed = next((r for r in trace if r["tick"] < start and pair(r["beds"])), None)
    if not bed or state["placed"] < 1 or state["placed"] != rows[0]["inventory"]["white_bed"]-first["beds"]:
        return report
    report["bedTick"] = bed["tick"]
    # A clean cycle can finish before conventional combat starts. Preserve
    # the failed fallback measurements and let the wrapper audit that win.
    if (first.get("dragon") or {}).get("id") == boss and first["dragon"]["health"] == 0:
        return report
    check((first.get("dragon") or {}).get("id") == boss and first["dragon"]["health"] > 0,
          "No live boss at handoff")
    tail = tail[tail.index(first):]
    if mixed:
        report.update(mixed_beds(trace, tail, state, result, start))
    else:
        check(all(r["beds"] == first["beds"] and r["dragonCycle"]["uses"] == state["uses"]
                  and r["dragonCycle"]["placed"] == state["placed"] for r in tail),
              "Bed work resumed after handoff")
    draws = {}
    cleared_at = None
    receipts = {r["seconds"]: [] for r in rows if r["event"] == "cleared_cap"}
    for r in rows:
        if r["event"] == "cleared_cap":
            receipts[r["seconds"]].append(r)
    for before, r in zip(tail,tail[1:]):
        req = r["dragonCycle"].get("crystalRequest") or {}
        cid = req.get("entityId")
        if type(cid) is int and start < req["tick"] <= tick(r) and r["arrows"] < before["arrows"] \
                and req["stock"] == before["arrows"] and tick(r)-req["tick"] <= 80:
            draws[cid] = req
        for receipt in receipts.get(r["seconds"], []):
            cid = receipt["crystal"]
            req = draws.get(cid)
            if not req or tick(r)-req["tick"] > 120 or cid not in result["clearedCaps"]:
                continue
            x,y,z = map(math.floor, receipt["pos"])
            if (req["cap"] != [x,y-1,z] or str(cid) in r["crystals"]
                    or not any(p["crystals"].get(str(cid)) == receipt["pos"]
                               for p in tail if tick(p) < tick(r))):
                continue
            report["cleared"] = dict(entityId=cid, drawTick=req["tick"], clearTick=tick(r))
            cleared_at = tick(r)
            break
        if cleared_at:
            break
    if cleared_at is None:
        return report
    # Avoid attributing the crystal explosion itself or an old arrow. Only
    # count fresh pressure against this boss after that tower was clear.
    actions = []
    for a,b in zip(tail,tail[1:]):
        if tick(a) < cleared_at or tick(b)-tick(a) > 45:
            continue
        if not any(p.get("targetId") in (boss,boss+1,boss+2) for p in (a,b)):
            continue
        if b["arrows"] < a["arrows"]:
            actions.append((tick(a),tick(b)+40,"dragon_ammo_loss"))
        elif b["attacks"] > a["attacks"]:
            actions.append((tick(a),tick(b)+5,"dragon_melee"))
    for a,b in zip(trace,trace[1:]):
        if a["tick"] < cleared_at+8 or not 0 < b["tick"]-a["tick"] <= 8 or a["beds"] or b["beds"]:
            continue
        if a["hp"] is None or b["hp"] is None or b["hp"] >= a["hp"] or a["dying"]:
            continue
        evidence = next((kind for lo,hi,kind in actions if lo <= a["tick"] and b["tick"] <= hi), None)
        if evidence:
            if not report["firstDamageTick"]:
                report.update(firstDamageTick=b["tick"], evidence=evidence)
            report["afterClearDamage"] += a["hp"]-b["hp"]
    return report


def mixed_beds(trace, tail, state, result, start):
    # Native counters are insufficient on their own. Look for a witnessed
    # two-piece bed followed by observed empty cells and an HP decrease.
    check(state["confirmed"] > 0 and state["placed"] >= state["uses"] >= state["confirmed"],
          "Missing native first hit")
    hit = death = None
    for a,b in zip(trace, trace[1:]):
        if b["hp"] == 0 and b["dying"] > 0:
            death = b["tick"]
        if hit or b["tick"] >= start or a["phase"] not in (3,5,6,7) or not pair(a["beds"]):
            continue
        if (b["beds"] == [] and a["hp"] is not None and b["hp"] is not None
                and 0 < b["tick"]-a["tick"] <= 8 and 0 < b["hp"] < a["hp"]):
            hit = b["tick"]
    # A block update may reach the client one observation before health.
    if hit is None:
        for a,b,c in zip(trace,trace[1:],trace[2:]):
            if (c["tick"] < start and a["phase"] in (3,5,6,7) and pair(a["beds"])
                    and b["beds"] == c["beds"] == [] and a["hp"] == b["hp"]
                    and a["hp"] is not None and c["hp"] is not None
                    and 0 < c["tick"]-a["tick"] <= 8 and 0 < c["hp"] < a["hp"]):
                hit = c["tick"]
                break
    check(hit and death and death > start, "Missing witnessed bed damage or boss death")
    frozen = ("uses","placed","confirmed","status","terminal")
    check(all(all(r["dragonCycle"][k] == state[k] for k in frozen) for r in tail)
          and all(result["campaign"]["dragonCycle"][k] == state[k] for k in frozen),
          "Changed first bed verdict")
    check(all(type(r["beds"]) is int and r["beds"] >= 0 for r in tail)
          and all(a["beds"] >= b["beds"] for a,b in zip(tail,tail[1:])),
          "Unexpected bed stock increase")
    extra = tail[0]["beds"] - tail[-1]["beds"]
    later = result["campaign"]["dragonCycle"].get("laterPerch")
    if extra or later:
        # A bed abandoned during breath consumes stock without recording
        # a use. Only the frozen first approach may supply that debit.
        unfired = state["placed"] - state["uses"]
        check(later and all(type(later.get(k)) is int and later[k] >= 0
                            for k in ("priorUses", "priorUnfired", "placed", "uses"))
              and later["priorUnfired"] == unfired and unfired in (0, 1)
              and (not unfired or (state["status"] == "budget" and state["uses"] == state["confirmed"]))
              and later["priorUses"] >= state["uses"] and later["uses"] <= later["placed"]
              and later["priorUses"] + unfired + later["placed"] == state["placed"] + extra
              and any(r["tick"] > start and r["phase"] in (0,1) for r in trace),
              "Missing later bed receipts or independent orbit")
    return dict(bedHitTick=hit, laterBeds=extra, deathTick=death)
