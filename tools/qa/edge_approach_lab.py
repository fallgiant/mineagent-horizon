"""Supplied autonomous compact lake approaches in disposable FleetLab copies.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 1800 -- python3 -B -u tools/qa/edge_approach_lab.py VERSION --case all

The only campaign instruction is a credits goal with ordinary survival permissions.
No supplied destinations, clicks, movement, gear changes or commands after setup.
--case late starts with a diamond pick, three obsidian and zero remaining
lake scouting legs. Its two-layer pool supports only the front centre pair.
Random ticks are off for that case to isolate the fixed grassy rim from
lava ignition. Scheduled fluid updates and fire damage remain enabled.

Explicit --case fire-timeout and --case fire start at the rear bank with
one flame. They are supplied safety tests, separate from --case all approaches.
Timeout freezes fire spread and requires a passive 100-tick refusal.
Recovery uses scheduled fire ticks and rain, whose outcome is stochastic.
Only a witnessed clearance, resumed compact cast and Nether arrival pass.
"""
import argparse
import math
import os
from pathlib import Path
import re
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import edge_cast_lab as edge
from expedition import random_tick_speed
from edge_cast_lab import NAME, lab, field, field_lab, mq, stair, check, emit

KIT = {k: v for k, v in edge.KIT.items() if k not in ("dirt", "iron_shovel")}
KIT["cobblestone"] = 14
POLICY = dict(edge.POLICY)
CASES = {"ridge": (20, 2), "gully": (44, 3), "mixed": (24, 2), "dry": (34, 2), "late": (18, 0)}
FIRE_CASES = ("fire", "fire-timeout")
DRY_KIT = dict(KIT, bucket=2)
del DRY_KIT["water_bucket"]
FORBIDDEN = edge.FORBIDDEN + ("dirt",)


# Match the late_diamond_load regression including its five empty storage
# slots. The explicit zero cap reproduces exhaustion without a prior survey.
LATE_KIT = dict(bucket=1, water_bucket=1, cobblestone=289, flint_and_steel=1, dirt=47,
                diamond_pickaxe=1, stone_axe=1, iron_chestplate=1, shield=1, bread=3,
                obsidian=3, crafting_table=1, furnace=1, iron_boots=1, iron_leggings=1,
                iron_helmet=1, acacia_log=1, andesite=29, cobbled_deepslate=37,
                diorite=16, granite=22, iron_pickaxe=1, stone_pickaxe=1, wooden_pickaxe=1,
                gravel=11, cooked_chicken=1, feather=2)
LATE_POLICY = dict(POLICY, lakeSearchLegs=0)


def at(x, y, z):
    return edge.at(0, x, y, z)


DEEP = {at(x, -2, z) for x in range(4) for z in range(6) if z or x not in (1, 2)}
LIP = [at(x, 0, -1) for x in (1, 2)]
FLAME = at(1, 1, -1)
LIP_TRIM = [dict(zip(("x", "y", "z"), p), expected="short_grass") for p in LIP]


# Only these two plants obstruct work. The two outer plants mark walkable
# shoulders and must survive clearing, before water may legitimately spread.
WORK = {(1, 0, -1): "short_grass", (2, 0, -2): "fern"}
SHOULDERS = {(0, 0, -2): "fern", (3, 0, -2): "short_grass"}
PLANTS = WORK | SHOULDERS
SHELF = {(0, -1, 4), (0, -1, 5), (1, -1, 5)}


# Two adjacent sources, no infinite refill. The far source lies on a
# survey ray while the nearer one is already outside the local fill scan.
SPRING = (at(5, 1, -25), at(5, 1, -24))


def spring():
    blocks = mq.ctl("blocks", *SPRING[0], *SPRING[1])["blocks"]
    sources = []
    for x, y, z, state in blocks:
        state = state.removeprefix("minecraft:")
        check((x, y, z) in SPRING and (state == "air" or state.startswith("water[level=")),
              "Unexpected spring block")
        if state == "water[level=0]":
            sources.append((x, y, z))
    return sorted(sources)


def pool(case):
    return edge.pool(0) - ({at(*p) for p in SHELF} if case == "mixed" else set())


def mixed_blocks():
    for p in sorted(SHELF):
        yield p, "andesite"
    for (x, y, z), plant in PLANTS.items():
        yield (x, y-1, z), "podzol" if plant == "fern" else "coarse_dirt"
        yield (x, y, z), plant


def validate_start(case, cells):
    # Validate every modification before comparing the remaining cells to
    # the unchanged rectangular control fixture.
    baseline = cells.copy()
    if case == "mixed":
        for p, material in mixed_blocks():
            check(cells.get(at(*p)) == material, ("Wrong natural shoreline", p, material))
            baseline[at(*p)] = "lava" if p in SHELF else "stone" if p[1] < 0 else "air"
    if case in FIRE_CASES or case == "late":
        for p in DEEP:
            check(cells.get(p) == "lava", ("Missing deep source", p))
            baseline[p] = "stone"
        for x, y, z in LIP:
            check(cells.get((x,y,z)) == "short_grass" and cells.get((x,y-1,z)) == "coarse_dirt",
                  "Missing grass at the only shallow lip")
            baseline[x,y,z] = "air"
            baseline[x,y-1,z] = "stone"
    edge.validate_start(0, baseline)


