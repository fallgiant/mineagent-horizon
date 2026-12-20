"""Disposable two-deep lava pickup on a dry underground bank. Never a credits run.

eval "$(agentdesk env)"
MINEAGENT_QA_TPS=100 MINEAGENT_QA_INCIDENTS="$HOME/.cache/horizon-mineagent/backing-incidents" \
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/backing_lab.py VERSION
"""
import argparse
import json
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from deep_lake_lab import (BANK, X, Z, audit, check, emit, field, field_lab, mq,
                           playing_tick, require_test, run)
from obsidian_fringe_lab import mining_receipt, survival_state
from qa_speed import accelerate

START = [X, BANK, Z]
SOURCE = [X+1, BANK-1, Z]
SUPPORT = [X+1, BANK-2, Z]
ANCHOR = [X+1, BANK-3, Z]
KIT = dict(cobblestone=32, water_bucket=1, diamond_pickaxe=1, flint_and_steel=1, cooked_beef=4)
GOAL = dict(goal="portal", freshWorld=True, allowBreak=True, allowPlace=True, explore=True,
            autoRespawn=False, seconds=60)
LAVA = ("lava", "lava[level=0]")


def server_check(finished):
    n = int(finished)
    field.expect(ANCHOR, "stone")
    field.expect(SUPPORT, "cobblestone" if finished else "lava[level=0]")
    field.expect(SOURCE, "air" if finished else "lava[level=0]")
    for item, count in [("obsidian", n), ("cobblestone", KIT["cobblestone"]-n),
                        ("diamond_pickaxe", 1), ("water_bucket", 1)]:
        field.server_items(item, count)
    require_test("if score @s bank_hurt matches 0")
    require_test(f"if score @s bank_mined matches {n}")
    require_test(f"if score @s bank_pickup matches {n}")
    require_test(f"if score @s bank_placed matches {n}")


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    playing_tick(proc, epoch, cancelled)
    # Only one column, no shallow alternative and no obsidian. Keep the
    # ordinary bank and its retreat clear. The goal has no coordinates.
    field.cmd(f"fill {X-10} {BANK-6} {Z-10} {X+10} {BANK+6} {Z+10} stone")
    field.cmd(f"fill {X-4} {BANK} {Z-4} {X+4} {BANK+3} {Z+4} air")
    field.cmd(f"fill {field.xyz(SUPPORT)} {field.xyz(SOURCE)} lava")
    field.tp(*START)
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..20]")
    field.supply(**KIT)
    for name, stat in [("bank_hurt", "custom:minecraft.damage_taken"),
                       ("bank_mined", "mined:minecraft.obsidian"),
                       ("bank_pickup", "picked_up:minecraft.obsidian"),
                       ("bank_placed", "used:minecraft.cobblestone")]:
        field.cmd(f"scoreboard objectives add {name} minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {name} 0")
    playing_tick(proc, epoch, cancelled)
    server_check(False)
    emit("fixture", epoch=epoch, origin=START, source=SOURCE, support=SUPPORT, anchor=ANCHOR,
         kit=KIT, goal=GOAL)


def sample(proc, epoch, cancelled, running):
    tick, state, safety = survival_state(proc, epoch, cancelled, running)
    cells = mq.ctl("blocks", *ANCHOR, *SOURCE)["blocks"]
    blocks = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in cells}
    check(len(blocks) == len(cells) and set(blocks) <= set(map(tuple, [SOURCE, SUPPORT, ANCHOR])),
          "Invalid column scan")
    row = dict(tick=tick, cursor=state["cursor"], pos=state["block"], ground=state["onGround"],
               hp=state["health"], wet=state["inWater"], air=state["air"],
               lava=safety["inLava"], fire=safety["onFire"],
               anchor=blocks.get(tuple(ANCHOR)), support=blocks.get(tuple(SUPPORT)),
               source=blocks.get(tuple(SOURCE), "air"),
               count=sum(i["count"] for i in state["inventory"] if i["item"] == "minecraft:obsidian"))
    emit("sample", **row)
    return row


def verify(rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(first["pos"] == START and first["ground"] and not first["wet"] and first["count"] == 0
          and first["support"] in LAVA and first["source"] in LAVA, "Missing two-deep start")
    prev = first
    backed = cooled = None
    for row in rows:
        check(row["hp"] == 20 and row["air"] == 300 and not row["fire"] and not row["lava"]
              and 0 <= row["tick"]-prev["tick"] <= 30 and row["cursor"] >= prev["cursor"]
              and 0 <= prev["count"] <= row["count"] <= 1 and row["anchor"] == "stone",
              "Unsafe or discontinuous sample")
        if row["support"] == "cobblestone" and backed is None:
            backed = row["tick"]
        if row["source"] == "obsidian" and cooled is None:
            cooled = row["tick"]
        check(row["support"] in (LAVA if backed is None else ("cobblestone",))
              and row["source"] in (LAVA if cooled is None else ("obsidian", "air"))
              and (cooled is None or backed is not None)
              and (row["source"] not in LAVA or row["pos"][::2] != SOURCE[::2])
              and (prev["source"] != "air" or row["source"] == "air")
              and (not row["count"] or row["source"] == "air"), "Invalid support or cooling sequence")
        prev = row
    # One observation can span placement and cooling at high TPS. The server
    # checks both exact block states and the independent item-use statistic.
    check(backed is not None and cooled is not None and first["tick"] <= backed <= cooled < last["tick"]
          and last["count"] == 1 and last["ground"] and not last["wet"], "Missing dry pickup")
    proof = mining_receipt(first, last, epoch, page, SOURCE)
    return dict(proof, supportTick=backed, cooledTick=cooled)


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    speed = accelerate(mq.call) or dict(rate=20, multiplier=1)
    emit("speed", speed=speed)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+GOAL["seconds"]
    while time.monotonic() < deadline:
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        check(row["tick"]-rows[0]["tick"] <= GOAL["seconds"]*20, "Exceeded game-time budget")
        if row["count"] and row["ground"] and not row["wet"]:
            break
        if len(rows) % 10 == 0:
            audit(cursors)
        time.sleep(.025/speed["multiplier"])
    else:
        raise RuntimeError("No dry pickup before timeout")
    playing_tick(proc, epoch, cancelled)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign remained active")
    field_lab.session(proc, epoch)
    audit(cursors)
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    emit("history", page=page)
    proof = verify(rows, epoch, page)
    server_check(True)
    return dict(proof, speed=speed, serverDamageTenths=0, serverMined=1, serverPlaced=1,
                serverObsidian=1, waterRecovered=True)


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
