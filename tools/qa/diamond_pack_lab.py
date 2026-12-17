"""S23 full inventory at Y-17 with a foot-level diamond, supplied FleetLab only.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/diamond_pack_lab.py VERSION --case all

Recorded item totals, pick slots, wear and selection. Other slots, yaw and
terrain are synthetic. The gallery has a four-block retreat behind the miner.
The shaft leaves only vertical clearance. No campaign history is restored.
"""
import argparse
from collections import Counter
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from deep_lake_lab import X, Z, audit, check, emit, field, field_lab, mq, require_test, run
from deep_meal_lab import GEAR, supply
from poplar_bank_lab import stock
from reserve_lab import playing_tick

CASES = ("gallery", "shaft")
TICK_LIMIT = 240
Y = -17
START = [X, Y, Z]
ORE = [X-1, Y, Z]
GOAL = dict(goal="credits", freshWorld=True, discardSurplus=True, allowBreak=True, allowPlace=True,
            autoRespawn=False, fastStart=True, surveyLakes=False, lakeSearchLegs=0, seconds=90)
PICKS = {2: ("iron_pickaxe",250,62), 3: ("stone_pickaxe",131,3),
         7: ("stone_pickaxe",131,67), 19: ("wooden_pickaxe",59,56)}
BAG = dict(andesite=12, beef=2, bucket=1, cobbled_deepslate=27, cobblestone=256,
           cooked_beef=1, cooked_mutton=1, crafting_table=1, diorite=13, dirt=96,
           flint_and_steel=1, furnace=1, granite=22, gravel=14, leaf_litter=6,
           leather=1, light_gray_wool=1, oak_log=1, oak_planks=1, raw_copper=2,
           rotten_flesh=1, stick=2, stone_axe=1, sugar_cane=1, tuff=4,
           water_bucket=1, wheat_seeds=2, white_wool=1)
KIT = dict(BAG, **Counter(GEAR.values()), **Counter(v[0] for v in PICKS.values()))
STATS = dict(dp_hurt="custom:minecraft.damage_taken", dp_ore="mined:minecraft.deepslate_diamond_ore",
             dp_drop="dropped:minecraft.cobblestone", dp_back="picked_up:minecraft.cobblestone")
NEAR = f"@e[type=minecraft:item,x={X-2},y={Y-1},z={Z-1},dx=7,dy=7,dz=2]"
REAR = f"@e[type=minecraft:item,x={X+2},y={Y},z={Z},dx=2,dy=1,dz=0]"


def clearance(case):
    check(case in CASES, "Unknown mine")
    return (X+4,Y+1,Z) if case=="gallery" else (X,Y+5,Z)


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd(f"fill {X-9} {Y-7} {Z-9} {X+11} {Y+8} {Z+9} deepslate")
    field.cmd(f"fill {field.xyz(START)} {field.xyz(clearance(case))} air")
    field.cmd(f"setblock {field.xyz(ORE)} deepslate_diamond_ore")
    field.cmd(f"tp @s {X+.5} {Y} {Z+.5} 90 0")
    field.ticks(12)
    supply(PICKS, BAG, KIT, ["cobblestone","diamond","diamond_pickaxe"], STATS, 0)
    mq.call("inventory.select_hotbar", slot=2)
    field.until("selected iron pick", lambda: mq.ctl("inventory"), lambda inv: inv["selected"]==3)
    playing_tick(proc,epoch,cancelled)
    field.expect(ORE, "deepslate_diamond_ore")
    field.expect((X,Y-1,Z), "deepslate")
    field.expect((X+1,Y,Z), "air" if case=="gallery" else "deepslate")
    field.expect(clearance(case), "air")
    require_test(f"unless entity {NEAR}")
    check(abs(field.player()["yaw"]-90)<1, "Expected miner facing the ore wall")
    check(not mq.call("agent.campaign_status")["active"], "Campaign already running")
    plan = dict(GOAL,goal="dragon",pinnedGather=True,creditsRun=True)
    del plan["lakeSearchLegs"]
    hint = mq.call("agent.progression", **plan)["next"]
    check(hint.get("kind")=="make_room", ("Missing full-pack pressure", hint))
    emit("fixture", case=case, kit=KIT, picks=PICKS, start=START, ore=ORE, goal=GOAL,
         historyRestored=False, syntheticTerrain=True, hint=hint)


def sample(proc, epoch, cancelled, active):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"]==field_lab.NAME and state["inWorld"] and not state["dead"]
          and not state["creative"] and state["dimension"]==field_lab.lab.credits.OVERWORLD
          and status["active"] is active and (not active or not status["creativeSeen"]
          and status["respawns"]==0), ("Lost survival campaign", status.get("lastResult")))
    items = [i for i in state["inventory"] if 0<=i["slot"]<36]
    slots = {i["slot"] for i in items}
    check(len(items)==len(slots), "Duplicate inventory slot")
    counts = stock(state)
    n, diamonds = counts["cobblestone"], counts["diamond"]
    check(counts==Counter(dict(KIT,cobblestone=n,diamond=diamonds)), ("Collateral inventory change",counts))
    row = dict(tick=tick, cursor=state["cursor"], pos=state["block"], hp=state["health"],
               wet=state["inWater"], ground=state["onGround"], air=state["air"],
               food=state["food"], cobble=n, diamonds=diamonds, empty=sorted(set(range(36))-slots),
               stacks=sorted(i["slot"] for i in items if i["item"]=="minecraft:cobblestone" and i["count"]==64))
    emit("sample", **row)
    return row