def scene(case, cells):
    row = edge.read_scene(0, cells)
    if case in FIRE_CASES or case == "late":
        # Count the surface sources independently so the second layer
        # cannot be mistaken for additional casting progress.
        fire = edge.select(cells, "fire") | edge.select(cells, "soul_fire")
        if case in FIRE_CASES:
            row["fires"] = sorted(fire)
        else:
            check(not fire, ("Fire on the supplied late bank", sorted(fire)))
        sources = set(row["lava"])
        row.update(lava=sorted(sources-DEEP), deepLava=sorted(sources & DEEP),
                   plants=[cells.get(p, "air") for p in LIP])
    if case == "mixed":
        row["plants"] = [cells.get(at(*p), "air") for p in PLANTS]
        check(all(cells.get(at(*p)) == "andesite" for p in SHELF), "Rock shelf changed")
    return row


def start(case):
    if case in FIRE_CASES:
        return at(1, 0, -2)
    distance, height = CASES[case]
    return at(1, height, -distance)


def layout(case):
    if case in FIRE_CASES:
        yield from layout("late")
        # Leave the flame exposed to rain. No post-start extinguishing.
        if case == "fire":
            yield (1, 9, -1), (1, 9, -1), "air"
        return
    # At least six layers of soil under the starting ridge. The scout
    # cannot count a buried stone supply as part of the carried kit.
    distance, height = CASES[case]
    rear = -distance-8
    yield (-11, -8, rear-1), (11, 9, 12), "glass hollow"
    yield (-10, -7, rear), (10, -1, -7), "dirt"
    yield (-10, -7, -6), (10, -1, 11), "stone"
    if case == "late":
        yield (1, -1, -1), (2, -1, -1), "coarse_dirt"
        yield (1, 0, -1), (2, 0, -1), "short_grass"
        yield (0, -2, 1), (3, -2, 5), "lava"
        for x in (0, 3):
            yield (x, -2, 0), (x, -2, 0), "lava"
        yield (0, -1, 0), (3, -1, 5), "lava"
        return
    levels = [-10, -15] if case != "gully" else [-17, -26, -36]
    for h, end in enumerate(levels):
        yield (-10, h, rear), (10, h, end), "dirt"
    # An off-axis shoulder creates relief outside the chosen straight line.
    yield (-8, height, -distance-2), (-4, height, -distance+3), "grass_block"
    if case == "dry":
        yield (5, 1, -25), (5, 1, -24), "water"
    if case == "gully":
        # A three-block drop cuts the direct line. Both flanks remain open.
        yield (-1, -1, -32), (3, 1, -29), "air"
    if case == "mixed":
        # Place the shelf before filling so lava cannot replace its rock.
        for p, material in mixed_blocks():
            yield p, p, material
        yield (0, -1, 0), (3, -1, 3), "lava"
        yield (1, -1, 4), (3, -1, 4), "lava"
        yield (2, -1, 5), (3, -1, 5), "lava"
    else:
        yield (0, -1, 0), (3, -1, 5), "lava"


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    if case in FIRE_CASES or case == "late":
        # This is a disposable copy. Keep scheduled fluid ticks and damage
        # active throughout, but remove the lottery of igniting the fixture
        # while the series-15 pack is supplied. Never extinguish live fire.
        field.cmd("gamerule minecraft:random_tick_speed 0")
        check(random_tick_speed() == 0, "Failed to isolate random lava ignition")
        emit("fixture_rule", case=case, randomTickSpeed=0)
    for a, b, material in layout(case):
        field.cmd(f"fill {field.xyz(edge.box(0, a, b))} {material}")
    x, y, z = start(case)
    field.cmd(f"tp @s {x+.5} {y} {z+.5} 137 0")
    field.ticks(12)
    kit = LATE_KIT if case == "late" else DRY_KIT if case == "dry" else KIT
    if case == "late":
        for name, count in kit.items():
            for n in range(0, count, 64):
                field.give(name, min(count-n, 64))
        field.inventory(kit)
    else:
        field.supply(**kit)
    stair.playing_tick(proc, epoch, lambda: False)
    field_lab.session(proc, epoch)
    check(field.player()["block_pos"] == [x, y, z], "Wrong approach start")
    field.expect((x, y-1, z), "stone" if case in FIRE_CASES else "dirt")
    if case == "gully":
        for i in (-1, 1, 3):
            for j in (-32, -29):
                field.expect(at(i, -2, j), "dirt")
                for h in (-1, 0, 1):
                    field.expect(at(i, h, j), "air")
        for i in (-2, 4):
            field.expect(at(i, 1, -30), "dirt")
    for name in FORBIDDEN + ("iron_shovel", "lava_bucket", "cobblestone", "water_bucket", "bucket"):
        field.server_items(name, kit.get(name, 0))
    if case == "dry":
        for p in SPRING:
            field.expect(p, "water[level=0]")
    if case == "mixed":
        for p, material in mixed_blocks():
            field.expect(at(*p), material)
    for p in pool(case):
        field.expect(p, "lava[level=0]")
    validate_start(case, edge.observe(0))
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    policy = LATE_POLICY if case == "late" else POLICY
    if case == "late":
        plan = mq.call("agent.progression", **dict(policy, goal="dragon", creditsRun=True,
                                                    pinnedGather=True, surveyLakes=False))
        check_late_scout(plan["next"])
        emit("preflight", case=case, plan=plan["next"], policy=policy)
    if case in FIRE_CASES:
        radius = 0 if case == "fire-timeout" else 128
        rule = "minecraft:fire_spread_radius_around_player"
        field.cmd(f"gamerule {rule} {radius}")
        text = field.cmd(f"gamerule {rule}").get("chat", [""])[-1]
        check(rule.split(":")[1] in text and re.findall(r"-?\d+", text) == [str(radius)],
              ("Unverified spread radius", text))
        if case == "fire":
            field.cmd("weather rain")
        emit("fixture_rule", case=case, fireSpreadRadius=radius, rainRequested=case=="fire")
        # Equip before ignition to avoid spending the initial 30–39 scheduled
        # ticks on inventory slot swaps. Observe the same total supplied kit.
        mq.call("inventory.organize_survival")
        field.until("supplied armor equipped", lambda: mq.ctl("inventory"),
                    lambda inv: sum(bool(a.get("item")) for a in inv["armor"]) == 4
                    and (inv.get("offhand") or {}).get("item") == "minecraft:shield")
        field.inventory(kit)
        stair.playing_tick(proc, epoch, lambda: False)
        # Last setup command. Give the first scheduled tick as much time as possible.
        field.cmd(f"setblock {field.xyz(FLAME)} fire[age=15]")
    emit("fixture", epoch=epoch, case=case, start=start(case), goal=policy, kit=kit, terrain=list(layout(case)))


