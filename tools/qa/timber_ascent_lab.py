"""Supplied series-16 timber return on a disposable survival FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/timber_ascent_lab.py VERSION

The two open steps cross the iron reserve threshold. A low ceiling forces
another plan at Y38 before the rest of the dry stair becomes traversable.
"""
import argparse
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import worn_stair_lab as worn
from worn_stair_lab import X, Z, field, field_lab, mq, check, audit, emit, run, playing_tick

START = [X, 36, Z]
LANDING = [X+2, 38, Z]
TOP = 48
LOG = [X+14, TOP, Z]
PICKS = {6: ("wooden_pickaxe", 56), 7: ("stone_pickaxe", 119)}
SUPPLIES = dict(andesite=4, brown_wool=1, cobblestone=76, cooked_mutton=2, crafting_table=1,
                diorite=19, dirt=22, furnace=1, granite=13, iron_ingot=6, jungle_planks=1, stone_axe=1)
POLICY = dict(worn.POLICY, autoShelter=True, discardSurplus=True)


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    # Keep the river above FleetLab outside the course. All commands run
    # before the campaign and its continuous input audit.
    field.cmd(f"fill {X-12} 33 {Z-12} {X+18} 47 {Z+12} stone")
    field.cmd(f"fill {X-12} 48 {Z-12} {X+18} 76 {Z+12} glass hollow")
    field.cmd(f"fill {X-11} 48 {Z-11} {X+17} 48 {Z+11} air")
    for i in range(12):
        y = 36+i
        field.cmd(f"fill {X+i} {y} {Z} {X+i} {y+(1 if i==2 else 2)} {Z} air")
    # A single headroom cut opens the upper staircase.
    field.cmd(f"setblock {field.xyz(LOG)} oak_log")
    field.tp(*START)
    field.ticks(12)
    field.cmd("kill @e[type=minecraft:item,distance=..22]")
    field.cmd("clear @s")
    for i, (item, left) in PICKS.items():
        slot = f"hotbar.{i}"
        spec = f"{item}[minecraft:damage={worn.MAX[item]-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{spec}")
        field.server_items(spec, 1, slots=slot)
    field.cmd("item replace entity @s armor.chest with minecraft:iron_chestplate")
    field.server_items("iron_chestplate", 1, slots="armor.chest")
    for item, count in SUPPLIES.items():
        for i in range(0, count, 64):
            field.give(item, min(64, count-i))
        field.server_items(item, count)
    field.server_items("stick", 0)
    field.server_items("oak_log", 0)
    playing_tick(proc, epoch, cancelled)
    bag = {}
    for it in mq.call("game.get_state", entities=False)["inventory"]:
        if 0<=it["slot"]<36:
            key = it["item"].removeprefix("minecraft:")
            bag[key] = bag.get(key,0) + it["count"]
    check(bag==dict(SUPPLIES, wooden_pickaxe=1, stone_pickaxe=1), ("Wrong starting inventory", bag))
    field.expect(LOG, "oak_log")
    field.expect((X+2, 40, Z), "stone")
    for i in range(13):
        field.expect((X+i, 35+i, Z), "stone")
        for dy in range(2 if i==2 else 3):
            field.expect((X+i, 36+i+dy, Z), "air")
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    emit("fixture", start=START, landing=LANDING, log=LOG, picks=PICKS,
         armor="iron_chestplate", supplies=SUPPLIES, policy=POLICY)


def verify(rows, epoch, page):
    start, end = rows[0], rows[-1]
    check(start["pos"] == START and start["ground"] and not start["running"]
          and not start["logs"] and worn.tools(start)==PICKS, "Wrong starting pick reserve")
    previous = start
    crossed = None
    for i,r in enumerate(rows):
        x,y,z = r["pos"]
        check(r["running"] == (i>0) and r["hp"]==20 and r["air"]==300 and not r["wet"]
              and 0<=r["tick"]-previous["tick"]<=30 and previous["cursor"]<=r["cursor"]
              and abs(previous["pos"][1]-y)<=2 and abs(previous["pos"][0]-x)<=4
              and X<=x<=X+16 and Z-2<=z<=Z+2 and 36<=y<=TOP+1,
              ("Unsafe or discontinuous ascent",r))
        if crossed is None and r["ground"] and r["pos"]==LANDING:
            crossed = r
        if crossed:
            check(y>=38 and r["strategy"]!="stone_stair", "Reversed timber return")
        previous = r
    check(crossed and end["ground"] and end["pos"][1]==TOP and end["logs"]==1
          and crossed["tick"]<end["tick"] and end["tick"]-start["tick"]<=2000,
          "Missing landing or confirmed surface pickup")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(start["cursor"]+1,page["cursor"]+1))
          and all(e["type"] not in ("player_died","world_left","disconnected","damage_taken")
                  for e in events), "Interrupted history")
    committed = renewed = pin = cut = None
    for e in events:
        if e["id"]>end["cursor"]:
            break
        data = e.get("data") or {}
        if e["type"]=="mission_ended":
            nxt = data.get("next") or {}
            at = (data.get("lastPlanSnapshot") or {}).get("block")
            ids = nxt.get("lookFor") or []
            if committed and not cut:
                check(not any(k.endswith("iron_ore") for k in ids), "Iron scout before handle recovery")
            if nxt.get("kind")=="scout" and "oak_log" in ids:
                if at==START and nxt.get("returnForHandles") is True:
                    committed = e["id"]
                if at==LANDING and committed:
                    renewed = e["id"]
        elif e["type"]=="mission_step_started" and data.get("tool")=="baritone.mine":
            check(data.get("observedAt")==LOG and renewed, "Unrelated or premature mining")
            pin = e["id"]
        elif e["type"]=="block_mined" and data["pos"]==LOG:
            check(pin and not cut, "Missing pin or duplicate cut")
            cut = e["id"]
    check(cut and committed<=crossed["cursor"] and committed<renewed<pin<cut,
          "Missing timber decision, landing replan or log cut")
    return dict(start=START, landing=LANDING, log=LOG, end=end["pos"],
                decision=committed, renewed=renewed, pin=pin, cut=cut,
                landingTicks=crossed["tick"]-start["tick"], elapsedTicks=end["tick"]-start["tick"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [worn.sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+100
    while time.monotonic()<deadline:
        time.sleep(.04)
        row = worn.sample(proc, epoch, cancelled, True)
        rows.append(row)
        if row["logs"] and row["ground"]:
            break
        if len(rows)%10==0:
            audit(cursors)
    else:
        raise RuntimeError("No timber receipt within 100 seconds")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    field_lab.session(proc, epoch)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    audit(cursors)
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    field.expect(LOG, "air")
    field.server_items("oak_log", 1)
    return proof


if __name__=="__main__":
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
        proof = run(parser.parse_args().version, lambda:interrupted, scenario=trial)
        emit("verdict", **{k:v for k,v in proof.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
