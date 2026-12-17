"""Supplied regression for an unlit, finished portal with the builder inside it.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2030 --seconds 240 -- python3 -B -u tools/qa/portal_recovery_lab.py VERSION

The default reproduces ignition_stair3's final low gallery. --turn 1, 2 or
3 rotates the whole chamber. No commands after handoff. Not a credits run.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
import field_lab
from field import check
from field_lab import NAME, lab
import ignition_stair_lab as stair
import mq
from rest_lab import emit

KIT = dict(flint_and_steel=1, iron_pickaxe=1, shield=1, iron_chestplate=1,
           iron_leggings=1, iron_helmet=1, iron_boots=1, stone_axe=1,
           cooked_porkchop=2, crafting_table=1, furnace=1, water_bucket=1,
           bucket=1, cobblestone=40)
POLICY = dict(stair.POLICY, seconds=100)
ORIGIN = (-23, -39, 5)


def at(turn, x, y, z):
    for _ in range(turn):
        x, z = -z, x
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def geometry(turn):
    check(turn in range(4), "Unknown orientation")
    cells = {at(turn, x, h, 0): "obsidian" for x in (-1, 0, 1, 2)
             for h in ((0, 1, 2) if x in (-1, 2) else (-1, 3))}
    for x, h, z in [(-1,-1,0), (2,-1,0), (0,-1,1), (1,-1,1), (2,-1,1),
                     (0,0,1), (1,0,1), (0,1,1)]:
        cells[at(turn, x, h, z)] = "cobblestone"
    for x, h in [(0,3), (1,3), (0,4)]:
        cells[at(turn, x, h, 1)] = "air"
    aperture = [at(turn, x, h, 0) for x in (0,1) for h in (0,1,2)]
    return cells, aperture


def box(turn, a, b):
    ends = list(zip(at(turn, *a), at(turn, *b)))
    return [min(pair) for pair in ends] + [max(pair) for pair in ends]


def observe(turn):
    coords = box(turn, (-2,-2,-1), (3,4,2))
    return {tuple(v[:3]): v[3].split("[")[0].removeprefix("minecraft:")
            for v in mq.ctl("blocks", *coords)["blocks"]}


def setup(proc, epoch, turn):
    field_lab.session(proc, epoch)
    field.reset()
    cells, aperture = geometry(turn)
    for a, b, block in [((-11,-7,-15), (8,8,5), "stone"), ((-7,-1,-11), (4,2,1), "air")]:
        field.cmd(f"fill {field.xyz(box(turn,a,b))} {block}")
    for p, block in cells.items():
        field.cmd(f"setblock {field.xyz(p)} {block}")
    # Reproduce the recorded offset inside the left half, including view direction.
    x, y, z = at(turn, .076240968, 0, -.168137496)
    pos = [x+.5, y, z+.5]
    field.cmd(f"tp @s {field.xyz(pos)} {-83.2649 + 90*turn} -52.6715")
    field.ticks(10)
    field.supply(**KIT)
    stair.playing_tick(proc, epoch, lambda: False)
    field_lab.session(proc, epoch)
    check(math.dist(field.player()["position"], pos) < .03, "Unexpected start pose")
    for item in ("diamond", "diamond_pickaxe", "obsidian", "fire_charge", "flint_and_steel"):
        field.server_items(item, KIT.get(item, 0))
    for p, block in cells.items():
        field.expect(p, block)
    for p in aperture:
        field.expect(p, "air")
    seen = observe(turn)
    for i in range(-2,4):
        for h in range(-2,5):
            for k in range(-1,3):
                p = at(turn, i, h, k)
                default = "stone" if h < -1 or h > 2 or k == 2 else "air"
                check(seen.get(p, "air") == cells.get(p, default), ("Incorrect chamber", p))
    check(not mq.call("agent.campaign_status")["active"], "Unexpected campaign")
    emit("fixture", epoch=epoch, quarterTurns=turn, pose=pos, kit=KIT, policy=POLICY,
         frame=[p for p,b in cells.items() if b=="obsidian"], aperture=aperture)


def verify(rows, lit, changes, events, turn):
    first, last = rows[0], rows[-1]
    check(first["pos"] == list(ORIGIN) and first["dim"] == stair.OVER
          and all(r["dim"] == stair.OVER for r in rows[:-1])
          and last["dim"] == stair.NETHER and len(last["pos"]) == 3
          and all(type(x) is int for x in last["pos"]), "Missing physical portal transit")
    check(all(r["screen"]=="playing" and r["hp"]==20 and r["obsidian"]==0
              and r["flint_and_steel"]==1 for r in rows)
          and all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"]
                  for a,b in zip(rows, rows[1:])), "Damage, missing supplies or clock regression")
    cells, aperture = geometry(turn)
    expected = stair.gate(dict(cells) | {p:"nether_portal" for p in aperture})
    check(lit and expected and all(sorted(map(tuple, lit[k])) == expected[k] for k in expected)
          and any(r["tick"]==lit["tick"] and r["cursor"]==lit["cursor"] for r in rows[1:-1]),
          "No proof of ignition in the supplied frame")
    check(len(changes)==1 and changes[0]["event"]=="dimension"
          and changes[0]["from"]==stair.OVER and changes[0]["to"]==stair.NETHER
          and first["tick"] < lit["tick"] < changes[0]["tick"] <= last["tick"],
          "Missing ordered dimension event")
    check([e["id"] for e in events]==list(range(first["cursor"]+1,last["cursor"]+1))
          and all(e["type"] not in ("player_died","world_left","disconnected","block_mined")
                  and not (e["type"]=="mission_step_started"
                           and e["data"].get("tool") in ("baritone.mine","crafting.craft","furnace.smelt"))
                  for e in events), "Lost history or unnecessary resource diversion")
    return dict(lit=lit, transition=changes[0], arrival=last["pos"],
                ignitionTicks=lit["tick"]-first["tick"], entryTicks=last["tick"]-first["tick"])


def trial(proc, epoch, turn):
    setup(proc, epoch, turn)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    first = stair.sample(proc, epoch, False)
    check(first and first["pos"] == list(ORIGIN), "Missing start inside frame")
    rows, events, changes = [first], [], []
    after = first["cursor"]
    lit = None
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+90
    while time.monotonic() < deadline:
        time.sleep(.1)
        row = stair.sample(proc, epoch, True)
        stair.audit(cursors, changes)
        if row is None:
            continue
        rows.append(row)
        if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
            page = mq.call("agent.wait", after=after, all=True, limit=128)
            check(page["epoch"]==epoch and not page["truncated"] and page["cursor"]>=row["cursor"],
                  "Lost native events")
            events.extend(e for e in page["events"] if e["id"]<=row["cursor"])
            after = row["cursor"]
        if row["dim"] == stair.NETHER:
            break
        if lit is None:
            gate = stair.gate(observe(turn))
            if gate:
                lit = dict(gate, tick=row["tick"], cursor=row["cursor"])
                emit("ignited", **lit)
    else:
        raise RuntimeError("Timed out before Nether entry")
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
    stair.audit(cursors, changes)
    return verify(rows, lit, changes, events, turn)


def run(version, turn):
    check(field.INSTANCE==mq.INSTANCE==NAME, "Wrong portal recovery session")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing resources")
    lab.CACHE.mkdir(parents=True, exist_ok=True, mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE, prefix="rim-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp", prefix="rim-") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, lambda:False)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, turn)
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode==0, "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, epoch=epoch, version=version, quarterTurns=turn, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--turn", type=int, choices=range(4), default=0)
    args = parser.parse_args()
    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupt)
    try:
        emit("verdict", **run(args.version, args.turn))
    except (Exception, KeyboardInterrupt) as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
