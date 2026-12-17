"""Supplied Series 18 mine handoff, never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 660 -- python3 -B -u tools/qa/post_shaft_lab.py VERSION

Default requires a deep probe, a dry bank landing and real cooling. --wet
restores the captured gravel/water cap and checks the initial refusal and
alternative ascent. No target coordinates or path are given to MineAgent.
"""
import argparse
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import post_diamond_lab as post
from deep_lake_lab import (BANK, SOURCE, VEIN, X, Z, audit, check, emit, field, field_lab, mq,
                           playing_tick, require_test, run, sample)

TOP = -16
DEPTH = TOP - BANK
MOUTH = X + 4 - DEPTH
START = [MOUTH, TOP, Z]
GOAL = dict(post.GOAL, seconds=520)
KIT = dict(post.KIT, cobblestone=192, stone_pickaxe=1, stick=2, birch_planks=1,
           cooked_porkchop=1)
del KIT["cooked_mutton"]
LEGS = (DEPTH+3)//4


def tread(d):
    return MOUTH+d, TOP-d, Z


def layout(wet):
    # Mirror X about (464,-16,238), the first planning position after table
    # pickup. Reconstruct the two-high mouth before the recorded return cuts.
    # Side pockets and the disconnected old shaft are from the two captures.
    # Beyond that footprint, supply the same test basin as post_diamond_lab.
    for y in (-59, -35, -11):
        yield (MOUTH-9,y,Z-7), (X+14,y+23,Z+7), "deepslate"
    yield (MOUTH-9,1,Z-7), (MOUTH+9,62,Z+7), "stone"
    yield (MOUTH-9,63,Z-7), (MOUTH+9,72,Z+7), "air"
    for dx,dz,lo,hi in [
        (0,0,-16,-15), (0,1,-16,-15), (0,2,-16,-16), (-1,1,-16,-16),
        (0,-1,-16,-15), (1,-1,-16,-15), (2,-1,-16,-11),
        # A one-block pillar could reach this ledge. The probe must
        # nevertheless prove a surface exit above the old stair.
        (1,0,-15,-13), (2,0,-14,-11), (3,0,-13,-11),
        (3,-1,-12,-10), (3,-2,-11,-10), (2,-5,-12,34),
    ]:
        yield (MOUTH-dx,lo,Z+dz), (MOUTH-dx,hi,Z+dz), "air"
    yield (MOUTH-2,-12,Z-5), (MOUTH-2,-11,Z-1), "air"
    yield (MOUTH-3,-10,Z-3), (MOUTH-3,1,Z-3), "dirt"
    if wet:
        yield (MOUTH,50,Z), (MOUTH,54,Z), "gravel"
        yield (MOUTH,57,Z), (MOUTH,61,Z), "dirt"
        yield (MOUTH,62,Z), (MOUTH,62,Z), "water"
    # Leave the first four cuts governed by the mine mouth itself.
    for side in (-1,1):
        yield (MOUTH+4,BANK-1,Z+side), (X+4,TOP-2,Z+side), "calcite"
    yield (X+5,BANK,Z-3), (X+11,BANK+3,Z+3), "air"
    yield (X+5,BANK-2,Z-3), (X+11,BANK-1,Z+3), "stone"
    yield tuple(VEIN[0]), tuple(VEIN[-1]), "lava"


def stairs(opened):
    for d in range(1, DEPTH+1):
        x,y,z = tread(d)
        kind = "air" if opened else "deepslate"
        require_test(f"if block {x} {y-1} {z} deepslate " +
                     " ".join(f"if block {x} {y+h} {z} {kind}" for h in range(3)))


