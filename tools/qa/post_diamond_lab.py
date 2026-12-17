"""Supplied Y=-6 mine decision and 48-level descent. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 840 -- python3 -B -u tools/qa/post_diamond_lab.py VERSION

The pick is supplied, as in the post-crafting snapshot. No destination, trail
or mining task is supplied. Server checks after cancellation establish a dry
walk back to the old mine, not that the bot elected to walk back.
"""
import argparse
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import deep_lake_lab as deep
from deep_lake_lab import X, Z, BANK, VEIN, field, field_lab, check, mq, playing_tick, audit, emit, require_test

TOP = -6
DEPTH = TOP - BANK
MOUTH = X + 4 - DEPTH
START = [MOUTH, TOP, Z]
GOAL = dict(deep.GOAL, seconds=660, fastStart=True)
KIT = {k:v for k,v in deep.KIT.items() if k not in ("iron_sword", "cooked_beef")}
KIT.update(stone_axe=1, cooked_chicken=1, cooked_mutton=1, bucket=1, iron_pickaxe=1)


def tread(d):
    return MOUTH+d, TOP-d, Z


def layout():
    # Natural rock roof and apron. Calcite on each flank is excluded from
    # probe excavation. This isolates the choice between an open ascending
    # return stair and a new descending seam without passing a route to QA.
    for low in (-59, -35, -11):
        yield (MOUTH-10, low, Z-6), (X+14, low+23, Z+6), "deepslate"
    for side in (-1, 1):
        yield (MOUTH, BANK-1, Z+side), (X+4, TOP+2, Z+side), "calcite"
    for d in range(-6, 1):
        x,y,z = tread(d)
        yield (x,y,z), (x,y+2,z), "air"
    yield (X+5, BANK, Z-3), (X+11, BANK+3, Z+3), "air"
    yield (X+5, BANK-2, Z-3), (X+11, BANK-1, Z+3), "stone"
    yield tuple(VEIN[0]), tuple(VEIN[-1]), "lava"


def check_stairs(opened):
    # Verify the support plus head and jump clearance on the actual server.
    for d in range(-6, DEPTH+1):
        x,y,z = tread(d)
        cells = ["deepslate"] + ["air" if opened or d <= 0 else "deepslate"]*3
        require_test(" ".join(f"if block {x} {y+h} {z} minecraft:{b}"
                              for h,b in enumerate(cells, -1)))


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    for a,b,block in layout():
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {block}")
    field.tp(*START)
    field.ticks(10)
    field.supply(**KIT)
    playing_tick(proc, epoch, cancelled)
    check_stairs(False)
    for h in (3,4):
        field.expect((MOUTH, TOP+h, Z), "deepslate")
    for x,y,z in VEIN:
        field.expect((x,y,z), "lava[level=0]")
        field.expect((x,y-1,z), "stone")
    for item in ("obsidian", "diamond_pickaxe", "water_bucket", "flint_and_steel"):
        field.server_items(item, KIT.get(item,0))
    for name, stat in (("pd_hurt", "custom:minecraft.damage_taken"),
                       ("pd_mined", "mined:minecraft.obsidian"),
                       ("pd_rock", "mined:minecraft.deepslate")):
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    plan = mq.call("agent.progression", **dict(GOAL, goal="dragon", pinnedGather=True))["next"]
    check(plan.get("kind") == "scout" and set(plan["lookFor"]) == {"lava", "obsidian"},
          ("Not a conventional post-diamond scout", plan))
    emit("fixture", epoch=epoch, start=START, kit=KIT, goal=GOAL, plan=plan, vein=VEIN,
         priorStair=[tread(d) for d in range(-6,1)])


