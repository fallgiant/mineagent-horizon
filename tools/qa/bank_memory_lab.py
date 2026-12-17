"""Supplied shore recall after an autonomous food trip in a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/bank_memory_lab.py VERSION

The first lava scout must immediately turn back from the upper terrace.
All vertical surface probes there hit the overhang before the lake. The
shore remains visible underneath. Stop at the first verified frame growth.
This is a behavioral test, not instrumentation of the internal cache.
"""
import argparse
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import edge_cast_lab as edge
from edge_cast_lab import field, field_lab, check, emit, mq, stair
from edge_approach_lab import at
from retreat_meal_lab import run

START = at(1, 1, -10)
HAY = at(1, 6, -51)
STEPS = (-8, -14, -21, -29, -37, -48)
KIT = {k: n for k, n in edge.KIT.items() if k != "cooked_porkchop"}
KIT.update(crafting_table=1, stick=2)
GOAL = dict(edge.POLICY, seconds=180)
RIM = {at(i, -1, 0) for i in (1, 2)}
SHELF = {at(x, 5, z) for x in range(4) for z in range(6)}


def layout():
    yield (-11, -3, -57), (11, 14, 12), "glass hollow"
    yield (-10, -2, -56), (10, -1, 11), "stone"
    for y, end in enumerate(STEPS):
        yield (-10, y, -56), (10, y, end), "grass_block" if y == 5 else "stone"
    yield (1, 6, -51), (1, 6, -51), "hay_block"
    # Five air cells over every source, leaving the compact working space
    # intact. The shelf meets the rear wall and starts over the lake itself.
    yield (-1, 5, 0), (4, 5, 11), "stone"
    yield (0, -1, 0), (3, -1, 5), "lava"


def setup(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    field.reset()
    for a, b, block in layout():
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(edge.box(0, a, b))} {block}")
    field.tp(*START)
    field.ticks(12)
    field.supply(**KIT)
    stair.playing_tick(proc, epoch, cancelled)
    field_lab.session(proc, epoch)
    for p in sorted(edge.pool(0)):
        field.expect(p, "lava[level=0]")
    field.expect(HAY, "hay_block")
    for y, end in enumerate(STEPS):
        field.expect(at(1, y, end), "grass_block" if y == 5 else "stone")
    blocks = edge.observe(0)
    for p in SHELF:
        check(blocks.pop(p, None) == "stone", "Incomplete overhang")
    for x in range(-1, 5):
        for z in range(11):
            p = at(x, 5, z)
            if p not in SHELF:
                check(blocks.pop(p, None) == "stone", "Missing shelf shoulder")
    edge.validate_start(0, blocks)
    check(field.player()["block_pos"] == list(START), "Wrong start")
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    plan = mq.call("agent.progression", **dict(GOAL, goal="dragon", pinnedGather=True, creditsRun=True))
    check(plan["next"]["kind"] == "forage", ("Expected unmet food reserve", plan))
    emit("fixture", epoch=epoch, start=START, hay=HAY, terrain=list(layout()), kit=KIT, goal=GOAL)


def present_hay():
    blocks = mq.ctl("blocks", *HAY, *HAY)["blocks"]
    return any(tuple(b[:3]) == HAY and b[3].split("[")[0].removeprefix("minecraft:") == "hay_block"
               for b in blocks)


def verify(rows):
    initial, last = rows[0], rows[-1]
    check(initial["pos"] == list(START) and initial["items"] == KIT and initial["hay"],
          "Invalid initial food or equipment")
    check(all(r["hp"] == 20 and r["dim"] == stair.OVER and r["shelf"]
              and not any(r["items"].get(k) for k in edge.FORBIDDEN) for r in rows)
          and all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"] for a,b in zip(rows, rows[1:])),
          "Damage, changed terrain, alternate supplies or discontinuous trace")
    trips = [(i, r) for i, r in enumerate(rows) if r["phase"] == "exploring"]
    check(trips and trips[0][1]["strategy"] == "approach_field", "Missing autonomous field approach")
    ret = next(((i,r) for i,r in trips if r["strategy"] != "approach_field"), None)
    check(ret is not None, "No return")
    i, turn = ret
    dest = turn.get("destination") or []
    check(turn["strategy"] == "approach_bank" and len(dest) == 3
          and turn["pos"][1] == HAY[1] and abs(turn["pos"][2]-HAY[2]) <= 3
          and dest[2] >= turn["pos"][2]+24 and dest[1] < HAY[1]
          and turn["items"].get("bread", 0) >= 2 and not turn["hay"],
          ("No direct bank recall from supplied blind spot", turn))
    check(any(r["pos"][1] == HAY[1] and not r["hay"]
              and any(r["items"].get(k) for k in ("hay_block", "wheat", "bread"))
              for r in rows[1:i]), "Missing harvest before return")
    check(all(r["sources"] == 24 and not r["rim"] for r in rows[:i+1]),
          "Lake changed before return")
    check(all(r["strategy"] == "approach_bank" for j,r in trips if j >= i),
          "Fell back to ordinary exploration")
    check(any(r["pos"][2] <= START[2]-16 and r["pos"][1] < HAY[1] for r in rows[i+1:-1])
          and any(r["pos"][2] >= START[2] and r["pos"][1] <= START[1] for r in rows[i+1:-1]),
          "Incomplete downhill return")
    check(last["phase"] == "speedcasting" and last["rim"]
          and set(map(tuple, last["rim"])) <= RIM and last["sources"] < 24
          and last["tick"] > turn["tick"] and last["pos"][1] <= START[1]+2,
          "No compact cast at the original lake")
    edge.check_plan(last["plan"])
    return dict(foodSeconds=turn["seconds"], firstRimSeconds=last["seconds"],
                returnDestination=dest, receipt=last["rim"])


def trial(proc, epoch, cancelled):
    setup(proc, epoch, cancelled)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    changes, rows = [], []
    began = time.monotonic()
    while time.monotonic()-began < GOAL["seconds"]-5:
        check(not cancelled(), "Interrupted")
        row = stair.sample(proc, epoch, bool(rows))
        stair.audit(cursors, changes)
        check(not changes, "Unexpected dimension change")
        if row is not None:
            cells = edge.observe(0)
            status = mq.call("agent.campaign_status")
            result = status.get("lastResult") or {}
            row.update(seconds=round(time.monotonic()-began, 3), items=field.counts(),
                       phase=status.get("phase"), strategy=result.get("strategy"),
                       destination=result.get("destination"), plan=result.get("next") or {},
                       hay=present_hay(), shelf=SHELF <= edge.select(cells, "stone"),
                       sources=len(edge.pool(0) & edge.select(cells, "lava")),
                       rim=sorted(RIM & edge.select(cells, "obsidian")))
            if not rows or any(row[k] != rows[-1][k] for k in
                               ("phase", "strategy", "destination", "items", "hay", "rim")):
                emit("supply", **row)
            rows.append(row)
            if len(rows) == 1:
                check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
            elif row["rim"]:
                break
        time.sleep(.1)
    else:
        raise RuntimeError("No frame growth before deadline")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign did not cancel")
    stair.audit(cursors, changes)
    check(not changes, "Unexpected dimension change")
    field_lab.session(proc, epoch)
    # Server receipt after cancellation only. No commands during the handoff.
    field.expect(HAY, "air")
    field.expect(rows[-1]["rim"][0], "obsidian")
    return verify(rows)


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
        result = run(parser.parse_args().version, lambda: interrupted, trial_fn=trial)
        emit("verdict", **{k: v for k, v in result.items() if k not in ("event", "supplied", "creditsEligible")})
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