def verify_trim(frames, cast):
    expected = [dict(zip(("x", "y", "z"), at(*p)), expected=id_) for p, id_ in WORK.items()]
    check(cast["plan"].get("trim") == expected, "Missing exact mixed-plant trim plan")
    start = frames.index(cast)
    check(all(r["plants"] == list(PLANTS.values()) for r in frames[:start]), "Premature clearing")
    remaining = list(WORK.values())
    cleared = None
    for r in frames[start:]:
        if r["water"] or r["cooled"]:
            break
        # A sample can straddle the first dry plug. That changes one source
        # without washing away any plant. Reject every other lake change.
        plug = at(1, -1, 0)
        sources = set(map(tuple, r["lava"]))
        check(sources == pool("mixed") or (sources == pool("mixed") - {plug}
              and plug in set(map(tuple, r["scaffold"]))), "Unexpected lake change during trim")
        check(r["plants"][2:] == list(SHOULDERS.values()), "Collateral shore clearing")
        current = r["plants"][:2]
        check(all(now in (old, "air") for old, now in zip(remaining, current)), "Unexpected work cell")
        if current == ["air", "air"] and cleared is None:
            cleared = r["seconds"]
        remaining = current
    check(cleared is not None, "Missing dry cleared shore before water")
    return dict(trimSeconds=cleared, trimmed=expected)


def verify_handoffs(case, walk, events=()):
    # Positions and campaign status are sampled on separate calls. At arrival,
    # the previous destination can still be present, or the next one can
    # already be published. Anchor the handoff to the last exploring sample.
    previous = None
    moving = set()
    for i, row in enumerate(walk[:-1]):
        pos, phase = row["pos"], row["phase"]
        if previous is None and not row.get("strategy") and pos == walk[0]["pos"]:
            continue
        if phase == "exploring":
            check(row.get("strategy") in ("surface_forage", "survey_bank", "approach_bank")
                  and row.get("destination") and len(row["destination"]) == 3,
                  "Missing active travel evidence")
            previous = row
            if row["strategy"] == "approach_bank":
                moving.add(tuple(pos))
            continue
        check(previous is not None, "No exploring sample before handoff")
        target = previous["destination"]
        # Position can precede the status read by a few ticks. Only accept
        # an earlier travel sample when the exact target was reached in the
        # intervening event window and we can see the same journey ending.
        if (phase == "mission" and row.get("samplePhase") == "exploring"
                and row.get("sampleStrategy") == previous["strategy"]
                and any(e["type"] == "navigation_arrived"
                        and row["cursor"] < e["id"] <= walk[i+1]["cursor"]
                        and e["data"].get("position") == target for e in events)):
            pos = target
        # The game reports integer feet cells, including diagonal arrivals.
        check(pos[1] == target[1] and max(abs(pos[j]-target[j]) for j in (0,2)) <= 1,
              "Non-travel phase away from the observed destination")
        if case == "dry" and any(math.dist(pos, p) <= 5 for p in SPRING):
            check(phase in ("mission", "settling_at_bank", "endgame", "replanning")
                  and row.get("strategy") in (None, "approach_bank", "surface_forage", "survey_bank")
                  and (phase != "endgame" or row.get("plan", {}).get("operation") == "fill_bucket"),
                  "Unexpected refill handoff")
            continue
        following = walk[i+1]
        check(phase == "mission" and row.get("destination")
              and walk[i-1]["phase"] == "exploring"
              and (following["phase"] == "speedcasting" and previous["strategy"] == "approach_bank"
                   or following["phase"] == "exploring" and following.get("destination") != target)
              and (row["strategy"], row["destination"]) in (
                  (previous["strategy"], target),
                  (following.get("strategy"), following.get("destination"))),
              "Mission outside a verified approach handoff")
    check(len(moving) >= 2, "No observed movement on bank approach")


