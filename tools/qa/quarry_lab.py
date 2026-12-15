"""Two supplied Series 9 deep pickup regressions. No credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/quarry_lab.py VERSION

The failed quarry had no block capture. These synthetic ledges reproduce
the observed 2- and 3-block drops. The resource mission picks its own
stance and must collect each drop without a command or terrain assist.
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
from field import X, Y, Z, check
import field_lab
from field_lab import NAME, lab
import mq
from reserve_lab import playing_tick
from rest_lab import audit, emit
from stair_escape_lab import run

TOP = Y+3
START = [X,TOP,Z]
GOAL = dict(goal="resource", item="cobblestone", count=1, pinnedGather=True,
            allowBreak=True, allowPlace=False, maxSteps=1, seconds=25)


def fixture(depth, sign):
    check(depth in (2,3) and sign in (1,-1), "Invalid quarry")
    target = [X+sign, TOP-depth, Z]
    # An exposed stone at the bottom of a slit. The dry descent runs
    # around its open side. Smooth stone cannot satisfy a cobble order.
    floors = {(X,Z): TOP-1, (X,Z+1): TOP-2,
              (X+sign,Z+1): target[1], (X+2*sign,Z): TOP-1,
              (X+sign,Z-1): TOP-1}
    return target, floors


def setup(proc, epoch, cancelled, depth, sign):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    target, floors = fixture(depth, sign)
    field.tp(X+6,Y,Z)
    field.ticks()
    if target[1] > Y:
        field.cmd(f"fill {X-4} {Y} {Z-4} {X+4} {target[1]-1} {Z+4} smooth_stone")
    for (x,z), top in floors.items():
        field.cmd(f"fill {x} {target[1]} {z} {x} {top} {z} smooth_stone")
    field.cmd(f"setblock {field.xyz(target)} stone")
    field.tp(*START)
    field.ticks(8)
    field.supply(stone_pickaxe=1)
    field.server_items("cobblestone",0)
    x,y,z = target
    field.expect(target,"stone")
    field.expect((x,y-1,z),"smooth_stone")
    for h in range(y+1, TOP+2):
        field.expect((x,h,z),"air")
    for (x,z), h in floors.items():
        field.expect((x,h,z),"smooth_stone")
    playing_tick(proc, epoch, cancelled)
    pin = mq.call("agent.progression",**GOAL)["next"]
    check(pin["tool"] == "baritone.mine" and pin["observedAt"] == target, ("Unexpected pin",pin))
    emit("fixture",depth=depth,epoch=epoch,goal=GOAL,origin=START,target=target,kit={"stone_pickaxe":1})


def sample(proc, epoch, cancelled, depth):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    check(state["instance"] == NAME and state["dimension"] == lab.credits.OVERWORLD
          and state["inWorld"] and not state["dead"] and not state["creative"], "Lost Survival")
    cobble = sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:cobblestone")
    nav = mq.call("baritone.get_status")
    row = dict(tick=tick, pos=state["block"], position=state["position"],
               nav={k:nav.get(k) for k in ("state","next","goal","index","lastReason","blocksBroken")},
               ground=state["onGround"], hp=state["health"],
               wet=state["inWater"], air=state["air"], count=cobble, cursor=state["cursor"])
    emit("sample", depth=depth, **row)
    return row


def verify(rows, stopped, result, epoch, page, depth, sign):
    target, floors = fixture(depth, sign)
    first,end = rows[0],rows[-1]
    check(first["ground"] and first["pos"] == START and first["count"] == 0, "Invalid empty start")
    check(result["active"] is False and result["complete"] is True and result["steps"] == 1
          and result["phase"] == "completed" and result["origin"] == START, "Mission did not verify")
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and not any(e["type"] in ("mine_failed","mission_gather_replanned","disconnected",
                                    "world_left","block_placed","player_died") for e in events),
          "Missing history or interrupted pickup")
    trace = [e for e in events if e["type"] in ("mission_step_started","block_mined","mission_step_verified")]
    check([e["type"] for e in trace] == ["mission_step_started","block_mined","mission_step_verified"]
          and trace[1]["data"]["pos"] == target and trace[2]["id"] <= rows[stopped]["cursor"]
          and all(e["data"]["observedAt"] == target and e["data"]["tool"] == "baritone.mine"
                  for e in (trace[0],trace[2])), "Expected exactly one pinned stone and receipt")
    stance = None
    previous = first
    for row in rows:
        x,y,z = row["pos"]
        check(row["hp"] == 20 and row["air"] == 300 and row["wet"] is False
              and 0 <= row["tick"]-previous["tick"] <= 30 and row["cursor"] >= previous["cursor"]
              and 0 <= previous["count"] <= row["count"] <= 1
              and abs(x-X) <= 4 and abs(z-Z) <= 4 and target[1] <= y <= TOP+1
              and previous["pos"][1]-y <= 1, "Unsafe or discontinuous pickup")
        if trace[0]["id"] <= row["cursor"] < trace[1]["id"]:
            check(row["count"] == 0, "Gain before break")
            if row["ground"]:
                # Use the last grounded sample before break, never the
                # position reached by falling into an already broken cell.
                stance = row["pos"]
        previous = row
    check(stance == [target[0],target[1]+1,Z+1], ("No low side stance before break",stance))
    check(end["tick"]-rows[stopped]["tick"] >= 10
          and all(r["pos"] == end["pos"] and r["count"] == 1 and r["ground"] for r in rows[stopped:]),
          "No stable retained pickup")
    x,y,z = end["pos"]
    check(y == floors.get((x,z),target[1]-1)+1 and y <= target[1]+1, "Unsupported final position")
    return dict(depth=depth, target=target, stance=stance, end=end["pos"], cobblestone=end["count"],
                elapsedTicks=rows[stopped]["tick"]-first["tick"], heldTicks=end["tick"]-rows[stopped]["tick"])


def receipts(proof, floors):
    field.server_items("cobblestone",1)
    field.server_items("stone_pickaxe",1)
    field.expect(proof["target"],"air")
    for x,y,z in [proof["target"],proof["end"]]:
        field.expect((x,y-1,z),"smooth_stone")
        field.expect((x,y,z),"air")
        field.expect((x,y+1,z),"air")
    for (x,z), h in floors.items():
        field.expect((x,h,z),"smooth_stone")


def case(proc, epoch, cancelled, depth, sign):
    setup(proc, epoch, cancelled, depth, sign)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,depth)]
    check(mq.call("agent.mission",**GOAL)["active"] is True,"Mission refused")
    deadline = time.monotonic()+28
    while time.monotonic() < deadline:
        result = mq.call("agent.mission_status")
        rows.append(sample(proc,epoch,cancelled,depth))
        if not result["active"]:
            break
        if len(rows)%10 == 0:
            audit(cursors)
        time.sleep(.03)
    else:
        raise RuntimeError("Timed out awaiting stone pickup")
    stopped = len(rows)-1
    deadline = time.monotonic()+5
    while rows[-1]["tick"]-rows[stopped]["tick"] < 10:
        check(time.monotonic() < deadline,"Frozen clock after pickup")
        time.sleep(.06)
        rows.append(sample(proc,epoch,cancelled,depth))
    field_lab.session(proc,epoch)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    audit(cursors)
    emit("history", depth=depth, phase=result["phase"], steps=result["steps"],
         events=[e for e in page["events"] if e["type"] in
                 ("mine_failed","block_mined","mine_completed","mission_step_started",
                  "mission_step_verified","mission_gather_replanned")])
    proof = verify(rows,stopped,result,epoch,page,depth,sign)
    receipts(proof,fixture(depth,sign)[1])
    emit("pickup",**proof)
    return proof


def trial(proc,epoch,cancelled):
    return dict(cases=[case(proc,epoch,cancelled,depth,sign) for depth,sign in [(2,1),(3,-1)]])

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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted, scenario=trial)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