def setup(proc, epoch, cancelled, wet):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    for a,b,kind in layout(wet):
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {kind}")
    field.tp(*START)
    field.ticks(10)
    for item,count in KIT.items():
        for offset in range(0,count,64):
            field.give(item,min(count-offset,64))
    field.inventory(KIT)
    for item in ("obsidian","diamond_pickaxe","cobblestone","water_bucket","flint_and_steel"):
        field.server_items(item,KIT.get(item,0))
    for name, stat in (("shaft_hurt","custom:minecraft.damage_taken"),
                       ("shaft_rock","mined:minecraft.deepslate")):
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
        require_test(f"if score @s {name} matches 0")
    stairs(False)
    for p,kind in [((MOUTH,TOP+2,Z),"deepslate"), ((MOUTH-1,TOP+1,Z),"air"),
                   ((MOUTH-1,TOP+2,Z),"air"), ((MOUTH-2,-5,Z-5),"air"), ((MOUTH-3,-5,Z-3),"dirt"),
                   ((MOUTH,50,Z),"gravel" if wet else "stone"),
                   ((MOUTH,62,Z),"water" if wet else "stone")]:
        field.expect(p,kind)
    for x,y,z in VEIN:
        field.expect((x,y,z),"lava[level=0]")
        field.expect((x,y-1,z),"stone")
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Active campaign before handoff")
    hint = mq.call("agent.progression",**dict(GOAL,goal="dragon",pinnedGather=True,creditsRun=True))["next"]
    check(hint["kind"]=="scout" and set(hint["lookFor"])=={"lava","obsidian"}, ("Bad start",hint))
    emit("fixture", start=START, goal=GOAL, kit=KIT, wetCap=wet, pool=VEIN, epoch=epoch, plan=hint)


def verify(rows, epoch, history, wet):
    first,end = rows[0],rows[-1]
    check(first["pos"]==START and first["ground"] and first["pool"]==["lava"]*10
          and first["legs"]==0, "Missing intact handoff")
    check(history["epoch"]==epoch and history["truncated"] is False and history["cursor"]>=end["cursor"]
          and [e["id"] for e in history["events"]]==list(range(first["cursor"]+1,history["cursor"]+1))
          and not any(e["type"] in ("world_left","player_died","player_hurt","damage_taken","disconnected")
                      for e in history["events"]), "Incomplete or interrupted campaign")
    probes, landings = {}, {}
    previous = first
    repaired = False
    pillar = False
    for row in rows:
        x,y,z = row["pos"]
        check(len(row["pool"]) == len(VEIN) and row["pool"][VEIN.index(SOURCE)] == row["source"],
              "Incomplete pool observation")
        dt = row["tick"]-previous["tick"]
        check(0<=dt<=45 and row["cursor"]>=previous["cursor"] and row["hp"]==20
              and row["air"]==300 and not row["lava"] and not row["fire"] and row["count"]==0
              and abs(y-previous["pos"][1])<=2 and abs(x-previous["pos"][0])<=4
              and abs(z-previous["pos"][2])<=3 and previous["legs"]<=row["legs"]<=LEGS,
              ("Unsafe or discontinuous probe",row))
        if wet:
            check(row["legs"]==0 and row["strategy"]!="deep_lake_probe" and y>=TOP
                  and row["pool"]==first["pool"] and not row["wet"], "Dug below an unproved exit")
            pillar |= row["strategy"] == "shaft_up" and row["pos"] == START
            repaired |= row["strategy"] in ("cut_return_step","leave_stone_stair","reach_return_step")
        else:
            check(row["strategy"] not in ("shaft_up","leave_stone_stair","cut_return_step","survey_bank")
                  and BANK<=y<=TOP and MOUTH<=x<=X+11 and abs(z-Z)<=3, "Abandoned deep probe")
            if row["strategy"]=="deep_lake_probe" and row["legs"]:
                probes.setdefault(row["legs"],row["tick"])
            if DEPTH not in landings:
                d = x-MOUTH
                check(d<=DEPTH and z==Z and abs(y-(TOP-d))<=1 and not row["wet"]
                      and row["pool"]==first["pool"], "Left dry stair or cooled before bank")
                if row["ground"] and tuple(row["pos"])==tread(d):
                    landings.setdefault(d,row["tick"])
            else:
                check(all(v in ("lava","obsidian") for v in row["pool"]), "Source not observed cooling")
        previous = row
    if wet:
        check(end["ground"] and end["pos"][1]>TOP, "No supported ascent")
        if pillar:
            check(end["pos"] == [MOUTH,TOP+1,Z] and all(r["pos"][::2]==[MOUTH,Z] for r in rows)
                  and any(e["type"]=="navigation_arrived" and e["data"]["position"]==end["pos"]
                          for e in history["events"]), "Missing original-column pillar arrival")
        else:
            check(repaired and end["pos"][::2]!=[MOUTH,Z], "No alternate ascent")
        return dict(wetCap=True, refusedProbe=True, restoredHeight=end["pos"][1]-TOP,
                    ascent="shaft_up" if pillar else "stair")
    check(set(probes)==set(range(1,LEGS+1)) and all(min(4*n,DEPTH) in landings
          and probes[n]<landings[min(4*n,DEPTH)] for n in probes), ("Missing flight",probes,landings))
    check("obsidian" in end["pool"] and end["tick"]>landings[DEPTH] and end["pos"][1]==BANK,
          "No witnessed cooling after landing")
    return dict(wetCap=False, legs=len(probes), descentTicks=landings[DEPTH]-first["tick"],
                coolingTick=end["tick"], cooled=[p for p,v in zip(VEIN,end["pool"]) if v=="obsidian"])