def verify_refill(walk):
    first, cast = walk[0], walk[-1]
    before = walk[:-1]
    sources = [list(map(tuple, r.get("spring", []))) for r in before]
    check(sources[0] == list(SPRING), "Missing initial water sources")
    # Inventory and block reads are not atomic. Require both receipts on a
    # pre-cast sample and an observed visit near the missing source.
    filled = next((i for i, r in enumerate(before) if r["items"].get("water_bucket")), None)
    depleted = next((i for i, cells in enumerate(sources) if len(cells) == 1), None)
    check(filled and depleted and abs(filled-depleted) <= 1, "Missing paired refill receipts")
    receipt = max(filled, depleted)
    lost = set(SPRING) - set(sources[depleted])
    check(len(lost) == 1, "Wrong refill source")
    source = lost.pop()
    for i, r in enumerate(before):
        items = r["items"]
        check(items.get("bucket") == (2 if i < filled else 1)
              and items.get("water_bucket", 0) == int(i >= filled)
              and items.get("cobblestone") == 14 and not items.get("lava_bucket")
              and sources[i] == (list(SPRING) if i < depleted else sources[depleted]),
              "Unverified refill or premature material use")
    check(first["tick"] < before[receipt]["tick"] < cast["tick"]
          and before[receipt]["afterClicks"] > first["afterClicks"]
          and any(math.dist(r["pos"], source) <= 5 for r in before[min(filled,depleted)-1:receipt+1]),
          "No nearby native bucket use")
    # A fill can include a short stand adjustment or mission handoff.
    # Require observed destinations on both independent approaches.
    active = [(i, r) for i, r in enumerate(before) if r["phase"] == "exploring"]
    check(all(r.get("strategy") in ("approach_bank", "surface_forage", "survey_bank")
              and r.get("destination") for _, r in active)
          and any(i < receipt and math.dist(r["destination"], source) <= 5 for i, r in active)
          and any(i >= receipt and r["strategy"] == "approach_bank"
                  and math.dist(r["destination"], at(1,0,-2)) <= 5 for i, r in active),
          "Missing autonomous spring to lake handoff")
    return dict(refillSeconds=before[receipt]["seconds"], refillTick=before[receipt]["tick"],
                springSource=source)


def check_late_scout(nxt):
    check(nxt.get("kind") == "scout" and not nxt.get("seekLake") and
          nxt.get("lookFor") == ["obsidian", "lava"], ("Wrong conventional survey", nxt))


def verify_late(walk, frames, events):
    starts = [e["data"] for e in events if e["type"] == "campaign_started"]
    check(len(starts) == 1 and starts[0].get("current") == LATE_POLICY
          and starts[0].get("lakeLegs") == 0, "Wrong survey budget or permissions")
    plans = [e["data"] for e in events if e["type"] == "mission_ended"]
    check(len(plans) >= 2 and all((p.get("lastPlanSnapshot") or {}).get("surveyLakes") is False
          for p in plans[:2]), "Fast survey was still active")
    check_late_scout(plans[0]["next"])
    rear = at(1, 0, -2)
    check(plans[0]["lastPlanSnapshot"]["block"] == list(start("late"))
          and plans[1]["lastPlanSnapshot"]["block"] == list(rear)
          and any(tuple(r.get("destination") or []) == rear and r["strategy"] == "approach_bank"
                  for r in walk[:-1]), "Missing direct approach to deep rim")
    first_cast = plans[1]["next"]
    edge.check_plan(first_cast)
    check(first_cast.get("plug") == "dirt" and first_cast.get("trim") == LIP_TRIM
          and all((p.get("next") or {}).get("kind") != "cast_obsidian" for p in plans)
          and not any(e["type"] == "block_mined" for e in events), "Cooling or unrelated mining")
    check(all(set(map(tuple, r["deepLava"])) == DEEP and r["plants"] == ["short_grass"]*2
              for r in walk[:-1]), "Deep bank disturbed before compact cast")
    dry = next((r for r in frames[frames.index(walk[-1]):] if r["plants"] == ["air"]*2), None)
    check(dry and not dry["water"] and not dry["cooled"], "No dry trim receipt")
    return dict(surveyBudget=0, randomTickSpeed=0, deepSources=len(DEEP), originalObsidian=3,
                lateLaunch=first_cast, trimSeconds=dry["seconds"])


def sample_fire(epoch, row):
    bridge = mq.call("mineagent.bridge_status")
    check(bridge["epoch"] == epoch and bridge["instance"] == NAME, "Fire audit epoch changed")
    adapter = bridge["adapter"]
    row.update(nativeTick=mq.call("game.get_state", entities=False)["tick"],
               heldKeys=adapter["held"].split(","), lastControls=adapter["lastControls"])


def idle_inputs(keys, controls):
    return (not set(keys).intersection({"key.use", "key.attack"})
            and not any(k+"=true" in controls for k in
                        ("attack_click", "attack_hold", "use_click", "use_hold")))


