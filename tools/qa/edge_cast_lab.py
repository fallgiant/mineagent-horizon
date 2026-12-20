"""Fresh disposable FleetLab shoreline, supplied equipment, no commands after handoff.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 420 -- python3 -B -u tools/qa/edge_cast_lab.py VERSION --turn 0
Use --case salvage or --case deep for a nine-donor pool or a buried second source.
Use --case fan to block both side walks and require oblique donor pickups.
Use --case grade to require two rear soil cuts before the first pour.
Use --no-shovel for a hand-cut dirt opening. Set MINEAGENT_QA_TPS=100 for 5x.
Use --turn all for four sequential fresh worlds (increase the outer deadline to 1680s).
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from threading import Event
import json
import math
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
from field import check
from field_lab import NAME, lab
import ignition_stair_lab as stair
import mq
import qa_speed
import qa_incidents
from rest_lab import emit

ORIGIN = field.X, field.Y + 32, field.Z
KIT = dict(iron_pickaxe=1, iron_shovel=1, stone_axe=1, shield=1, iron_chestplate=1,
           iron_leggings=1, iron_helmet=1, iron_boots=1, cooked_porkchop=3,
           water_bucket=1, bucket=1, flint_and_steel=1, cobblestone=12, dirt=2)
FORBIDDEN = ("obsidian", "diamond", "diamond_pickaxe", "netherite_pickaxe", "fire_charge")
POLICY = dict(stair.POLICY, seconds=240, speedcast=True)
CASES = ("standard", "salvage", "deep", "fan", "grade")
GRADE = {(0,0,-2):"grass_block", (2,0,-2):"coarse_dirt"}
# Outside the working strip, directly behind each cut and on each flank.
WITNESSES = {(0,0,-4):"grass_block", (2,0,-4):"coarse_dirt",
             (-2,0,-2):"coarse_dirt", (5,0,-2):"grass_block",
             # Block alternate clean rims without obstructing either donor lane.
             (-2,0,2):"stone", (5,0,2):"stone"}
PROTECTED_COUNT = len(WITNESSES) + 6*3  # plus all three rows of the dry approach
STOPS = ((-1,0,3), (4,0,3))


def at(turn, x, y, z):
    check(turn in range(4), "Invalid quarter turn")
    for _ in range(turn):
        x, z = -z, x
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def box(turn, low, high):
    ends = list(zip(at(turn, *low), at(turn, *high)))
    return [min(v) for v in ends] + [max(v) for v in ends]


def pool(turn, case="standard"):
    check(case in CASES, "Unknown shoreline")
    depth = 4 if case == "salvage" else 6
    sources = {at(turn, x, -1, z) for x in range(4) for z in range(depth)}
    if case == "salvage":
        sources.remove(at(turn, 3, -1, 3))
    elif case == "deep":
        sources.add(at(turn, 2, -2, 0))
    return sources


def observe(turn):
    low, high = (-5, -2, -6), (8, 6, 10)
    cells = mq.ctl("blocks", *box(turn, low, high))["blocks"]
    def material(state):
        name = state.split("[")[0].removeprefix("minecraft:")
        if name == "lava" and "level=" in state and "level=0]" not in state:
            return "flowing_lava"
        return name
    return {tuple(v[:3]): material(v[3]) for v in cells}


def select(cells, name):
    return {p for p, b in cells.items() if b == name}


def validate_start(turn, cells, case="standard"):
    sources = pool(turn, case)
    check(select(cells, "lava") == sources, "Incorrect lava pool")
    for x in range(-5, 9):
        for z in range(-6, 11):
            for y in range(-2, 7):
                p = at(turn, x, y, z)
                want = "lava" if p in sources else "stone" if y < 0 else "air"
                if case=="grade":
                    want = GRADE.get((x,y,z),WITNESSES.get((x,y,z),want))
                if case=="fan" and (x,y,z) in STOPS:
                    want = "stone"
                check(cells.get(p, "air") == want, ("Contaminated shoreline", p, want, cells.get(p)))


def grade_plan(turn):
    return [dict(zip(("x","y","z"),at(turn,*p)),expected=name) for p,name in GRADE.items()]


def check_plan(plan, case="standard", turn=0):
    if case=="grade":
        check(plan.get("kind")=="speedcast" and plan.get("gradeRear")==grade_plan(turn)
              and tuple(plan.get("base",()))==at(turn,0,-1,0)
              and tuple(plan.get("observedAt",()))==at(turn,1,0,-1),
              ("Expected exact two-cut plan on the original bank",plan))
        return
    check(plan.get("kind") == "speedcast" and plan.get("compactEdge") is True,
          ("Planner did not select edge cast", plan))


def equipment(no_shovel):
    return {k: v for k, v in KIT.items() if not (no_shovel and k.endswith("_shovel"))}


def setup(proc, epoch, turn, case="standard", no_shovel=False):
    kit = equipment(no_shovel)
    field_lab.session(proc, epoch)
    field.reset()
    fills = [((-16,-3,-16), (16,8,16), "glass hollow"),
             ((-15,-2,-15), (15,-1,15), "stone"),
             ((0,-1,0), (3,-1,3 if case == "salvage" else 5), "lava")]
    if case == "salvage":
        fills.append(((3,-1,3), (3,-1,3), "stone"))
    if case == "deep":
        fills.append(((2,-3,0), (2,-3,0), "stone"))
        fills.append(((2,-2,0), (2,-2,0), "lava"))
    if case=="fan":
        fills.extend((p,p,"stone") for p in STOPS)
    if case=="grade":
        fills.extend((p,p,name) for p,name in (GRADE|WITNESSES).items())
    for a, b, block in fills:
        field.cmd(f"fill {field.xyz(box(turn, a, b))} {block}")
    start = at(turn, 1, 0, -2)
    field.cmd(f"tp @s {start[0]+.5} {start[1]} {start[2]+.5} {turn*90} 0")
    field.ticks(12)
    field.supply(**kit)
    stair.playing_tick(proc, epoch, lambda: False)
    field_lab.session(proc, epoch)
    check(field.player()["block_pos"] == list(start), "Wrong initial stance")
    for name in FORBIDDEN + ("lava_bucket", "bucket", "water_bucket", "flint_and_steel"):
        field.server_items(name, kit.get(name, 0))
    if no_shovel:
        field.server_items("iron_shovel", 0)
    for point in sorted(pool(turn, case)):
        field.expect(point, "lava[level=0]")
    if case == "deep":
        field.expect(at(turn, 2, -3, 0), "stone")
    if case=="fan":
        for stop in STOPS:
            field.expect(at(turn,*stop), "stone")
    if case=="grade":
        for point,name in (GRADE|WITNESSES).items():
            field.expect(at(turn,*point),name)
    validate_start(turn, observe(turn), case)
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    plan = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True))["next"]
    emit("fixture", epoch=epoch, turn=turn, start=start, kit=kit, noShovel=no_shovel, policy=POLICY, plan=plan,
         case=case, sources=sorted(pool(turn, case)))
    check_plan(plan,case,turn)
    if case=="fan":
        check_fan_plan(turn,plan)


def check_fan_plan(turn,plan):
    check(tuple(plan.get("base",()))==at(turn,0,-1,0)
          and type(plan.get("fanDonors")) is int and plan["fanDonors"]>0,
          ("Wrong or unconfirmed oblique plan",plan))


def read_scene(turn, cells, case="standard"):
    if case=="fan":
        check(all(cells.get(at(turn,*p))=="stone" for p in STOPS), "Missing shore obstruction")
    # Outer cooled lake cells may also turn to obsidian. Identify the ten
    # rim cells by the live aperture, independent of planner coordinates.
    aperture = select(cells, "nether_portal")
    obs = select(cells, "obsidian")
    water = select(cells, "water")
    scaffold = select(cells, "cobblestone") | select(cells, "dirt")
    scene = dict(water=sorted(water), cooled=sorted(obs), gate=sorted(aperture),
                 lava=sorted(select(cells, "lava")), scaffold=sorted(scaffold))
    if case=="grade":
        protected = {**WITNESSES, **{(x,-1,z):"stone" for x in range(-1,5) for z in range(-3,0)}}
        check(all(cells.get(at(turn,*p))==name for p,name in protected.items()),
              "Collateral bank damage")
        scene.update(gradeSoil=[cells.get(at(turn,*p),"air") for p in GRADE],
                     protectedCells=len(protected))
    return scene


def observed_recovery(prior, row):
    """Require the same confirmed water pickup on both sides of a terrain change."""
    if prior.get("action") != "player.use_item" or row.get("action") != "game.get_state":
        return False
    a = (prior.get("compactEdgeTrace") or {}).get("clicks")
    b = (row.get("compactEdgeTrace") or {}).get("clicks")
    if not a or not b or a[-1] != b[-1]:
        return False
    use = a[-1]
    return (use.get("kind") == "recoverWater" and use.get("confirmed") is True
            and use.get("tick") == prior.get("tick") and type(use.get("tick")) is int
            and use["tick"] <= use.get("observedTick", -1) <= row["tick"]
            and prior["items"].get("water_bucket") == row["items"].get("water_bucket") == 1)


def wet_donors(turn):
    """One atomic terrain read, restricted to the two layers behind the rim."""
    blocks = mq.ctl("blocks", *box(turn, (0,-1,1), (3,0,5)), timeout=3)["blocks"]
    cells = {}
    for x,y,z,state,*_ in blocks:
        check((x,y,z) not in cells, "Conflicting donor observation")
        cells[x,y,z] = state.partition("[")[0].removeprefix("minecraft:")
    cobble = select(cells, "cobblestone")
    wet = {((x,y,z), (x,y+1,z)) for x,y,z in cobble if cells.get((x,y+1,z)) == "water"}
    return cobble, wet


@contextmanager
def cooling_window(turn, previous, scale):
    # The full input / epoch / inventory audit spans 30-45 accelerated ticks.
    # Sample only while it runs, after a guarded Overworld scene and before
    # the next full read. A level switch or missing closing guard voids it.
    pairs = set()
    if (scale <= 1 or previous.get("shoreReadTick") is None
            or previous["dim"] != stair.OVER or previous["gate"]
            or previous["items"].get("cobblestone",0) or len(previous["cooled"]) < 9):
        yield pairs
        return
    stop = Event()

    def sample():
        witnessed = set()
        for _ in range(16):
            if stop.is_set():
                break
            cobble, wet = wet_donors(turn)
            witnessed = {pair for pair in witnessed if pair[0] in cobble} | wet
            if stop.wait(.015):
                break
        return witnessed

    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(sample)
        try:
            yield pairs
        finally:
            stop.set()
        pairs.update(pending.result())


def confirmed_donors(prior, row):
    window = row.get("donorWindow")
    if not window:
        return set()
    start = prior.get("shoreReadTick")
    end = row.get("shoreReadTick")
    check(type(start) is int and type(end) is int
          and prior["dim"] == row["dim"] == stair.OVER
          and start == window["since"] <= row["tick"] <= end == window["through"]
          and start < end, "Invalid donor observation window")
    final = set(map(tuple, window["stillCobble"]))
    return {tuple(p) for p,q in window["wetPairs"]
            if tuple(p) in final and tuple(q) == (p[0],p[1]+1,p[2])}


def scaffold_counts(turn, frames, case="standard"):
    # A flowing lava cell can turn to cobble after every block in the
    # hotbar has already been spent. Never discount a plug or an ambiguous
    # inventory transition. Keep every cell subject to the footprint check.
    potential = pool(turn, case) - {at(turn, x, -1, 0) for x in range(4)}
    generated = set()
    prior = frames[0]
    peak = 0
    for row in frames:
        current = set(map(tuple, row["scaffold"]))
        generated.intersection_update(current)
        # When a temporary plug dropped back into inventory, require
        # unchanged stock AND a native counter proving no placement click
        # from before the previous terrain read through the current one.
        same_clicks = (type(prior.get("beforeClicks")) is int
                       and prior["beforeClicks"] == row.get("afterClicks")
                       and (prior.get("action") == row.get("action") == "game.get_state"
                            or observed_recovery(prior, row)))
        stock = prior["items"].get("cobblestone", 0)
        if (stock == row["items"].get("cobblestone", 0) and (not stock or same_clicks)
                and prior["items"].get("dirt", 0) == row["items"].get("dirt", 0)):
            new = current - set(map(tuple, prior["scaffold"]))
            if not stock:
                generated.update(new & potential & confirmed_donors(prior, row))
            wet = set(map(tuple, prior["water"])) | set(map(tuple, row["water"]))
            generated.update(p for p in new & potential if any(
                sum(abs(a-b) for a,b in zip(p,q)) <= 1 for q in wet))
        peak = max(peak, len(current-generated))
        prior = row
    return peak, len(generated)


def gate(turn, scene):
    aperture = set(map(tuple, scene["gate"]))
    if len(aperture) != 6:
        return None
    x, y, z = map(min, zip(*aperture))
    dx = int(any(p[0] != x for p in aperture))

    def cell(i, h):
        return x + i*dx, y+h, z + i*(1-dx)

    frame = {cell(i, h) for i in (-1, 0, 1, 2) for h in ((-1, 3) if i in (0, 1) else (0, 1, 2))}
    expected = {at(turn, i, -1, 0) for i in (1, 2)}
    if {cell(0, -1), cell(1, -1)} != expected or not frame <= set(map(tuple, scene["cooled"])):
        return None
    return stair.gate({p: "obsidian" for p in frame} | {p: "nether_portal" for p in aperture})


def fan_evidence(frames):
    # Supplemental evidence is nested between two regular audited frames.
    # Never use these reads to prove a successful cast, gate, or crossing.
    timeline, traces = [], []
    for row in frames:
        burst = row.get("fanBurst") or {}
        if burst:
            check(timeline and timeline[-1]["dim"] == row["dim"] == stair.OVER,
                  "Unbracketed fan burst")
            start = timeline[-1]["shoreReadTick"]
            for sample in burst["reads"]:
                check(start <= sample["tick"] == sample["bucketReadTick"]
                      <= sample["shoreReadTick"] <= row["bucketReadTick"],
                      "Overlapping fan observations")
                start = sample["shoreReadTick"]
                timeline.append(sample)
            traces.extend(burst["traces"])
        timeline.append(row)
    return timeline, traces


def fan_proof(turn, frames, clicks):
    # Six ordinary cells remain in the first two rows once the cooling
    # anchors are excluded. A tenth scoop must reach beyond the obstructions.
    rear = {at(turn,x,-1,z) for x in range(4) for z in range(3,6)}
    bank = {at(turn,x,0,z) for x in (-1,4) for z in range(-1,3)}
    for row in frames:
        if "bucketReadTick" in row:
            check(type(row["bucketReadTick"]) is int and type(row.get("shoreReadTick")) is int
                  and row["tick"] <= row["bucketReadTick"] <= row["shoreReadTick"],
                  "Invalid fan evidence clock")
    angled = []
    observed = []
    for tick,c in sorted(clicks.items()):
        q = tuple(c["lostSources"][0])
        if q not in rear:
            continue
        check(tuple(c.get("target",()))==q and tuple(map(math.floor,c.get("feet",()))) in bank,
              ("Missing oblique pickup from the original shore",c))
        angled.append(q)
        # State, inventory, status and terrain are independent reads. A
        # paired scoop may be split across them. Bracket it with measured
        # poll boundaries and require an unbroken native bucket sequence
        # matching both independent inventory totals AND every lost cell.
        for i,a in enumerate(frames):
            start = a.get("bucketReadTick",a["tick"])
            if not 0<=tick-start<=40:
                continue
            for b in frames[i+1:i+4]:
                through = b.get("shoreReadTick",b["tick"])
                if not b["tick"]<=through<=start+40 or through<c["observedTick"]:
                    continue
                lost = set(map(tuple,a["lava"])) - set(map(tuple,b["lava"]))
                if q not in lost or len(lost)>2:
                    continue
                lava,empty = a["items"].get("lava_bucket",0),a["items"].get("bucket",0)
                matched = set()
                for t,step in sorted(clicks.items()):
                    if not start<=t<=through:
                        continue
                    cell = tuple(step["lostSources"][0])
                    if (step["observedTick"]>through or cell not in lost
                            or (step["lavaBefore"],step["emptyBefore"])!=(lava,empty)):
                        break
                    matched.add(cell)
                    lava,empty = step["lavaAfter"],step["emptyAfter"]
                else:
                    if matched==lost and (lava,empty)==(b["items"].get("lava_bucket",0),b["items"].get("bucket",0)):
                        observed.append(q)
                        break
            if q in observed:
                break
    check(len(angled)>=4 and observed, "No independent oblique source and bucket evidence")
    return dict(obliqueSources=angled, observedOblique=observed)


def pickup_receipts(traces, start, lit):
    """Merge repeated reads of one native click without extending its proof window."""
    clicks = {}
    for trace in traces:
        for c in trace.get("clicks", []):
            if c.get("kind") != "collectLava" or c.get("confirmed") is not True:
                continue
            tick, observed = c.get("tick"), c.get("observedTick")
            check(type(tick) is int and type(observed) is int and start <= tick <= observed < lit,
                  "Invalid lava pickup clock")
            prior = clicks.get(tick)
            if prior is not None:
                # edge::Trace::observe refreshes the same receipt each poll.
                # The first confirmed poll at age >= 4 retires it. Burst
                # traces arrive out of order, so keep the latest observation
                # for independent terrain/inventory bracketing. Every other
                # field must match, including JSON types (True != 1 here).
                earlier = min(prior["observedTick"], observed)
                check((prior["observedTick"] == observed or earlier - tick < 4)
                      and json.dumps(dict(prior, observedTick=observed), sort_keys=True, allow_nan=False)
                      == json.dumps(c, sort_keys=True, allow_nan=False),
                      "Conflicting lava pickup receipt")
                if observed <= prior["observedTick"]:
                    continue
            clicks[tick] = c
    # The controller cannot initiate a second scoop while still
    # confirming the previous one. A same-tick handoff is legal.
    ticks = sorted(clicks)
    check(all(clicks[a]["observedTick"] <= b for a,b in zip(ticks,ticks[1:])),
          "Overlapping lava pickup receipts")
    return clicks


def irregular_receipts(turn, case, frames, lit):
    """Cross-check the native three-action history with separate block and inventory reads."""
    center = at(turn, 2, -1, 0)
    below = at(turn, 2, -2, 0)
    startup = {at(turn, x, -1, 0) for x in range(4)} | {at(turn, x, -1, 1) for x in (1, 2)}
    donors = pool(turn, case) - startup - {below}
    salvage = case == "salvage"
    traces = [r.get("compactEdgeTrace") or {} for r in frames]
    if case == "fan":
        timeline, supplemental = fan_evidence(frames)
        traces.extend(supplemental)
    clicks = pickup_receipts(traces, frames[0]["tick"], lit["tick"])
    receipts = []
    for _, c in sorted(clicks.items()):
        check(c["unloadedSources"] == 0 and len(c["lostSources"]) == 1
              and c["emptyBefore"] == c["emptyAfter"] + 1 and c["emptyAfter"] >= 0
              and c["lavaBefore"] + 1 == c["lavaAfter"] and c["lavaBefore"] >= 0,
              ("Unproven lava pickup", c))
        loss = tuple(c["lostSources"][0])
        check(loss not in receipts and (loss in donors or (salvage and loss == center))
              and loss not in set(map(tuple, lit["lava"])), ("Unaccounted source loss", c))
        receipts.append(loss)
    check(len(receipts) == 10, ("Missing ten distinct lava pickup receipts", receipts))
    if case=="fan":
        check(any(type(t.get("fanDonors")) is int and t["fanDonors"]>0 for t in traces),
              "No native oblique run")
        return dict(pickupSources=receipts, recoveredCenter=False, buriedConversion=False,
                    **fan_proof(turn,timeline,clicks))
    if salvage:
        check(receipts[0] == center and set(receipts[1:]) == donors
              and tuple(clicks[min(clicks)]["target"]) == center
              and any(t.get("salvageRim") is True and t.get("salvaged") is True for t in traces),
              "No verified center pickup before spending all nine donors")
        # A short pickup-to-water interval can fall entirely between polls.
        # Require both the separately observed held lava and all donors still intact.
        check(any(r["items"].get("lava_bucket") == 1 and center not in set(map(tuple, r["lava"]))
                  and donors <= set(map(tuple, r["lava"])) for r in frames),
              "No carried salvage while donor field intact")
    else:
        check(any(t.get("deepDrain") is True and t.get("drainCooled") is True for t in traces)
              and any(center in set(map(tuple, r["water"])) and below in set(map(tuple, r["cooled"]))
                      and center not in set(map(tuple, r["cooled"])) for r in frames)
              and below in set(map(tuple, lit["cooled"])), "Unproven buried drain conversion")
    return dict(pickupSources=receipts, recoveredCenter=salvage, buriedConversion=not salvage)


def verify_grade(turn,frames,wet):
    expected = grade_plan(turn)
    targets = [list(at(turn,*p)) for p in GRADE]
    original = list(GRADE.values())
    check(frames[0].get("gradeSoil")==original and all(r.get("protectedCells")==PROTECTED_COUNT for r in frames),
          "Missing original soil, adjacent sentinels or continuous floor")
    swings,cleared = [],[]
    handoff = None
    for r in frames:
        trace = r.get("compactEdgeTrace") or {}
        check(trace.get("status") not in ("gradeStopped","gradeRejected"), "Abandoned grade")
        if r.get("action")=="edge.grade":
            step = trace.get("confirmedCuts")
            check(type(step) is int and 0<=step<2 and trace.get("status")=="gradingRear"
                  and trace.get("gradeRear")==expected[step:]
                  and r["gradeSoil"][:step]==["air"]*step
                  and r.get("gradeSwing")==targets[step]
                  and r["pos"]==list(at(turn,1,0,-2)), "Unverified or collateral swing")
            if not swings or swings[-1]!=step:
                swings.append(step)
        if handoff is not None:
            continue
        check(not r["water"] and not r["cooled"] and not r["gate"] and not r["items"].get("lava_bucket")
              and r["items"].get("water_bucket")==1, "Pour before both confirmed dry cuts")
        soil = r["gradeSoil"]
        # No material changes apart from the next approved cap. A poll
        # can also see the dry plug immediately after the fresh preview.
        if len(cleared)<2 and soil==["air"]*(len(cleared)+1)+original[len(cleared)+1:]:
            # The status and terrain reads are separate. The next swing
            # may already be active on the first poll showing the prior
            # removal. Its confirmedCuts and empty prefix were checked above.
            count = len(cleared)+1
            check(swings[:count]==list(range(count)), "Cap missing before swing")
            cleared.append(r["tick"])
        check(soil==["air"]*len(cleared)+original[len(cleared):], "Unexpected grading change")
        plug = at(turn,1,-1,0)
        sources = set(map(tuple,r["lava"]))
        scaffold = set(map(tuple,r["scaffold"]))
        check((sources==pool(turn) and not scaffold) or
              (len(cleared)==2 and scaffold=={plug} and sources==pool(turn)-{plug}),
              "Changed shoreline during cuts")
        if len(cleared)==2 and trace.get("status")=="active":
            handoff = r["tick"]
    check(swings==[0,1] and handoff is not None and cleared[0]<cleared[1]<=handoff<wet["tick"],
          "Missing separate soil receipts and live compact transition before water")
    return dict(graded=expected,cutTicks=cleared,compactStartTick=handoff,protectedCells=PROTECTED_COUNT)


def hand_opening(rows, lit):
    check(all(not any(k.endswith("_shovel") and v for k, v in r["items"].items())
              for r in rows), "A shovel entered the hand-cut trial")
    for row in rows[:-1]:
        t = row.get("compactEdgeTrace") or {}
        if t.get("openingResult") != "cooled":
            continue
        ready, cut, done, swings = (t.get(k) for k in (
            "openingReadyTick", "openingCutTick", "openingResultTick", "openingSwings"))
        check(all(type(v) is int for v in (ready, cut, done, swings))
              and rows[0]["tick"] < cut < done < lit["tick"]
              and 0 < swings <= done - cut and t.get("openingReturnTick") is None
              and (t.get("openingRecut") is True or ready <= cut)
              and t.get("index", 0) >= 3, "Unverified hand opening")
        return dict(handCutTick=cut, handCooledTick=done, handSwings=swings,
                    handRecut=t.get("openingRecut") is True)
    raise RuntimeError("Missing confirmed hand opening")


def verify(turn, rows, changes, events, case="standard", no_shovel=False):
    first, last = rows[0], rows[-1]
    check(first["dim"] == stair.OVER and first["pos"] == list(at(turn, 1, 0, -2))
          and first["items"] == equipment(no_shovel) and not first["cooled"] and not first["gate"]
          and not first["water"] and not first["scaffold"]
          and set(map(tuple, first["lava"])) == pool(turn, case), "Unproven empty shoreline or starting inventory")
    check(last["dim"] == stair.NETHER and len(last["pos"]) == 3
          and all(type(v) is int for v in last["pos"]) and all(r["dim"] == stair.OVER for r in rows[:-1])
          and len(changes) == 1 and changes[0]["event"] == "dimension"
          and changes[0]["from"] == stair.OVER and changes[0]["to"] == stair.NETHER,
          "No single Overworld to Nether crossing")
    check(all(r["hp"] == 20 and r["screen"] == "playing" and r["obsidian"] == 0
              and not any(r["items"].get(k, 0) for k in FORBIDDEN) for r in rows)
          and all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"] and a["seconds"] <= b["seconds"]
                  for a, b in zip(rows, rows[1:])), "Damage, clock regression or unexpected tool/material")
    check([e["id"] for e in events] == list(range(first["cursor"]+1, last["cursor"]+1))
          and all(e["type"] not in ("player_died", "world_left", "disconnected")
                  and not (e["type"] == "mission_step_started"
                           and e["data"].get("tool") in ("baritone.mine", "crafting.craft", "furnace.smelt"))
                  for e in events), "Lost mission history or conventional acquisition")
    frames = rows[:-1]
    live = [r for r in frames if r["phase"] == "speedcasting"]
    check(live, "No native speedcasting observed")
    for r in live:
        check_plan(r["plan"],case,turn)
        if case=="fan":
            check_fan_plan(turn,r["plan"])
    lit = next((r for r in frames if gate(turn, r)), None)
    check(lit and first["tick"] < lit["tick"] < changes[0]["tick"] <= last["tick"],
          "No verified edge aperture before crossing")
    proof = gate(turn, lit)
    rim = set(proof["frame"])
    permitted = {at(turn, x, y, z) for x in range(-3, 7) for y in range(-1, 6) for z in range(-3, 8)}
    peak, generated = scaffold_counts(turn, frames, case)
    check(peak <= KIT["cobblestone"] + KIT["dirt"]
          and all(set(map(tuple, r["scaffold"])) <= permitted for r in frames),
          "Excessive or distant mould")
    progress = [(r, rim.intersection(map(tuple, r["cooled"]))) for r in frames if r["tick"] <= lit["tick"]]
    wet = next((r for r, made in progress if r["water"] and len(made) < 10
                and any(sum(abs(a-b) for a,b in zip(q, p)) <= 1
                        for q in r["water"] for p in rim-made)), None)
    partial = next((r for r, made in progress if 0 < len(made) < 10), None)
    lava = next((r for r, _ in progress if r["items"].get("lava_bucket", 0)), None)
    check(wet and partial and lava and wet["tick"] < lit["tick"] and lava["tick"] < lit["tick"]
          and live[0]["tick"] <= partial["tick"] < lit["tick"]
          and len(pool(turn, case) - set(map(tuple, lit["lava"]))) >= 10,
          "Missing water contact, staged frame growth, lava pickup or source depletion")
    check(last["items"].get("water_bucket") == 1 and last["items"].get("bucket") == 1
          and not last["items"].get("lava_bucket"), "Did not recover water and both buckets")
    receipts = {}
    if case=="grade":
        receipts = verify_grade(turn,frames,wet)
    elif case!="standard":
        receipts = irregular_receipts(turn,case,frames,lit)
    if no_shovel:
        receipts.update(hand_opening(rows, lit))
    return dict(turn=turn, case=case, noShovel=no_shovel, **receipts,
                ignitionSeconds=lit["seconds"], entrySeconds=last["seconds"],
                ignitionTicks=lit["tick"]-first["tick"], entryTicks=last["tick"]-first["tick"],
                firstWaterSeconds=wet["seconds"], firstLavaSeconds=lava["seconds"],
                firstObsidianSeconds=partial["seconds"], peakScaffold=peak, generatedLakeCobble=generated,
                frame=proof["frame"], portal=proof["portal"], transition=changes[0], arrival=last["pos"])


def opening_context(turn, row, previous, result):
    """Keep evidence even when a stalled cut leaves the terrain unchanged.

    The campaign trace and terrain snapshot are separate reads. Preserve
    their own ticks, and never infer a successful cut from an input alone.
    """
    trace = row.get("compactEdgeTrace") or {}
    prior = previous.get("compactEdgeTrace") or {}
    terminal = trace.get("status") in ("actionRejected","stopped","gradeRejected","gradeStopped")
    left = previous.get("phase") == "speedcasting" and row.get("phase") != "speedcasting"
    opening = trace.get("status") == "active" and trace.get("index") in range(5)
    if not (opening or left or terminal and trace != prior):
        return None
    reply = result.get("reply") or {}
    return dict(turn=turn, tick=row["tick"], cursor=row["cursor"], phase=row["phase"],
                leftCasting=left, terminal=terminal, action=result.get("action"),
                swing=reply.get("swing"), error=reply.get("error"), reason=result.get("reason"),
                statusTick=trace.get("tick"), shoreReadTick=row.get("shoreReadTick"),
                observation=row.get("openingObservation"), trace=trace,
                priorTrace=prior if left or terminal else None,
                cooled=len(row["cooled"]), water=len(row["water"]),
                buckets={k:row["items"].get(k,0) for k in ("bucket","water_bucket","lava_bucket")})


def fan_snapshots(turn, start, stop, no_shovel):
    # Only the two independent control reads overlap. The final state of
    # each pair starts the next interval, then the full audit closes it.
    snapshots = []
    with ThreadPoolExecutor(max_workers=1) as pool:
        for _ in range(8):
            if stop.is_set():
                break
            inventory = pool.submit(field.counts)
            cells = observe(turn)
            items = inventory.result()
            end = mq.ctl("state")
            check(end["world"] == lab.WORLD and end["gamemode"] == "survival"
                  and end["dimension"] == stair.OVER and end["ticks"] >= start
                  and end["player"]["health"] == 20 and not any(items.get(k) for k in FORBIDDEN),
                  "Unsafe fan observation")
            check(not no_shovel or not any(k.endswith("_shovel") and v for k,v in items.items()),
                  "A shovel entered the hand-cut trial")
            scene = read_scene(turn,cells,"fan")
            if end["screen"] == "playing":
                snapshots.append(dict(tick=start, bucketReadTick=start, shoreReadTick=end["ticks"],
                    lava=scene["lava"], items={k:items.get(k,0) for k in ("bucket","lava_bucket")}))
            start = end["ticks"]
            if len(scene["lava"]) <= 8:
                break
    return snapshots


@contextmanager
def fan_window(turn, previous, enabled, no_shovel):
    if (not enabled or previous.get("shoreReadTick") is None or previous["gate"]
            or previous["phase"] != "speedcasting" or len(previous["scaffold"]) < 5
            or len(previous["lava"]) <= 8):
        yield None
        return
    stop = Event()
    burst = dict(traces=[])
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(fan_snapshots,turn,previous["shoreReadTick"],stop,no_shovel)
        try:
            yield burst
        finally:
            stop.set()
        burst["reads"] = pending.result()


def fan_trace(burst):
    # Keep native calls serial. Three actions can leave the history ring
    # during a single poll, even though the independent reads saw a scoop.
    if burst is None:
        return
    status = mq.call("agent.campaign_status")
    check(status["active"] is True and status["creativeSeen"] is False and status["respawns"] == 0,
          "Lost active fan campaign")
    trace = status.get("compactEdgeTrace") or {}
    clicks = [c for c in trace.get("clicks",[])
              if c.get("kind") == "collectLava" and c.get("confirmed") is True]
    if clicks:
        burst["traces"].append(dict(clicks=clicks))


def fan_observe(turn,row):
    # The campaign and input audits can take longer than two scoops. Start
    # the evidence clock after those audits, before either independent read.
    start = mq.ctl("state")
    check(start["world"]==lab.WORLD and start["gamemode"]=="survival"
          and start["dimension"] in (stair.OVER,stair.NETHER)
          and start["ticks"]>=row["tick"], "Changed fan session")
    row["bucketReadTick"] = start["ticks"]
    with ThreadPoolExecutor(max_workers=1) as reads:
        inventory = reads.submit(field.counts)
        cells = observe(turn)
        row["items"] = inventory.result()
    return cells,start["dimension"]


def shore_read(turn,case,row,previous,cursors,changes,paired=None, no_shovel=False, cooling=False):
    cells,dimension = paired if paired is not None else (observe(turn),stair.OVER)
    if no_shovel or cooling or case in ("grade","fan"):
        # The initial player sample can precede the dimension change while
        # the terrain read already refers to the Nether. Never interpret
        # that read as a missing Overworld obstruction or evidence of entry.
        end = mq.ctl("state")
        check(end["world"]==lab.WORLD and end["gamemode"]=="survival"
              and end["ticks"]>=row.get("bucketReadTick",row["tick"])
              and (dimension==stair.OVER or end["dimension"]==dimension), "Changed shoreline session")
        if end["dimension"]==stair.NETHER:
            stair.audit(cursors,changes)
            check(row["hp"]==20 and row["screen"]=="playing" and row["obsidian"]==0
                  and not any(row["items"].get(k,0) for k in FORBIDDEN)
                  and row["cursor"]>=previous["cursor"] and row["tick"]>=previous["tick"]
                  and len(changes)==1 and gate(turn,previous)
                  and row["tick"]<=changes[0]["tick"]<=end["ticks"],
                  "Unverified transition during terrain read")
            emit("shore_transition",tick=row["tick"],through=end["ticks"])
            return None  # require a new fully guarded Nether sample
        check(end["dimension"]==stair.OVER, "Unexpected shoreline dimension")
        row["shoreReadTick"] = end["ticks"]
        # Reuse the transition guard read. No extra calls, commands or
        # material-change requirement during the short cut window.
        trace = row.get("compactEdgeTrace") or {}
        if (trace.get("index") in range(5) and trace.get("status") == "active"
                or previous.get("phase") == "speedcasting" and trace.get("status") != "active"):
            player = end.get("player") or {}
            pick = end.get("looking_at") or {}
            row["openingObservation"] = dict(
                plug=cells.get(at(turn,1,-1,0)), source=cells.get(at(turn,2,-1,0)),
                position=player.get("position"), yaw=player.get("yaw"), pitch=player.get("pitch"),
                sneaking=player.get("sneaking"), grounded=player.get("on_ground"),
                pickKind=pick.get("kind"), block=pick.get("block"), mining=end.get("mining"))
    scene = read_scene(turn,cells,case)
    if "donorWindow" in row:
        row["donorWindow"].update(through=row["shoreReadTick"],
            stillCobble=sorted(select(cells, "cobblestone") & pool(turn, case)))
    return scene


def trial(proc, epoch, turn, case="standard", no_shovel=False):
    setup(proc, epoch, turn, case, no_shovel)
    speed = qa_speed.accelerate(mq.call)
    scale = speed["multiplier"] if speed else 1
    if speed:
        emit("speed", turn=turn, case=case, speed=speed)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    first = stair.sample(proc, epoch, False)
    check(first is not None, "No pre-campaign sample")
    first.update(read_scene(turn, observe(turn), case), items=field.counts(), seconds=0, plan={})
    rows, events, changes = [first], [], []
    after = first["cursor"]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    try:
        while time.monotonic()-began < POLICY["seconds"]-5:
            with (cooling_window(turn,rows[-1],scale) as wet_pairs,
                  fan_window(turn,rows[-1],case=="fan" and scale>1,no_shovel) as burst):
                fan_trace(burst)
                time.sleep(.06 / scale)
                row = stair.sample(proc, epoch, True)
                fan_trace(burst)
                stair.audit(cursors, changes)
                if row is None:
                    continue
                check(row["tick"] - first["tick"] <= (POLICY["seconds"]-5)*20,
                      "Exceeded in-game entry budget")
                row["seconds"] = round(time.monotonic()-began, 3)
                if case!="fan" or row["dim"]!=stair.OVER:
                    row["items"] = field.counts()
                if row["dim"] == stair.OVER:
                    status = mq.call("agent.campaign_status")
                    row["compactEdgeTrace"] = status.get("compactEdgeTrace")
                    result = status.get("lastResult") or {}
            if row["dim"] == stair.OVER:
                if burst:
                    row["fanBurst"] = burst
                if wet_pairs:
                    row["donorWindow"] = dict(since=rows[-1]["shoreReadTick"], wetPairs=sorted(wet_pairs))
                paired = fan_observe(turn,row) if case=="fan" else None
                scene = shore_read(turn,case,row,rows[-1],cursors,changes,paired,no_shovel,
                                   cooling=bool(wet_pairs) or (scale>1 and not row["items"].get("cobblestone")))
                if scene is None:
                    continue
                row.update(scene, phase=status["phase"], plan=result.get("next") or {})
                context = opening_context(turn,row,rows[-1],result)
                if context is not None:
                    emit("opening_context", **context)
                if case=="grade":
                    row.update(action=result.get("action"), gradeSwing=(result.get("reply") or {}).get("swing"))
                if row["phase"] == "speedcasting":
                    check_plan(row["plan"],case,turn)
                if (burst or case=="grade" and (row["gradeSoil"]!=rows[-1]["gradeSoil"]
                        or row.get("gradeSwing")!=rows[-1].get("gradeSwing"))
                        or any(row[k] != rows[-1][k] for k in ("water", "cooled", "gate", "lava", "scaffold", "items"))):
                    emit("shore", turn=turn, **row)
            rows.append(row)
            if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
                page = mq.call("agent.wait", after=after, all=True, limit=128)
                check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                      "Lost native events")
                events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
                after = row["cursor"]
            if row["dim"] == stair.NETHER:
                break
        else:
            raise RuntimeError("Timed out before Nether entry")
        check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
        stair.audit(cursors, changes)
        return dict(verify(turn, rows, changes, events, case, no_shovel), speed=speed)
    except Exception:
        emit("failure_context", turn=turn, elapsed=round(time.monotonic()-began, 3),
             last=rows[-1], changes=changes, samples=len(rows),
             peakObsidian=max(len(r.get("cooled", [])) for r in rows))
        if lab.owns_control(proc, NAME):
            try:
                emit("diagnostic", campaign=mq.call("agent.campaign_status", timeout=2),
                     navigation=mq.call("baritone.get_status", timeout=2))
            except Exception as exc:
                emit("diagnostic", unavailable=str(exc))
        raise


def run(version, turn, case="standard", no_shovel=False):
    check(field.INSTANCE==mq.INSTANCE==NAME, "Wrong compact edge session")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing resources")
    lab.CACHE.mkdir(parents=True, exist_ok=True, mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE, prefix="edge-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp", prefix="edge-") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, lambda:False)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, turn, case, no_shovel)
            finally:
                try:
                    lab.shutdown(proc, NAME)
                finally:
                    if proc.returncode is not None:
                        qa_incidents.retain(game)
            check(proc.returncode==0, "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, epoch=epoch, version=version, quarterTurns=turn, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--turn", choices=["0", "1", "2", "3", "all"], default="0")
    parser.add_argument("--case", choices=CASES, default="standard")
    parser.add_argument("--no-shovel", action="store_true", help="Require a verified hand-cut dirt opening")
    args = parser.parse_args()

    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupt)
    outcomes = []
    for turn in (range(4) if args.turn == "all" else [int(args.turn)]):
        try:
            result = run(args.version, turn, args.case, args.no_shovel)
        except (Exception, KeyboardInterrupt) as exc:
            result = dict(passed=False, version=args.version, turn=turn, case=args.case, noShovel=args.no_shovel, reason=str(exc))
            if isinstance(exc, KeyboardInterrupt):
                emit("verdict", **result)
                sys.exit(1)
        emit("verdict", **result)
        outcomes.append(result)
    if args.turn == "all":
        emit("rotation_summary", passed=sum(r["passed"] for r in outcomes), total=len(outcomes),
             entrySeconds=[r.get("entrySeconds") for r in outcomes])
    sys.exit(int(not all(r["passed"] for r in outcomes)))