def trial(proc, epoch, cancelled, wet=False):
    setup(proc,epoch,cancelled,wet)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False,True)]
    after = rows[0]["cursor"]
    events = []
    first_cooling = None
    start = time.monotonic()
    check(mq.call("agent.campaign_start",**GOAL)["active"] is True,"Refused campaign")
    while time.monotonic()-start < (70 if wet else GOAL["seconds"]-10):
        row = sample(proc,epoch,cancelled,True,True)
        rows.append(row)
        if len(rows)%10==0:
            audit(cursors)
        if row["cursor"]-after>=64:
            page = mq.call("agent.wait",after=after,all=True,limit=128)
            check(page["epoch"]==epoch and page["truncated"] is False,"Missing events")
            events.extend(page["events"])
            after = page["cursor"]
        if wet:
            check(not row["legs"] and row["pos"][1]>=TOP,"Unproved descent")
            if row["ground"] and row["pos"][1]>TOP:
                # Contact can precede the navigator's arrival event by one tick.
                if row["pos"][::2] != [MOUTH,Z] or row["strategy"] != "shaft_up" or (
                        rows[-2]["ground"] and rows[-2]["pos"] == row["pos"]
                        and rows[-2]["tick"] < row["tick"]):
                    break
        else:
            check(row["pos"][1]<=TOP,"Climbed out of supplied mine")
            if "obsidian" in row["pool"]:
                if first_cooling is None:
                    first_cooling = row["tick"]
                # A fresh pour can run back onto the final tread. Let the
                # controller reclaim the source before stopping its actions.
                x,y,z = tread(DEPTH)
                bottom = mq.ctl("blocks",x,y,z,x,y+2,z)["blocks"]
                recovered = field.counts().get("water_bucket") == 1
                emit("runoff", tick=row["tick"], bottom=bottom, recovered=recovered)
                check(row["tick"]-first_cooling <= 160 and not row["count"],
                      "No dry return before the first obsidian pickup")
                if recovered and not bottom:
                    break
        time.sleep(.03)
    else:
        raise RuntimeError("Timed out before bank cooling or alternate ascent")
    check(mq.call("agent.campaign_cancel")["active"] is False,"Failed cancellation")
    audit(cursors)
    field_lab.session(proc,epoch)
    page = mq.call("agent.wait",after=after,all=True,limit=128)
    page["events"] = events+page["events"]
    emit("history",page=page)
    proof = verify(rows,epoch,page,wet)
    require_test("if score @s shaft_hurt matches 0")
    if wet:
        field.expect((MOUTH,50,Z),"gravel")
        field.expect((MOUTH,62,Z),"water[level=0]")
        if proof["ascent"]=="shaft_up":
            require_test("if score @s shaft_rock matches 1")
            cells = mq.ctl("blocks",*START,*START)["blocks"]
            check(len(cells)==1 and cells[0][:3]==START, "Missing pillar support")
            material = cells[0][3].split("[")[0].removeprefix("minecraft:")
            check(material in ("cobblestone","cobbled_deepslate"),"Unexpected pillar material")
            field.expect(START,material)
            for x in (MOUTH,MOUTH-1):
                for y in (TOP+1,TOP+2):
                    field.expect((x,y,Z),"air")
            field.expect((MOUTH-1,TOP,Z),"deepslate")
            proof["pillarSupport"] = material
    else:
        field.server_items("water_bucket", 1)
        proof["coolingTick"] = first_cooling
        proof["dryReturnTick"] = rows[-1]["tick"]
        require_test(f"if score @s shaft_rock matches {3*DEPTH}")
        for pos in proof["cooled"]:
            field.expect(pos,"obsidian")
    stairs(not wet)
    return dict(proof,elapsedSeconds=round(time.monotonic()-start,3))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--wet",action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum,frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        result = run(args.version,lambda: interrupted,
                     scenario=lambda *params: trial(*params,wet=args.wet))
        emit("verdict",**{k:v for k,v in result.items() if k not in ("event","supplied","creditsEligible")})
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
