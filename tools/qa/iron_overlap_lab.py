"""Campaign mining while a supplied iron load burns on disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/iron_overlap_lab.py VERSION --fuel coal

Repeat with --fuel oak_planks. Require exit 0 and a passing shutdown verdict.
This tests one autonomous production step, never a credits run.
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
import field_lab
import mq
from field import X, Y, Z, check
from rest_lab import emit
from stair_escape_lab import run as disposable

# The conventional route needs a three-ingot pick. Two raw in inventory
# and one exposed block make mining the last unit the planner's next action.
POLICY = dict(goal="dragon", freshWorld=True, allowBreak=True, allowPlace=True,
              autoRespawn=False, surveyLakes=False, explore=False, maxSteps=1,
              maxAttempts=1, seconds=90)
FUEL = dict(coal=1, oak_planks=2)
ORE = [X + 1, Y, Z]
BASE = dict(stone_pickaxe=1, furnace=1, stick=2, cooked_beef=3)
FINISH = dict(BASE, iron_ingot=3)


def setup(proc, epoch, fuel):
    field_lab.session(proc, epoch)
    field.reset()
    kit = dict(BASE, raw_iron=2, **{fuel: FUEL[fuel]})
    field.cmd(f"setblock {field.xyz(ORE)} minecraft:iron_ore")
    field.supply(**kit)
    field.expect(ORE, "iron_ore")
    for item, count in dict(kit, iron_ingot=0).items():
        field.server_items(item, count)
    check(not station(), "Unexpected existing furnace")
    hint = mq.call("agent.progression", **POLICY, pinnedGather=True)["next"]
    check(hint.get("kind") == "gather" and hint.get("tool") == "baritone.mine"
          and hint.get("observedAt") == ORE and hint.get("finishIronLoad") is True,
          ("Planner did not choose the supplied final ore", hint))
    emit("fixture", epoch=epoch, kit=kit, policy=POLICY, hint=hint)


def station():
    blocks = mq.ctl("blocks", X-6, Y, Z-6, X+6, Y+4, Z+6)["blocks"]
    positions = []
    for block in blocks:
        name = block[3].split("[")[0]
        if name == "minecraft:furnace":
            positions.append(block[:3])
        else:
            check(block[:3] == ORE and name == "minecraft:iron_ore", ("Unexpected block", block))
    check(len(positions) <= 1, "Multiple furnaces")
    return positions[0] if positions else None


def probe(pos, after):
    # One server-side test per receipt. Every predicate and the slot count
    # must hold simultaneously, independent of native events or client lag.
    ore = "air" if after else "iron_ore"
    where = field.xyz(pos)
    cmd = (f"execute if block {where} minecraft:furnace[lit=true] "
           f"if block {field.xyz(ORE)} minecraft:{ore} "
           f"if items block {where} container.0 minecraft:raw_iron")
    reply = field.cmd(cmd)
    count = 3 if after else 2
    if reply.get("chat", [])[-1:] != [f"Test passed. Count: {count}"]:
        return None
    return dict(position=pos, ore=ore, raw=count, command=cmd, reply=reply["chat"][-1])


def verify(epoch, cursor, page, receipts, fuel):
    check(len(receipts) == 2, ("Missing simultaneous server receipts", receipts))
    a, b = receipts
    check(a["position"] == b["position"] != ORE and a["ore"] == "iron_ore" and b["ore"] == "air"
          and a["raw"] == 2 and b["raw"] == 3 and 0 < b["tick"] - a["tick"] < 200,
          ("Missing reload before first output", receipts))
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False
          and [e["id"] for e in events] == list(range(cursor+1, page["cursor"]+1)),
          "Discontinuous campaign history")
    order = ["campaign_started", "mission_started", "job_started", "mission_step_started",
             "iron_overlap_started", "iron_overlap_loaded", "furnace_completed", "job_completed",
             "mission_step_verified", "mission_ended", "campaign_ended"]
    check([e["type"] for e in events if e["type"] in order] == order
          and not any(e["type"] in ("block_mined", "job_failed", "player_died", "disconnected",
                                     "world_left", "navigation_started", "furnace_failed") for e in events),
          ("Missing overlap or independent job", [e["type"] for e in events]))
    data = {e["type"]: e["data"] for e in events if e["type"] in order}
    step = data["mission_step_started"]
    check(step == data["mission_step_verified"] and data["mission_ended"]["steps"] == 1
          and data["campaign_ended"]["steps"] == 1 and data["campaign_ended"]["phase"] == "attempt_limit",
          "Expected one verified step and the configured campaign boundary")
    args = step["arguments"]
    job = data["job_started"]
    done = data["job_completed"]
    result = done["result"]
    check(job["id"] and done["id"] == job["id"] and job["tool"] == step["tool"] == field.SMELT
          and step["mineWhileLit"] == data["iron_overlap_started"] == ORE
          and args["fuel"] == "minecraft:"+fuel and args["count"] == 2
          and args["input"] == "minecraft:raw_iron" and args["output"] == "minecraft:iron_ingot"
          and args["privateFurnace"] is True and args["cleanupAfter"] is True
          and data["iron_overlap_loaded"]["extra"] == 1 and result == data["furnace_completed"]
          and result["requestedOutput"] == result["collectedOutput"] == 3
          and result["position"] == ", ".join(map(str, a["position"]))
          and result["phase"] == "cleaned" and result["ownedStations"] == []
          and result["placedByHelper"] is True and not result.get("failure"),
          ("Wrong station, order or output", data))
    return dict(fuel=fuel, job=job["id"], reloadTicks=b["tick"]-a["tick"],
                server=receipts, output=result["collectedOutput"])


def trial(proc, epoch, cancelled, fuel):
    def guard():
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME),
              "Interrupted or lost isolated client")
        state = field.guard()
        check(mq.call("mineagent.bridge_status")["epoch"] == epoch
              and state["gamemode"] == "survival" and state["player"]["health"] == 20,
              "Changed session or unsafe survival state")
        return state["ticks"]

    guard()
    setup(proc, epoch, fuel)
    t0 = guard()
    cursor = mq.call("game.get_state", entities=False)["cursor"]
    check(mq.call("agent.campaign_start", **POLICY).get("active") is True, "Campaign refused")
    # No controls or jobs after handoff. Server commands only query state.
    receipts = []
    pos = None
    deadline = time.monotonic() + 95
    while time.monotonic() < deadline:
        tick = guard()
        status = mq.call("agent.campaign_status")
        check(status["creativeSeen"] is False and status["respawns"] == 0,
              "Creative mode or respawn")
        if len(receipts) < 2:
            current = station()
            if current:
                pos = pos or current
                check(current == pos, "Furnace moved")
                proof = probe(pos, bool(receipts))
                if proof:
                    receipts.append(dict(proof, tick=tick))
                    emit("server", **receipts[-1])
            check(tick-t0 < 360 or len(receipts) == 2, "Overlap window elapsed")
        if status["active"] is False:
            break
        time.sleep(.04 if len(receipts) < 2 else .35)
    else:
        raise RuntimeError("Campaign failed to finish")
    page = mq.call("agent.wait", after=cursor, all=True, limit=128)
    emit("history", events=page["events"])
    proof = verify(epoch, cursor, page, receipts, fuel)
    field_lab.session(proc, epoch)
    field.verify({}, FINISH)
    field.server_items("raw_iron", 0)
    field.server_items(fuel, 0)
    field.expect(ORE, "air")
    field.expect(pos, "air")
    reply = field.cmd("execute unless entity @e[type=minecraft:item,distance=..12]")
    check(reply.get("chat", [])[-1:] == ["Test passed"], ("Uncollected drops", reply))
    guard()
    return dict(**proof, ticks=tick-t0, inventory=FINISH)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--fuel", choices=tuple(FUEL), default="coal")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(disposable(args.version, lambda: interrupted,
                                    scenario=lambda *a: trial(*a, args.fuel))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, fuel=args.fuel, reason=str(exc))
        sys.exit(1)