def finish_watch(epoch, first, previous):
    """Switch from slow terrain scans to native probes near the deadline."""
    watch = previous["compactEdgeTrace"]
    probes = []
    until = time.monotonic()+10
    while time.monotonic() < until:
        state = mq.call("game.get_state", entities=False)
        bridge = mq.call("mineagent.bridge_status")
        check(bridge["epoch"] == epoch and bridge["instance"] == NAME and bridge["inWorld"]
              and bridge["player"] == "CourseQA2", "Changed client during timeout")
        adapter = bridge["adapter"]
        check(state["dimension"] == stair.OVER and state["health"] == 20 and not state["creative"]
              and not state["dead"] and state["block"] == first["pos"] and not state["usingItem"]
              and adapter["useClicks"] == first["beforeClicks"]
              and idle_inputs(adapter["held"].split(","), adapter["lastControls"]),
              "Action, displacement or damage in deadline probe")
        status = mq.call("agent.campaign_status")
        trace = status.get("compactEdgeTrace") or {}
        stopped = trace.get("status") == "shoreFireTimeout"
        if stopped:
            # End control on the very next request. Inventory, terrain and
            # the complete event tail are audited after the release.
            check(mq.call("agent.campaign_cancel")["active"] is False, "Watch still running")
            cancelled = mq.call("game.get_state", entities=False)["tick"]
        check(status["active"] and not status["creativeSeen"] and status["respawns"] == 0,
              "Stopped or unsafe watch")
        check(all(trace.get(k) == v for k,v in watch.items() if k != "status"),
              "Changed deadline or bank in native probe")
        check(stopped or (trace == watch and status["phase"] == "speedcasting"
              and (status.get("lastResult") or {}).get("action") == "game.get_state"),
              "Watch interrupted before deadline")
        probe = dict(tick=state["tick"], held=adapter["held"], controls=adapter["lastControls"],
                     clicks=adapter["useClicks"], status=trace["status"])
        probes.append(probe)
        emit("deadline_probe", **probe)
        if stopped:
            return status, dict(deadlineProbes=probes, cancelledTick=cancelled)
    raise RuntimeError("No native deadline receipt")


def verify_fire(case, rows):
    first = rows[0]
    check(first["fires"] == [FLAME] and first["plants"] == ["short_grass"]*2,
          "No single live fire over the grass at handoff")
    trace = lambda r: r.get("compactEdgeTrace") or {}
    waiting = [r for r in rows if trace(r).get("status") == "waitingForShoreFire"]
    check(len(waiting) >= 2 and waiting[-1]["nativeTick"] > waiting[0]["nativeTick"],
          "No sustained native fire wait")
    since = trace(waiting[0])["since"]
    check(type(since) is int and since >= first["nativeTick"], "Stale wait")
    target = dict(kind="speedcast", waitForShoreFire=list(FLAME), observedAt=list(LIP[0]),
                  base=list(at(0,-1,0)), limitTicks=100)
    deadline = case == "fire-timeout"
    terminal = rows[-1] if deadline else next((r for r in rows if trace(r).get("status") == "active"), None)
    check(terminal and rows.index(terminal) > rows.index(waiting[-1]), "Missing single watch handoff")
    stop = rows.index(terminal)
    check(rows[rows.index(waiting[0]):stop] == waiting and all(
          a["nativeTick"] <= b["nativeTick"] for a,b in zip(rows[:stop],rows[1:stop+1])),
          "Interrupted wait or native clock regression")
    for r in rows[:stop+int(deadline)]:
        t = trace(r)
        check(r["pos"] == first["pos"] and r["items"] == KIT and r["hp"] == 20
              and not any(r[k] for k in ("water","scaffold","cooled","gate"))
              and set(map(tuple, r["lava"])) == pool(case) and set(map(tuple, r["deepLava"])) == DEEP
              and r["beforeClicks"] == r["afterClicks"] == first["beforeClicks"]
              and idle_inputs(r["heldKeys"], r["lastControls"]),
              "Action, displacement, damage or world edit during fire wait")
        check(r["fires"] == [FLAME] or (not deadline and not r["fires"]), "Fire spread or vanished")
        check(r["plants"][1] == "short_grass" and (r["plants"][0] == "short_grass"
              or (not r["fires"] and r["plants"][0] == "air")), "Premature trim")
        if t.get("status") == "waitingForShoreFire" or r is terminal:
            check(all(t.get(k) == v for k,v in target.items()) and t.get("since") == since,
                  "Changed fire, rim or deadline")
        if r["phase"] == "speedcasting" and r is not terminal:
            check(t.get("status") == "waitingForShoreFire", "Missing native wait receipt")
        if t.get("status") == "waitingForShoreFire":
            check(r["phase"] == "speedcasting" and r["observedAction"] == "game.get_state"
                  and since <= r["nativeTick"] < since+110, "Non-passive or unbounded wait")
    check(any(r["fires"] for r in waiting), "Wait not witnessed on burning shore")
    elapsed = terminal["nativeTick"]-since
    proof = dict(watchSince=since,
                 watchSamples=len(waiting), observedHandoffTicks=elapsed, waitUseClicks=0)
    if deadline:
        # Native receipt time precedes the slower bridge and terrain reads.
        ended = trace(terminal).get("ended")
        probes = terminal.get("deadlineProbes") or []
        cancelled = terminal.get("cancelledTick")
        check(trace(terminal).get("status") == "shoreFireTimeout" and type(ended) is int
              and 100 <= ended-since <= 104 and type(cancelled) is int
              and ended <= cancelled <= ended+6 and cancelled <= terminal["nativeTick"] <= ended+30
              and probes and probes[-1]["status"] == "shoreFireTimeout"
              and all(p["status"] == "waitingForShoreFire" for p in probes[:-1])
              and all(p["clicks"] == first["beforeClicks"] and idle_inputs(p["held"].split(","), p["controls"])
                      for p in probes), "Missing bounded passive timeout")
        ticks = [waiting[-1]["nativeTick"]] + [p["tick"] for p in probes] + [cancelled]
        check(all(0 <= b-a <= (14 if i==0 else 7) for i,(a,b) in enumerate(zip(ticks,ticks[1:])))
              and ticks[-2] >= since+95, "Missing final watch samples")
        proof.update(observedHandoffTicks=ended-since, postCancelAuditTick=terminal["nativeTick"])
        return dict(**proof, outcome="safe_timeout", enteredNether=False, nativeWaitTicks=ended-since,
                    deadlineSamples=len(probes), cancelledAfterTicks=cancelled-ended)
    check(since < trace(terminal)["started"] < since+100 and not terminal.get("fires", True)
          and terminal.get("beforeClicks") == terminal.get("afterClicks") == first["beforeClicks"]
          and not terminal["water"] and not terminal["cooled"] and not terminal["scaffold"]
          and terminal["phase"] == "speedcasting", "Missing dry safe resumption before first use")
    check(all(not r["fires"] for r in rows[stop:] if r["dim"] == stair.OVER and not r["gate"]),
          "Renewed fire before ignition")
    return dict(**proof, outcome="recovered_and_entered", enteredNether=True,
                resumedAt=trace(terminal)["started"])


