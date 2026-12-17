"""Replay an eight-iron armor cook and its adjacent vein in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/iron_stockpile_lab.py VERSION --case both

Each case requires a successful shutdown. These are supplied production steps.
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from iron_overlap_lab import check, disposable, emit, field, field_lab, mq

POLICY = dict(goal="credits", freshWorld=True, allowBreak=True, allowPlace=True,
              autoRespawn=False, fastStart=True, surveyLakes=True, explore=True,
              maxSteps=1, maxAttempts=1, seconds=160)
ARGS = dict(cleanupAfter=True, count=8, fuel="minecraft:jungle_planks",
            input="minecraft:raw_iron", output="minecraft:iron_ingot", privateFurnace=True)
KIT = dict(andesite=4, brown_wool=1, cobblestone=67, cooked_mutton=2,
           crafting_table=1, diorite=19, dirt=22, granite=13, jungle_log=1,
           jungle_planks=7, raw_iron=8, stick=2, stone_axe=1, stone_pickaxe=1,
           wooden_pickaxe=1, furnace=1)


def at(x, y, z):
    return [field.X+x, 33+y, field.Z+z]


SITE = at(0, 0, -1)
FACE = [at(0, y, 1) for y in (1, 0)]  # head before feet
VEIN = FACE + [at(x, y, 1) for x in (1, 2) for y in (0, 1)]


def terrain(case):
    # Translated 5x4x5 crop from series 16. Restore the pre-placement air
    # cell and seal the far end of the descending passage in dry rock.
    yield (-8, -7, -8), (8, 7, 8), "stone"
    yield (-2, -1, -2), (0, 0, -2), "air"
    yield (0, 0, -2), (0, 1, 0), "air"
    yield (-2, -1, 1), (-1, -1, 1), "coal_ore"
    yield (-2, -1, 2), (-2, 0, 2), "coal_ore"
    yield (0, 0, 1), (2, 1, 1), "iron_ore"
    if case == "unsafe":
        yield (0, 0, 2), (0, 1, 2), "water"


def check_vein(case, extra):
    for i, p in enumerate(VEIN):
        field.expect(p, "air" if i < extra else "iron_ore")
    for y in (0, 1):
        field.expect(at(0, y, 2), "water[level=0]" if case == "unsafe" else "stone")
    field.expect(SITE, "air")


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    for a, b, name in terrain(case):
        field.cmd(f"fill {field.xyz(at(*a))} {field.xyz(at(*b))} minecraft:{name}")
    field.tp(*at(0, 0, 0))
    field.ticks()
    field.cmd("kill @e[type=minecraft:item,distance=..18]")
    field.cmd("difficulty normal")
    check_vein(case, 0)
    for slot, name, damage in [(6, "wooden_pickaxe", 3), (7, "stone_pickaxe", 123)]:
        spec = f"{name}[minecraft:damage={damage}]"
        field.cmd(f"item replace entity @s hotbar.{slot} with minecraft:{spec}")
        field.server_items(spec, 1, slots=f"hotbar.{slot}")
    for name, count in KIT.items():
        if not name.endswith("_pickaxe"):
            for n in range(0, count, 64):
                field.give(name, min(64, count-n))
            field.server_items(name, count)
    field.inventory(KIT)
    player = field.player()
    check(player["block_pos"] == at(0, 0, 0) and player["food"] == 20, player)
    hint = mq.call("agent.progression", **dict(POLICY, goal="dragon", creditsRun=True,
                                                pinnedGather=True))
    step = hint["next"]
    emit("fixture", case=case, policy=POLICY, kit=KIT, stage=hint.get("stage"), step=step)
    check(hint.get("stage") == "armor" and step.get("tool") == field.SMELT
          and step.get("arguments") == ARGS, ("Unexpected production plan", hint))


def probe(extra):
    """One server command binds active furnace, broken face and inventory."""
    pos = field.xyz(SITE)
    cmd = f"execute if block {pos} minecraft:furnace[lit=true]"
    for i, p in enumerate(FACE):
        cmd += f" if block {field.xyz(p)} minecraft:" + ("air" if i < extra else "iron_ore")
    if extra:
        cmd += f" if items block {pos} container.0 minecraft:raw_iron"
        cmd += " if items entity @s container.* minecraft:raw_iron"
    else:
        cmd += " unless items entity @s container.* minecraft:raw_iron"
        cmd += f" if items block {pos} container.0 minecraft:raw_iron"
    reply = field.cmd(cmd).get("chat", [])[-1:]
    if reply not in [[f"Test passed. Count: {n}"] for n in range(1, 9)]:
        return None
    count = int(reply[0][-1])
    if extra and count != extra:
        return None
    return dict(extra=extra, remaining=None if extra else count, command=cmd, reply=reply[0])


def verify(epoch, cursor, page, receipts, case):
    check(len(receipts) >= 2, ("Missing server confirmations", receipts))
    a, b = receipts[0], receipts[-1]
    extra = b["extra"]
    check(a["extra"] == 0 and a["remaining"] == 8 and 0 < b["tick"] - a["tick"] < 1600
          and (extra in (1, 2) if case == "vein" else extra == 0 and 0 < b["remaining"] < 8),
          ("Missing evidence during the original burn", receipts))
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False
          and [e["id"] for e in events] == list(range(cursor+1, page["cursor"]+1)),
          "Discontinuous campaign history")
    order = ["campaign_started", "mission_started", "job_started", "mission_step_started"]
    if extra:
        order += ["iron_overlap_started", "iron_overlap_stockpiled"]
    order += ["furnace_completed", "job_completed", "mission_step_verified", "mission_ended", "campaign_ended"]
    forbidden = {"block_mined", "job_failed", "player_died", "disconnected", "world_left",
                 "navigation_started", "furnace_failed", "workshop_interrupted"}
    types = [e["type"] for e in events]
    check([t for t in types if t in order or t.startswith("iron_overlap_") or t in forbidden] == order,
          ("Unexpected job or overlap history", types))
    data = {e["type"]: e["data"] for e in events if e["type"] in order}
    if extra:
        check(data["iron_overlap_started"] == FACE[0] and data["iron_overlap_stockpiled"]["extra"] == extra,
              ("Wrong target or pickup", data))
    step = data["mission_step_started"]
    job, done = data["job_started"], data["job_completed"]
    result = done["result"]
    check(step == data["mission_step_verified"] and data["mission_ended"]["steps"] == 1
          and data["campaign_ended"]["steps"] == 1 and data["campaign_ended"]["phase"] == "attempt_limit"
          and job["id"] and job["id"] == done["id"] and job["tool"] == step["tool"] == field.SMELT
          and step["arguments"] == ARGS and result == data["furnace_completed"]
          and result["requestedOutput"] == result["collectedOutput"] == 8
          and result["position"] == ", ".join(map(str, SITE))
          and result["phase"] == "cleaned" and result["ownedStations"] == []
          and result["placedByHelper"] is True and not result.get("failure"),
          ("Unexpected station or production", data))
    return dict(case=case, extra=extra, job=job["id"], server=receipts, output=8)


def trial(proc, epoch, cancelled, case):
    def guard():
        check(not cancelled() and field_lab.lab.owns_control(proc, field_lab.NAME),
              "Interrupted or lost isolated client")
        state = field.guard()
        check(mq.call("mineagent.bridge_status")["epoch"] == epoch
              and state["gamemode"] == "survival" and state["player"]["health"] == 20,
              "Changed session or unsafe survival state")
        return state["ticks"]

    setup(proc, epoch, case)
    t0 = guard()
    cursor = mq.call("game.get_state", entities=False)["cursor"]
    check(mq.call("agent.campaign_start", **POLICY).get("active") is True, "Campaign refused")
    receipts = []
    deadline = time.monotonic() + 165
    while time.monotonic() < deadline:
        tick = guard()
        status = mq.call("agent.campaign_status")
        check(status["creativeSeen"] is False and status["respawns"] == 0, "Creative mode or respawn")
        raw = field.counts().get("raw_iron", 0)
        # Client observations only schedule server probes. The control must
        # show actual progress through the same load without breaking ore.
        if not receipts:
            blocks = mq.ctl("blocks", *SITE, *SITE)["blocks"]
            pending = not raw and any("furnace[" in b[3] and "lit=true" in b[3] for b in blocks)
        elif case == "unsafe":
            pending = len(receipts) == 1 and not raw and tick-receipts[0]["tick"] >= 225
        else:
            pending = receipts[-1]["extra"] < raw <= 2
        if pending:
            proof = probe(raw)
            if proof:
                receipts.append(dict(proof, tick=tick))
                emit("server", **receipts[-1])
        if status["active"] is False:
            break
        time.sleep(.05 if not receipts or tick-receipts[0]["tick"] < 180 else .35)
    else:
        raise RuntimeError("Campaign failed to finish")
    page = mq.call("agent.wait", after=cursor, all=True, limit=128)
    emit("history", events=page["events"])
    proof = verify(epoch, cursor, page, receipts, case)
    field_lab.session(proc, epoch)
    extra = proof["extra"]
    check_vein(case, extra)
    final = dict(KIT, iron_ingot=8, jungle_planks=1, raw_iron=extra)
    field.inventory({name: n for name, n in final.items() if n})
    for item in ("raw_iron", "iron_ingot", "jungle_planks", "furnace"):
        field.server_items(item, final[item])
    reply = field.cmd("execute unless entity @e[type=minecraft:item,distance=..12]")
    check(reply.get("chat", [])[-1:] == ["Test passed"], ("Uncollected drops", reply))
    guard()
    return dict(**proof, ticks=tick-t0, inventory=final)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=("vein", "unsafe", "both"), default="vein")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    failed = False
    for case in (("vein", "unsafe") if args.case == "both" else (args.case,)):
        try:
            print(json.dumps(disposable(args.version, lambda: interrupted,
                                        scenario=lambda *a: trial(*a, case))), flush=True)
        except Exception as exc:
            failed = True
            emit("verdict", passed=False, case=case, reason=str(exc))
            if interrupted:
                break
    sys.exit(int(failed))
