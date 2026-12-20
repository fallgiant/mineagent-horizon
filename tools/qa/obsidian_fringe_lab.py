"""One dry first pickup beyond a lava-backed crust in disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/obsidian_fringe_lab.py VERSION
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from deep_lake_lab import (BANK, GOAL, KIT, NAME, X, Z, audit, check, emit, field,
                           field_lab, lab, mq, playing_tick, require_test, run)

START = [X, BANK, Z]
MASK = [X+2, BANK-1, Z]
LAVA = [X+2, BANK-2, Z]
TARGET = [X+13, BANK-1, Z]
BASE = [X+13, BANK-2, Z]


def server_check(finished):
    field.expect(MASK, "obsidian")
    field.expect(LAVA, "lava[level=0]")
    field.expect(TARGET, "air" if finished else "obsidian")
    field.expect(BASE, "stone")
    require_test("if score @s fringe_hurt matches 0")
    require_test(f"if score @s fringe_mined matches {int(finished)}")
    field.server_items("obsidian", int(finished))
    field.server_items("water_bucket", 1)
    field.server_items("diamond_pickaxe", 1)


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    # The close block is the only lid over a live source. No exposed
    # cooling target or other obsidian is present in the gallery.
    field.cmd(f"fill {X-8} {BANK-5} {Z-8} {X+19} {BANK+6} {Z+8} stone")
    field.cmd(f"fill {X-2} {BANK} {Z-2} {X+15} {BANK+3} {Z+2} air")
    for pos, name in [(MASK, "obsidian"), (LAVA, "lava"), (TARGET, "obsidian")]:
        field.cmd(f"setblock {field.xyz(pos)} {name}")
    field.tp(*START)
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..20]")
    field.supply(**KIT)
    for name, stat in [("fringe_hurt", "custom:minecraft.damage_taken"),
                       ("fringe_mined", "mined:minecraft.obsidian")]:
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
    playing_tick(proc, epoch, cancelled)
    server_check(False)
    emit("fixture", epoch=epoch, origin=START, mask=MASK, hazard=LAVA, target=TARGET,
         kit=KIT, goal=GOAL)


def survival_state(proc, epoch, cancelled, running):
    tick = playing_tick(proc, epoch, cancelled)
    state = mq.call("game.get_state", entities=False)
    safety = mq.call("agent.survival_status")
    status = mq.call("agent.campaign_status")
    check(state["instance"] == NAME and state["dimension"] == lab.credits.OVERWORLD
          and state["inWorld"] and not state["dead"] and not state["creative"]
          and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"] == 0),
          "Lost solo survival campaign")
    return tick, state, safety


def sample(proc, epoch, cancelled, running):
    tick, state, safety = survival_state(proc, epoch, cancelled, running)
    cells = mq.ctl("blocks", *LAVA, *TARGET)["blocks"]
    blocks = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in cells}
    check(len(blocks) == len(cells), "Duplicate gallery cell")
    row = dict(tick=tick, pos=state["block"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"], air=state["air"], lava=safety["inLava"], fire=safety["onFire"],
               mask=blocks.get(tuple(MASK)), hazard=blocks.get(tuple(LAVA)),
               target=blocks.get(tuple(TARGET), "air"), base=blocks.get(tuple(BASE)),
               count=sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:obsidian"),
               cursor=state["cursor"])
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and first["count"] == 0
          and first["target"] == "obsidian", "Missing empty start or intact target")
    prev = first
    for row in rows:
        check(row["mask"] == "obsidian" and row["hazard"] in ("lava", "lava[level=0]")
              and row["base"] == "stone", "Changed lava source, lid or landing support")
        check(row["hp"] == 20 and row["air"] == 300 and not any(row[k] for k in ("fire","wet","lava"))
              and 0 <= row["tick"]-prev["tick"] <= 30 and row["cursor"] >= prev["cursor"]
              and 0 <= prev["count"] <= row["count"] <= 1
              and row["target"] in (prev["target"], "air")
              and (not row["count"] or row["target"] == "air"), "Unsafe or discontinuous pickup")
        prev = row
    check(last["count"] == 1 and last["ground"] and last["tick"] > first["tick"]
          and sum((a-b)**2 for a,b in zip(last["pos"], TARGET)) <= 5, "Missing close dry pickup")
    return mining_receipt(first, last, epoch, page, TARGET)


def mining_receipt(first, last, epoch, page, target):
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and not any(e["type"] in ("mine_failed", "disconnected", "world_left", "player_died",
                                     "player_hurt", "damage_taken", "mission_gather_replanned")
                      for e in events), "Interrupted or incomplete campaign")
    pins = [e for e in events if e["type"] == "mission_step_started"
            and e["data"].get("tool") == "baritone.mine"]
    mines = [e for e in events if e["type"] == "block_mined"]
    check(len(pins) == len(mines) == 1 and pins[0]["data"]["observedAt"] == target
          and pins[0]["data"]["verify"] == [dict(kind="inventory", item="minecraft:obsidian", count=1)]
          and mines[0]["data"]["pos"] == target and pins[0]["id"] < mines[0]["id"] <= last["cursor"],
          "Missing or substituted target, mine or inventory receipt")
    return dict(target=target, pin=pins[0]["id"], cut=mines[0]["id"],
                pickupTicks=last["tick"]-first["tick"], end=last["pos"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+GOAL["seconds"]-10
    while time.monotonic() < deadline:
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if row["count"] and row["ground"]:
            break
        if len(rows)%10 == 0:
            audit(cursors)
        time.sleep(.025)
    else:
        raise RuntimeError("No dry fringe pickup")
    playing_tick(proc, epoch, cancelled)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    field_lab.session(proc, epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    server_check(True)
    return dict(proof, serverDamageTenths=0, serverMined=1, serverObsidian=1, sealedSource=LAVA)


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
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