def verify(case, rows, changes, events):
    first, last = rows[0], rows[-1]
    kit = LATE_KIT if case == "late" else DRY_KIT if case == "dry" else KIT
    forbidden = set(FORBIDDEN)-kit.keys()
    check(first["pos"] == list(start(case)) and first["items"] == kit and first["dim"] == stair.OVER
          and not first["cooled"] and not first["water"] and not first["gate"] and not first["scaffold"]
          and set(map(tuple, first["lava"])) == pool(case), "Missing supplied ridge or untouched pool")
    check(all(r["hp"] == 20 and r["screen"] == "playing" and r["obsidian"] == kit.get("obsidian", 0)
              and r["items"].get("obsidian", 0) == kit.get("obsidian", 0)
              and not any(v and (k in forbidden or k.endswith("_shovel")) for k, v in r["items"].items())
              for r in rows), "Damage or forbidden tool/material")
    check(all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"] and a["seconds"] <= b["seconds"]
              for a, b in zip(rows, rows[1:])), "Clock regression")
    check([e["id"] for e in events] == list(range(first["cursor"]+1, last["cursor"]+1))
          and all(e["type"] not in ("player_died", "world_left", "disconnected")
                  and not (e["type"] == "mission_step_started"
                           and e["data"].get("tool") in ("baritone.mine", "crafting.craft", "furnace.smelt"))
                  for e in events), "Missing history or alternative acquisition")
    extra = verify_fire(case, rows) if case in FIRE_CASES else {}
    if case == "fire-timeout":
        check(not changes and all(r["dim"] == stair.OVER for r in rows), "Unexpected transition")
        return extra
    check(last["dim"] == stair.NETHER and all(r["dim"] == stair.OVER for r in rows[:-1])
          and len(last["pos"]) == 3 and all(type(v) is int for v in last["pos"])
          and len(changes) == 1 and changes[0]["event"] == "dimension"
          and changes[0]["from"] == stair.OVER and changes[0]["to"] == stair.NETHER,
          "Missing single observed Nether crossing")
    frames = rows[:-1]
    live = [r for r in frames if r["phase"] == "speedcasting"]
    check(live, "No compact edge controller")
    if case in FIRE_CASES:
        cast = next(r for r in live if (r.get("compactEdgeTrace") or {}).get("status") == "active")
        walk = frames[:frames.index(cast)+1]
        travel = 0.
    else:
        for row in live:
            edge.check_plan(row["plan"])
            check(row["plan"].get("plug") == ("dirt" if case == "late" else "cobblestone"), "Unexpected plug")
        cast = live[0]
        extra = verify_trim(frames, cast) if case == "mixed" else {}
        walk = frames[:frames.index(cast)+1]
        legs = [r for r in walk if r.get("strategy") == "approach_bank"]
        # The gully spawn is beyond the bank scanner. An ordinary scout leg can
        # carry us into range, then the compact controller must acquire the bank.
        route = [r for r in walk[:-1] if r.get("strategy")]
        check(legs and route and math.dist(route[0]["pos"], first["pos"]) <= 5 and cast["tick"] > legs[0]["tick"]
              and math.dist(cast["pos"], at(1, 0, -2)) <= 4, "Missing autonomous route from the ridge")
        verify_handoffs(case, walk, events)
        if case == "dry":
            extra = verify_refill(walk)
        else:
            split = walk.index(legs[0])
            scouts = [r for r in walk[:split] if r.get("strategy")]
            check((not scouts or case == "gully") and all(r["strategy"] in ("surface_forage", "survey_bank") for r in scouts)
                  and all(r.get("strategy") == "approach_bank" for r in walk[split:-1])
                  and all(r.get("strategy") or r["pos"] == first["pos"] for r in walk[:split]),
                  "Unverified survey to bank handoff")
        check(all(not r["water"] and not r["cooled"] and not r["scaffold"] and not r["gate"]
                  and set(map(tuple, r["lava"])) == pool(case) for r in walk[:-1]), "Premature world edits")
        travel = 0.
        for a, b in zip(walk, walk[1:]):
            delta = math.dist(a["pos"], b["pos"])
            check(delta <= 2 + .42*(b["tick"]-a["tick"]) and delta <= 8, "Discontinuous approach")
            travel += delta
        if case == "late":
            extra = verify_late(walk, frames, events)
        else:
            check(any(0 < r["pos"][1]-edge.ORIGIN[1] < CASES[case][1] for r in walk), "No intermediate slope")
        if case == "gully":
            gully = [r["pos"] for r in walk if -33 <= r["pos"][2]-edge.ORIGIN[2] <= -28]
            check(gully and any(p[0]-edge.ORIGIN[0] not in range(-1, 4) for p in gully)
                  and all(p[1] >= edge.ORIGIN[1]+2 for p in gully), "Missing safe gully bypass")
            check(len({tuple(r["destination"]) for r in route if r.get("destination")}) >= 2,
                  "No independent second approach leg")
    lit = next((r for r in frames if edge.gate(0, r)), None)
    check(lit and cast["tick"] < lit["tick"] < changes[0]["tick"] <= last["tick"],
          "No complete frame and live aperture before entry")
    proof = edge.gate(0, lit)
    rim = set(proof["frame"])
    progress = [(r, rim.intersection(map(tuple, r["cooled"]))) for r in frames
                if cast["tick"] <= r["tick"] < lit["tick"]]
    wet = next((r for r, made in progress if any(sum(abs(a-b) for a, b in zip(p, q)) <= 1
                for p in r["water"] for q in rim-made)), None)
    check(wet and any(0 < len(made) < 10 for _, made in progress)
          and any(r["items"].get("lava_bucket") for r, _ in progress)
          and len(pool(case)-set(map(tuple, lit["lava"]))) >= 10, "No staged water and lava casting")
    permitted = {at(x,y,z) for x in range(-3,7) for y in range(-1,6) for z in range(-3,8)}
    peak, generated = edge.scaffold_counts(0, frames)
    check(peak <= KIT["cobblestone"] and all(set(map(tuple, r["scaffold"])) <= permitted for r in frames),
          "Unexpected scaffolding")
    check(last["items"].get("water_bucket") == last["items"].get("bucket") == 1
          and not last["items"].get("lava_bucket"), "Bucket recovery failed")
    return dict(approachSeconds=cast["seconds"], approachTicks=cast["tick"]-first["tick"],
                sampledTravel=round(travel, 2), approachSamples=len(walk), firstWaterSeconds=wet["seconds"],
                ignitionSeconds=lit["seconds"], entrySeconds=last["seconds"], entryTicks=last["tick"]-first["tick"],
                peakScaffold=peak, generatedLakeCobble=generated, transition=changes[0], arrival=last["pos"], **extra, **proof)