def verify(rows, epoch, page):
    first, end = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["legs"] == first["count"] == 0
          and first["pool"] == ["lava"]*len(VEIN), "Missing empty start with live deep pool")
    previous = first
    probes, arrivals = {}, {}
    for row in rows:
        x,y,z = row["pos"]
        d = x-MOUTH
        check(row["hp"] == 20 and row["air"] == 300 and not row["fire"] and not row["lava"]
              and 0 <= row["tick"]-previous["tick"] <= 45 and row["cursor"] >= previous["cursor"]
              and previous["count"] <= row["count"] <= len(VEIN)
              and previous["legs"] <= row["legs"] <= DEPTH//4
              and MOUTH <= x <= X+11 and BANK-1 <= y <= TOP and abs(z-Z) <= 3
              and previous["pos"][1]-y <= 2 and abs(x-previous["pos"][0]) <= 5
              and row["strategy"] not in ("shaft_up", "leave_stone_stair", "survey_bank"),
              ("Unsafe descent or attempted return to surface", row))
        if row["strategy"] == "deep_lake_probe" and row["legs"]:
            probes.setdefault(row["legs"], row["tick"])
        if DEPTH not in arrivals:
            check(z == Z and d <= DEPTH and y >= BANK and abs(TOP-d-y) <= 1
                  and not row["wet"] and row["count"] == 0 and row["pool"] == first["pool"],
                  "Left dry stair before reaching the bank")
            if row["ground"] and tuple(row["pos"]) == tread(d):
                arrivals.setdefault(d, row["tick"])
        previous = row
    check(set(probes) == set(range(1, DEPTH//4+1)) and set(range(0,DEPTH+1,4)) <= arrivals.keys()
          and all(probes[n] < arrivals[4*n] for n in probes),
          ("Missing descending probe or grounded landing", probes, arrivals))
    check(end["count"] == len(VEIN) and end["ground"] and not end["wet"]
          and end["pool"] == ["air"]*len(VEIN) and end["pos"][1] <= BANK,
          "No dry full pickup")
    history = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in history] == list(range(first["cursor"]+1, page["cursor"]+1))
          and not any(e["type"] in ("mine_failed","disconnected","world_left","player_died",
                                     "player_hurt","damage_taken") for e in history),
          "Interrupted or incomplete event history")
    mines = [e for e in history if e["type"] == "block_mined"]
    pins = [e for e in history if e["type"] == "mission_step_started"
            and e["data"].get("tool") == "baritone.mine"]
    check(len(mines) == len(pins) == len(VEIN), "Missing mine steps")
    receipts = deep.verify_pool(rows, pins, mines)
    return dict(start=START, end=end["pos"], landingTick=arrivals[DEPTH], pickupTick=end["tick"],
                descentTicks=arrivals[DEPTH]-first["tick"], pickupTicks=end["tick"]-first["tick"],
                legs=len(probes), groundContacts=len(arrivals), obsidian=end["count"], receipts=receipts)


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [deep.sample(proc, epoch, cancelled, False, True)]
    history = []
    after = rows[0]["cursor"]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    while time.monotonic()-began < GOAL["seconds"]-10:
        row = deep.sample(proc, epoch, cancelled, True, True)
        rows.append(row)
        if row["cursor"]-after >= 64:
            part = mq.call("agent.wait", after=after, all=True, limit=128)
            check(part["epoch"] == epoch and part["truncated"] is False, "Lost descent history")
            history.extend(part["events"])
            after = part["cursor"]
        if len(rows)%10 == 0:
            audit(cursors)
        if row["pos"][1] > TOP or row["strategy"] in ("shaft_up", "leave_stone_stair"):
            raise RuntimeError(("Returned toward the surface", row))
        if row["count"] == len(VEIN) and row["ground"] and not row["wet"]:
            break
        time.sleep(.025)
    else:
        raise RuntimeError("No dry full obsidian pickup before timeout")
    elapsed = time.monotonic()-began
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    field_lab.session(proc, epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=after, all=True, limit=128)
    page["events"] = history + page["events"]
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    require_test("if score @s pd_hurt matches 0")
    require_test(f"if score @s pd_mined matches {len(VEIN)}")
    require_test(f"if score @s pd_rock matches {3*DEPTH}")
    field.server_items("obsidian", len(VEIN))
    field.server_items("water_bucket", 1)
    field.server_items("diamond_pickaxe", 1)
    check_stairs(True)
    for x,y,z in VEIN:
        field.expect((x,y,z), "air")
        field.expect((x,y-1,z), "stone")
    # Dry, level access from the mined two-wide basin to the first riser.
    for x in range(X+5, X+8):
        require_test(f"if block {x} {BANK-1} {Z} stone if block {x} {BANK} {Z} air "
                     f"if block {x} {BANK+1} {Z} air if block {x} {BANK+2} {Z} air")
    return dict(proof, serverDamageTenths=0, serverMined=len(VEIN), rockMined=3*DEPTH,
                dryReturnSteps=DEPTH+6, elapsedSeconds=round(elapsed,3))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        result = deep.run(parser.parse_args().version, lambda: interrupted, scenario=trial)
        emit("verdict", **{k:v for k,v in result.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