def verify(case, rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(case in CASES and first["pos"]==START and first["ground"] and first["food"]==20
          and first["cobble"]==256 and len(first["stacks"])==4 and not first["empty"]
          and first["diamonds"]==0, "Wrong starting inventory")
    elapsed = last["tick"] - first["tick"]
    picked = next((r["tick"] - first["tick"] for r in rows if r["diamonds"]), None)
    check(elapsed <= TICK_LIMIT, ("Timed out awaiting pinned diamond verification",
          dict(elapsedTicks=elapsed, pickupTicks=picked, limit=TICK_LIMIT)))
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=last["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events)==1
          and not any(e["type"] in ("disconnected","damage_taken","player_died","world_left",
                      "block_placed","packing_merge_requested","packing_offhand_requested",
                      "campaign_ended","stopped") for e in events), "Missing or interrupted campaign")
    drops = [e for e in events if e["type"]=="packing_discard_requested"]
    check(1<=len(drops)<=1+int(case=="shaft") and all(
          e["data"]["item"]=="minecraft:cobblestone" and e["data"]["count"]==64
          and 9<=e["data"]["slot"]<36 for e in drops), ("Unsafe discard", drops))
    mines = [e for e in events if e["type"]=="block_mined"]
    check(len(mines)==1 and mines[0]["data"]["pos"]==ORE, "Missing or collateral mining")
    cut = mines[0]["id"]
    def pinned(kind):
        return [e["id"] for e in events if e["type"]==kind and e["data"].get("tool")=="baritone.mine"
                and e["data"].get("observedAt")==ORE]
    check(any(drops[0]["id"]<i<cut for i in pinned("mission_step_started"))
          and any(cut<i<=last["cursor"] for i in pinned("mission_step_verified")),
          "No pinned mining and verified pickup after packing")
    previous = first
    releases = []
    for r in rows:
        x,y,z = r["pos"]
        check(0<=r["tick"]-previous["tick"]<=24 and previous["cursor"]<=r["cursor"]
              and r["hp"]==20 and not r["wet"] and r["air"]==300 and y==Y and z==Z
              and X-1<=x<=X+int(case=="gallery") and r["cobble"] in (192,256)
              and len(r["stacks"])*64==r["cobble"] and previous["diamonds"]<=r["diamonds"]<=1
              and len(r["empty"])==4-len(r["stacks"])-r["diamonds"]
              and (not r["diamonds"] or r["cursor"]>=cut), ("Unsafe or inconsistent receipt",r))
        if r["cobble"]<previous["cobble"]:
            check(len(releases)<len(drops), "Unrequested release")
            request = drops[len(releases)]
            slot = request["data"]["slot"]
            check(request["id"]<=r["cursor"] and slot in previous["stacks"]
                  and r["stacks"]==[i for i in previous["stacks"] if i!=slot]
                  and (r["empty"]==[slot] or r["diamonds"]==1), "Wrong slot released")
            releases.append(r["tick"])
        previous = r
    check(len(releases)==len(drops), ("Missing observed release", releases, drops))
    check(last["diamonds"]==1 and last["cobble"]==192 and last["ground"] and not last["empty"],
          "Diamond not secured with three stacks reserved")
    return dict(case=case, drops=len(drops), releaseTicks=releases, diamond=1, pickupTicks=picked,
                verificationWaitTicks=elapsed-picked, elapsedTicks=elapsed, cobble=last["cobble"])


def finished(first, row, page):
    # Stop even when the diamond is present but an unrelated item keeps
    # the mission in pickup. verify() still requires the pin and receipt.
    return row["tick"] - first["tick"] > TICK_LIMIT or (row["diamonds"] and any(
        e["type"]=="mission_step_verified" and e["id"]<=row["cursor"]
        and e["data"].get("observedAt")==ORE for e in page["events"]))


def trial(proc, epoch, cancelled, case):
    setup(proc,epoch,cancelled,case)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+45
    while time.monotonic()<deadline:
        time.sleep(.025)
        r = sample(proc,epoch,cancelled,True)
        rows.append(r)
        if len(rows)%8==0:
            audit(cursors)
        if r["diamonds"] or r["tick"]-rows[0]["tick"]>TICK_LIMIT:
            page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
            if finished(rows[0], r, page):
                break
    else:
        raise RuntimeError("No verified diamond pickup")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign refused cancellation")
    audit(cursors)
    field_lab.session(proc,epoch)
    emit("history", events=page["events"])
    proof = verify(case,rows,epoch,page)
    field.expect(ORE,"air")
    field.expect((X,Y-1,Z),"deepslate")
    field.server_items("diamond",1)
    field.server_items("cobblestone",192)
    for slot,item in GEAR.items():
        field.server_items(item,1,slots=slot)
    require_test("if score @s dp_hurt matches 0")
    require_test("if score @s dp_ore matches 1")
    pile = REAR if case=="gallery" else NEAR
    field.server_items("cobblestone",64,owner=f"entity {pile}",slots="contents")
    # Whole-stack menu throws do not consistently count toward dropped stats.
    # Require an actual pile and report the independent statistics as diagnostics.
    for stat in ("dp_drop","dp_back"):
        emit("stat", name=stat, reply=field.cmd(f"scoreboard players get @s {stat}"))
    return dict(proof, serverPile=64, serverOre=1, damage=0)


if __name__=="__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=(*CASES,"all"), default="all")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum,frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    ok = True
    for case in CASES if args.case=="all" else (args.case,):
        try:
            print(json.dumps(run(args.version,lambda:interrupted,
                                 scenario=lambda p,e,c:trial(p,e,c,case))),flush=True)
        except Exception as exc:
            emit("verdict", case=case, passed=False, reason=str(exc))
            ok = False
            if interrupted:
                break
    sys.exit(int(not ok))
