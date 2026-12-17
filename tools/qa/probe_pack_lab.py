"""Disposable replay of S19's full inventory at a deep probe handoff.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/probe_pack_lab.py VERSION

Five mined materials fill five storage slots during flight one. The same
supplied campaign must discard surplus cobblestone and descend to Y-54.
The server is queried for confirmation only after cancellation and audit.
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from deep_lake_lab import (BANK, GOAL, NAME, X, Z, audit, check, emit, field, field_lab,
                           lab, mq, playing_tick, require_test, run)

TOP = BANK+8
START = [X,TOP,Z]
POLICY = dict(GOAL, discardSurplus=True, seconds=160)
GEAR = {"armor.head":"iron_helmet", "armor.chest":"iron_chestplate",
        "armor.legs":"iron_leggings", "armor.feet":"iron_boots", "weapon.offhand":"shield"}
BAG = dict(diamond_pickaxe=1, water_bucket=1, flint_and_steel=1, cooked_beef=4,
           iron_sword=1, crafting_table=1, furnace=1, cobblestone=397, coal=8,
           iron_pickaxe=1, stone_pickaxe=1, wooden_pickaxe=1, raw_iron=1, leather=1,
           string=1, feather=3, gravel=2, dirt=41, oak_planks=1, oak_log=1, flint=1,
           stone_axe=1, torch=1, bone=1, arrow=1)
ROCK = ("granite","andesite","diorite","tuff","deepslate")
DROPS = ROCK[:-1]+("cobbled_deepslate",)
# Only the four already mined ascending treads, excluding the drop
# stance and all cells in the next flight. Every original cut is a rock
# that drops something other than cobblestone.
RETURN_STAIR = f"@e[type=minecraft:item,x={X},y={TOP-3},z={Z},dx=3,dy=5,dz=0]"
COBBLE_PILE = RETURN_STAIR[:-1] + ',nbt={Item:{id:"minecraft:cobblestone"}},limit=1]'
STATS = {"pp_drop":"minecraft.dropped:minecraft.cobblestone",
         "pp_damage":"minecraft.custom:minecraft.damage_taken"}


def cuts():
    for d in range(1,9):
        for h in range(3):
            yield (X+d, TOP-d+h, Z), ROCK[((d-1)*3+h)%5]


def setup(proc,epoch,cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    playing_tick(proc,epoch,cancelled)
    # Closed dry mine, already open reverse stair, one legal two-flight seam.
    field.cmd(f"fill {X-7} -59 {Z-7} {X+13} -34 {Z+7} red_sandstone")
    for d in range(5):
        field.cmd(f"fill {X-d} {TOP+d} {Z} {X-d} {TOP+d+2} {Z} air")
    for p,rock in cuts():
        field.cmd(f"setblock {field.xyz(p)} {rock}")
    field.tp(*START)
    field.ticks(10)
    for item,n in BAG.items():
        for offset in range(0,n,64):
            field.give(item,min(n-offset,64))
    field.inventory(BAG)
    for slot,item in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{item}")
        field.server_items(item,1,slots=slot)
    for key,stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} {stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    require_test(f"unless entity {RETURN_STAIR}")
    field.server_items("cobblestone",397)
    field.server_items("obsidian",0)
    for p,rock in cuts():
        field.expect(p,rock)
    playing_tick(proc,epoch,cancelled)
    hint = mq.call("agent.progression",**dict(POLICY,goal="dragon",pinnedGather=True,creditsRun=True))["next"]
    check(hint["kind"]=="scout" and set(hint["lookFor"])=={"lava","obsidian"},
          ("Missing conventional bank scout",hint))
    emit("fixture",epoch=epoch,policy=POLICY,bag=BAG,gear=GEAR,cuts=list(cuts()),hint=hint)


def sample(proc,epoch,cancelled,running):
    tick = playing_tick(proc,epoch,cancelled)
    state = mq.call("game.get_state",entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"]==NAME and state["dimension"]==lab.credits.OVERWORLD and state["inWorld"]
          and not state["creative"] and not state["dead"] and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"]==0),
          "Lost solo survival campaign")
    items = [i for i in state["inventory"] if 0<=i["slot"]<36]
    slots = {i["slot"] for i in items}
    check(len(slots)==len(items),"Duplicate inventory slot")
    def count(k):
        return sum(i["count"] for i in items if i["item"]=="minecraft:"+k)
    row = dict(tick=tick,pos=state["block"],cursor=state["cursor"],hp=state["health"],
               wet=state["inWater"],air=state["air"],ground=state["onGround"],
               legs=status["deepLakeLegs"] if running else 0,
               strategy=(status.get("lastResult") or {}).get("strategy"),phase=status.get("phase"),
               cobble=count("cobblestone"),free=36-len(slots),rocks=[count(k) for k in DROPS],
               cobbleSlots=sorted([i["slot"],i["count"]] for i in items
                                  if i["item"]=="minecraft:cobblestone"),
               emptySlots=sorted(set(range(36))-slots))
    emit("sample",**row)
    return row


def verify(rows,epoch,page):
    first,end = rows[0],rows[-1]
    check(first["pos"]==START and first["ground"] and first["free"]==5 and first["legs"]==0
          and first["cobble"]==397 and first["rocks"]==[0]*5,"Wrong initial pressure")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(first["cursor"]+1,page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events)==1
          and not any(e["type"] in ("player_died","disconnected","damage_taken","world_left",
                                     "navigation_started","packing_merge_requested","packing_offhand_requested")
                      for e in events),"Missing or interrupted campaign")
    drops = [e for e in events if e["type"]=="packing_discard_requested"]
    check(len(drops)==1 and drops[0]["data"]["item"]=="minecraft:cobblestone"
          and drops[0]["data"]["count"]==64 and 9<=drops[0]["data"]["slot"]<36,
          ("Expected one storage-stack discard",drops))
    receipt = drops[0]["id"]
    slot = drops[0]["data"]["slot"]
    previous = first
    before = None
    full = released = continued = None
    seen = set()
    for r in rows:
        x,y,z = r["pos"]
        check(0<=r["tick"]-previous["tick"]<=30 and r["cursor"]>=previous["cursor"]
              and 0<=r["legs"]-previous["legs"]<=1 and r["legs"]<=2 and not r["wet"]
              and r["hp"]==20 and r["air"]==300 and z==Z and X<=x<=X+8
              and 0<=previous["pos"][1]-y<=1 and BANK<=y<=TOP
              and r["strategy"] not in ("leave_stone_stair","shaft_up","cut_return_step"),
              ("Unsafe, interrupted or reversed probe",r))
        stacks = dict(r["cobbleSlots"])
        check(len(stacks)==len(r["cobbleSlots"]) and sum(stacks.values())==r["cobble"]
              and all(0<=j<36 and 1<=n<=64 for j,n in stacks.items())
              and r["free"]==len(set(r["emptySlots"])) and not set(stacks).intersection(r["emptySlots"]),
              ("Contradictory slot evidence",r))
        if r["ground"] and y==TOP-(x-X):
            seen.add(y)
        if r["free"]==0 and r["cobble"]==397 and r["legs"]==1 and r["cursor"]<receipt \
                and len(r["rocks"])==5 and min(r["rocks"])>0:
            full = r["tick"]
            before = stacks
        if r["cobble"]==333 and r["free"]==1 and r["cursor"]>=receipt and released is None:
            check(full is not None and r["ground"] and r["pos"]==[X+4,TOP-4,Z],
                  "No grounded discard at the full-pack handoff")
            check(before is not None and before.get(slot)==64 and r["emptySlots"]==[slot]
                  and stacks=={i:n for i,n in before.items() if i!=slot},
                  ("Discard did not release the requested slot",slot,before,r))
            released = r["tick"]
        if released is not None:
            check(r["free"]==1 and r["cobble"]==333,"Lost spare slot or recovered discard")
        if r["legs"]==2 and r["strategy"]=="deep_lake_probe" and continued is None:
            check(released is not None and r["free"]==1 and r["cobble"]==333,
                  "Resumed without a spare slot")
            continued = r["tick"]
        previous = r
    check(continued is not None and full<released<=continued<end["tick"]
          and seen==set(range(BANK,TOP+1)) and end["ground"] and end["pos"]==[X+8,BANK,Z]
          and end["free"]==1 and end["cobble"]==333,("No sustained second flight",seen,end))
    return dict(fullTick=full,discardEvent=receipt,discardSlot=slot,discardCount=before[slot],
                freeTick=released,continuedTick=continued,
                landedTick=end["tick"],endFree=end["free"],endCobble=end["cobble"])


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline = time.monotonic()+145
    while time.monotonic()<deadline:
        time.sleep(.025)
        r = sample(proc,epoch,cancelled,True)
        rows.append(r)
        if len(rows)%8==0:
            audit(cursors)
        if r["ground"] and r["pos"]==[X+8,BANK,Z]:
            break
        check(r["strategy"] not in ("shaft_up","leave_stone_stair","cut_return_step"),
              ("Abandoned probe",r))
    else:
        raise RuntimeError("No second landing")
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign refused cancellation")
    field_lab.session(proc,epoch)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    audit(cursors)
    emit("history",page=page)
    proof = verify(rows,epoch,page)
    require_test("if score @s pp_damage matches 0")
    # A whole-stack inventory menu click can leave pp_drop at zero.
    # Regardless of that diagnostic, require the missing 64 on one
    # actual item entity AND 64 total on the previously empty stair.
    stat = field.cmd("execute if score @s pp_drop matches 1..")
    emit("drop_stat",reply=stat)
    field.server_items("cobblestone",333)
    field.server_items("cobblestone",64,owner=f"entity {RETURN_STAIR}",slots="contents")
    field.server_items("cobblestone",64,owner=f"entity {COBBLE_PILE}",slots="contents")
    for item in ("water_bucket","diamond_pickaxe","flint_and_steel","crafting_table","furnace"):
        field.server_items(item,1)
    for p,_ in cuts():
        field.expect(p,"air")
    for d in range(1,9):
        field.expect((X+d,TOP-d-1,Z),"red_sandstone")
    return dict(proof,serverCobble=333,serverStairPile=64,serverCuts=24,damage=0)


if __name__=="__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted = False

    def cancel(signum,frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(parser.parse_args().version,lambda:interrupted,scenario=trial)),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