def clicks(epoch):
    status = mq.call("mineagent.bridge_status")
    check(status["epoch"] == epoch and status["instance"] == NAME, "Changed client during terrain read")
    count = status["adapter"]["useClicks"]
    check(type(count) is int and count >= 0, "Missing native use counter")
    return count


def trial(proc, epoch, case):
    setup(proc, epoch, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    first = stair.sample(proc, epoch, False)
    check(first is not None, "No pre-campaign sample")
    first.update(scene(case, edge.observe(0)), items=field.counts(), seconds=0, plan={})
    if case in FIRE_CASES:
        first["beforeClicks"] = first["afterClicks"] = clicks(epoch)
        sample_fire(epoch, first)
        check(first["fires"] == [FLAME], "Missing fire before campaign")
        emit("fire_start", case=case, **first)
    if case == "dry":
        first.update(spring=spring(), afterClicks=clicks(epoch))
        check(first["spring"] == list(SPRING) and first["items"] == DRY_KIT, "Invalid dry departure")
        emit("spring_start", case=case, **first)
    rows, events, changes = [first], [], []
    after = first["cursor"]
    began = time.monotonic()
    policy = LATE_POLICY if case == "late" else POLICY
    check(mq.call("agent.campaign_start", **policy)["active"] is True, "Campaign refused")
    try:
        while time.monotonic()-began < POLICY["seconds"]-5:
            watch = rows[-1].get("compactEdgeTrace") or {}
            final = case == "fire-timeout" and watch.get("status") == "waitingForShoreFire" and (
                rows[-1]["nativeTick"]-watch["since"] >= 60)
            if final:
                status, evidence = finish_watch(epoch, first, rows[-1])
            else:
                time.sleep(.06)
            row = stair.sample(proc, epoch, not final)
            check(not final or row and row["dim"] == stair.OVER, "Missing post-timeout audit")
            stair.audit(cursors, changes)
            if row is None:
                continue
            row.update(seconds=round(time.monotonic()-began, 3), items=field.counts())
            if row["dim"] == stair.OVER:
                row.update(samplePhase=row["phase"], sampleStrategy=row["strategy"])
                if final:
                    row.update(evidence)
                else:
                    status = mq.call("agent.campaign_status")
                if case in FIRE_CASES and not rows[-1].get("gate"):
                    sample_fire(epoch, row)
                row["compactEdgeTrace"] = status.get("compactEdgeTrace")
                result = status.get("lastResult") or {}
                row["beforeClicks"] = clicks(epoch)
                cells = edge.observe(0)
                # Terrain reads can straddle a dimension change. Once a lit
                # frame is recorded, bracket subsequent reads with dimension
                # checks. Never score Nether blocks as Overworld terrain.
                if rows[-1].get("gate") and mq.call("agent.campaign_status")["dimension"] == stair.NETHER:
                    emit("crossing_sample", tick=row["tick"], case=case)
                    continue
                row.update(scene(case, cells), phase=status["phase"], plan=result.get("next") or {},
                           strategy=result.get("strategy"), destination=result.get("destination"))
                if case == "dry" and row["phase"] != "speedcasting" and "spring" in rows[-1]:
                    row["spring"] = spring()
                row["afterClicks"] = clicks(epoch)
                if row["strategy"] in ("surface_forage", "survey_bank", "approach_bank"):
                    emit("approach", case=case, phase=row["phase"], strategy=row["strategy"],
                         samplePhase=row["samplePhase"], sampleStrategy=row["sampleStrategy"],
                         pos=row["pos"], destination=row["destination"], tick=row["tick"], elapsed=row["seconds"])
                if case in FIRE_CASES:
                    row["observedAction"] = result.get("action")
                    stage = (row["compactEdgeTrace"] or {}).get("status")
                    if stage in ("waitingForShoreFire", "shoreFireTimeout") or stage != (rows[-1].get("compactEdgeTrace") or {}).get("status"):
                        emit("fire_status", case=case, **row)
                    check(stage not in ("shoreFireUnsafe","shoreFireChanged","actionRejected")
                          and (stage != "shoreFireTimeout" or case == "fire-timeout"),
                          ("Fire recovery failed", stage))
                    check(stage or row["seconds"] < 12, "No fire wait observed")
                elif row["phase"] == "speedcasting":
                    edge.check_plan(row["plan"])
                if any(row.get(k) != rows[-1].get(k) for k in
                       ("water", "cooled", "gate", "lava", "scaffold", "items", "plants", "spring")):
                    emit("shore", case=case, **row)
            rows.append(row)
            stopped = case == "fire-timeout" and (row.get("compactEdgeTrace") or {}).get("status") == "shoreFireTimeout"
            if stopped or row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
                page = mq.call("agent.wait", after=after, all=True, limit=128)
                check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                      "Lost native events")
                events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
                after = row["cursor"]
            if stopped or row["dim"] == stair.NETHER:
                break
        else:
            raise RuntimeError("Timed out before Nether entry")
        if not final:
            check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
        stair.audit(cursors, changes)
        if case == "late":
            emit("late_history", events=[e for e in events if e["type"] in
                 ("campaign_started", "mission_ended", "mission_step_started", "block_mined")])
        return verify(case, rows, changes, events)
    except Exception:
        emit("failure_context", case=case, elapsed=round(time.monotonic()-began, 3),
             last=rows[-1], changes=changes, samples=len(rows),
             peakObsidian=max(len(r.get("cooled", [])) for r in rows))
        if lab.owns_control(proc, NAME):
            try:
                emit("diagnostic", campaign=mq.call("agent.campaign_status", timeout=2),
                     navigation=mq.call("baritone.get_status", timeout=2))
            except Exception as exc:
                emit("diagnostic", unavailable=str(exc))
        raise


def run(version, case):
    check(field.INSTANCE==mq.INSTANCE==NAME, "Wrong compact edge session")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing resources")
    lab.CACHE.mkdir(parents=True, exist_ok=True, mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE, prefix="edge-approach-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp", prefix="edge-approach-") as tmp:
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
                proof = trial(proc, epoch, case)
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode==0, "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, epoch=epoch, version=version, case=case, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=[*CASES, *FIRE_CASES, "all"], default="ridge")
    args = parser.parse_args()

    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupt)
    passed = True
    for case in (CASES if args.case == "all" else [args.case]):
        try:
            result = run(args.version, case)
        except (Exception, KeyboardInterrupt) as exc:
            result = dict(passed=False, version=args.version, case=case, reason=str(exc))
            if isinstance(exc, KeyboardInterrupt):
                emit("verdict", **result)
                sys.exit(1)
        emit("verdict", **result)
        passed &= result["passed"]
    sys.exit(int(not passed))
