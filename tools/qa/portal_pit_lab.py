"""Replay a funded portal stall in a disposable supplied FleetLab, never a credits trial.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 540 -- python3 -B -u tools/qa/portal_pit_lab.py VERSION

The 21x12x21 block types and inventory totals come from the post-flint
survival trace. Translate the pit, center the player, hold leaves persistent,
and normalize litter direction. No mobs or further commands after handoff.
"""
import argparse
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import field
from field import check
import field_lab
from field_lab import NAME, lab
import ignition_stair_lab as stair
import mq
from rest_lab import emit
from scenarios import server_food
from expedition import random_tick_speed

ORIGIN = field.X, field.Y+32, field.Z
LEGEND = dict(zip("#dgGoObB+cu", ("stone", "dirt", "gravel", "grass_block", "oak_leaves",
                                   "oak_log", "birch_leaves", "birch_log", "leaf_litter",
                                   "coal_ore", "copper_ore")))
PICKS = {0: ("diamond_pickaxe", 1561, 1478), 2: ("iron_pickaxe", 250, 81),
         3: ("stone_pickaxe", 131, 94), 6: ("wooden_pickaxe", 59, 56), 11: ("stone_pickaxe", 131, 3)}
GEAR = {"armor.head": "iron_helmet", "armor.chest": "iron_chestplate",
        "armor.legs": "iron_leggings", "armor.feet": "iron_boots", "weapon.offhand": "shield"}
BAG = dict(flint_and_steel=1, obsidian=10, cooked_beef=1, stone_axe=1, water_bucket=1,
           bucket=1, cobblestone=218, dirt=77, cobbled_deepslate=55, crafting_table=1,
           furnace=1, andesite=37, diorite=42, granite=8, gravel=8, birch_planks=2,
           feather=2, leaf_litter=1, spider_eye=1, string=2, wildflowers=4)
POLICY = dict(stair.POLICY, seconds=210)


def at(x, y, z):
    return ORIGIN[0]+x, ORIGIN[1]+y, ORIGIN[2]+z


def fixture():
    layers = Path(__file__).with_name("portal_pit_terrain.txt").read_text().strip().split("\n\n")
    check(len(layers) == 12, "Bad layer count")
    cells = {}
    for y, layer in enumerate(layers, -6):
        rows = layer.splitlines()
        check(len(rows) == 21 and all(len(row) == 21 for row in rows), "Bad slice size")
        for z, row in enumerate(rows, -10):
            for x, char in enumerate(row, -10):
                if char != ".":
                    cells[at(x, y, z)] = LEGEND[char]
    check(len(cells) == 4117, "Incomplete terrain")
    return cells


def boxes(cells):
    # Partition solid cells into disjoint cuboids to keep command count
    # bounded. Load supports before gravity blocks, then litter and leaves.
    remaining = dict(cells)
    def order(p):
        name = cells[p]
        return (name.endswith("_leaves") or name == "leaf_litter", name == "gravel", p[1], p[2], p[0])
    for point in sorted(cells, key=order):
        if point not in remaining:
            continue
        name = remaining[point]
        x, y, z = point
        end_x, end_y, end_z = point
        while remaining.get((end_x+1, y, z)) == name:
            end_x += 1
        xs = range(x, end_x+1)
        while all(remaining.get((i, y, end_z+1)) == name for i in xs):
            end_z += 1
        zs = range(z, end_z+1)
        while all(remaining.get((i, end_y+1, k)) == name for i in xs for k in zs):
            end_y += 1
        for i in xs:
            for j in range(y, end_y+1):
                for k in zs:
                    del remaining[i, j, k]
        yield point, (end_x, end_y, end_z), name


def observe():
    blocks = mq.ctl("blocks", *at(-10, -6, -10), *at(10, 11, 10))["blocks"]
    return {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in blocks}


def kit():
    for i, (name, maximum, left) in PICKS.items():
        slot = f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"
        spec = f"{name}[minecraft:damage={maximum-left}]"
        field.cmd(f"item replace entity @s {slot} with minecraft:{spec}")
        field.server_items(spec, 1, slots=slot)
    for slot, name in GEAR.items():
        field.cmd(f"item replace entity @s {slot} with minecraft:{name}")
        field.server_items(name, 1, slots=slot)
    for item, count in BAG.items():
        for n in range(0, count, 64):
            field.give(item, min(64, count-n))
        field.server_items(item, count)
    field.server_items("flint", 0)
    field.server_items("iron_ingot", 0)
    field.server_items("fire_charge", 0)


def setup(proc, epoch):
    field_lab.session(proc, epoch)
    field.reset()
    field.cmd("gamerule minecraft:spawn_mobs false")
    field.cmd("weather clear")
    field.cmd(f"fill {field.xyz(at(-11,-7,-11))} {field.xyz(at(11,12,11))} glass hollow")
    original_ticks = random_tick_speed()
    field.cmd("gamerule minecraft:random_tick_speed 0")
    check(random_tick_speed() == 0, "Could not freeze grass spread during setup")
    cells = fixture()
    commands = 0
    for a, b, block in boxes(cells):
        state = block + ("[persistent=true]" if block.endswith("_leaves") else "")
        field.cmd(f"fill {field.xyz(a)} {field.xyz(b)} {state}")
        commands += 1
    field.tp(*ORIGIN)
    field.ticks(10)
    field.cmd("kill @e[type=minecraft:item,distance=..18]")
    field.cmd("clear @s")
    kit()
    field.cmd("difficulty normal")
    field.cmd("effect give @s minecraft:hunger 35 59 true")
    field.until("15 hunger", field.player, lambda p: p["food"] <= 15, 35)
    field.cmd("effect clear @s")
    stair.playing_tick(proc, epoch, lambda: False)
    field_lab.session(proc, epoch)
    server_food(15)
    field.expect(at(0, -1, 0), "gravel")
    field.expect(at(0, 2, 0), "dirt")
    check(field.player()["block_pos"] == list(ORIGIN), "Wrong pit start")
    current = observe()
    missing = [(p, v, current.get(p)) for p, v in cells.items() if current.get(p) != v]
    extra = [(p, v) for p, v in current.items() if p not in cells]
    check(not missing and not extra, ("Terrain mismatch", len(missing), missing[:8], len(extra), extra[:8]))
    stacks = mq.call("game.get_state", entities=False)["inventory"]
    check(len({v["slot"] for v in stacks if 0 <= v["slot"] < 36}) == 30, "Expected six free slots")
    field.cmd(f"gamerule minecraft:random_tick_speed {original_ticks}")
    check(random_tick_speed() == original_ticks, "Failed to restore random ticks")
    check(not mq.call("agent.campaign_status")["active"], "Active campaign")
    hint = mq.call("agent.progression", **dict(POLICY, goal="dragon", pinnedGather=True))["next"]
    emit("fixture", epoch=epoch, blockCount=len(cells), fillCount=commands, bag=BAG, picks=PICKS,
         equipment=GEAR, food=15, start=ORIGIN, policy=POLICY, hint=hint)
    check(hint.get("kind") == "build_portal", ("Wrong post-flint plan", hint))


def escaped(pos, cells):
    # Accept a natural walk, a stair or a mined exit. Require a dry supported
    # stance clear of the starting pocket and at least four blocks of air.
    x, y, z = pos
    dx, dy, dz = (v-o for v, o in zip(pos, ORIGIN))
    return (dx*dx + dz*dz + dy*dy >= 9 and abs(dx) <= 10 and abs(dz) <= 10 and -5 <= dy <= 8
            and cells.get((x, y-1, z)) in {"stone", "dirt", "grass_block", "gravel", "coal_ore",
                                           "copper_ore", "cobblestone", "cobbled_deepslate", "andesite"}
            and all(cells.get((x, y+h, z), "air") in ("air", "leaf_litter") for h in range(4)))


def verify(rows, lit, changes, events):
    start, end = rows[0], rows[-1]
    check(start["pos"] == list(ORIGIN) and start["food"] == 15 and start["obsidian"] == 10
          and start["flint_and_steel"] == 1 and not start["escaped"], "Invalid initial pocket")
    check(all(r["dim"] == stair.OVER for r in rows[:-1]) and end["dim"] == stair.NETHER
          and len(end["pos"]) == 3 and all(type(n) is int for n in end["pos"])
          and len(changes) == 1 and changes[0]["event"] == "dimension"
          and changes[0]["from"] == stair.OVER and changes[0]["to"] == stair.NETHER,
          "Missing audited Nether arrival")
    check(all(r["screen"] == "playing" and r["hp"] == 20 and r["flint_and_steel"] == 1 for r in rows)
          and all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"]
                  and a["seconds"] <= b["seconds"] and a["obsidian"] >= b["obsidian"] >= 0
                  for a, b in zip(rows, rows[1:])), "Damage, inventory gain or clock regression")
    check([e["id"] for e in events] == list(range(start["cursor"]+1, end["cursor"]+1))
          and all(e["type"] not in ("player_died", "world_left", "disconnected")
                  for e in events), "Lost native history")
    check(lit and stair.gate({tuple(p): kind for k, kind in (("frame", "obsidian"), ("portal", "nether_portal"))
                              for p in lit[k]}) and lit["tick"] < changes[0]["tick"] <= end["tick"]
          and any(r["tick"] == lit["tick"] and r["cursor"] == lit["cursor"] and r["obsidian"] == 0
                  for r in rows[1:-1]) and end["obsidian"] == 0, "No funded, lit frame before transit")
    clear = next((r for r in rows[1:-1] if r["escaped"] and r["tick"] < lit["tick"]), None)
    check(clear and clear["tick"] > start["tick"], "No observed open stance after the pit")
    return dict(escape=clear["pos"], escapeSeconds=clear["seconds"], ignitionSeconds=lit["seconds"],
                entrySeconds=end["seconds"], entryTicks=end["tick"]-start["tick"],
                strategies=sorted({r["strategy"] for r in rows if r.get("strategy")}),
                mined=[e["data"]["pos"] for e in events if e["type"] == "block_mined"],
                gate=lit, transition=changes[0], arrival=end["pos"])


def trial(proc, epoch):
    setup(proc, epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    first = stair.sample(proc, epoch, False)
    check(first is not None, "Missing starting sample")
    first.update(escaped=False, food=field.player()["food"], seconds=0)
    rows, events, changes = [first], [], []
    after, lit = first["cursor"], None
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    try:
        while time.monotonic()-began < POLICY["seconds"]-5:
            time.sleep(.1)
            row = stair.sample(proc, epoch, True)
            stair.audit(cursors, changes)
            if row is None:
                continue
            row.update(seconds=round(time.monotonic()-began, 3), escaped=False)
            rows.append(row)
            if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
                page = mq.call("agent.wait", after=after, all=True, limit=128)
                check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                      "Lost mission history")
                events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
                after = row["cursor"]
            if row["dim"] == stair.NETHER:
                break
            if not lit and (row["pos"] != rows[-2]["pos"] or row["obsidian"] == 0):
                cells = observe()
                row["escaped"] = escaped(row["pos"], cells)
                if row["escaped"] and not any(r["escaped"] for r in rows[:-1]):
                    emit("escaped", **row)
                gate = stair.gate(cells)
                if gate and row["obsidian"] == 0:
                    lit = dict(gate, tick=row["tick"], cursor=row["cursor"], seconds=row["seconds"])
                    emit("ignited", **lit)
        else:
            raise RuntimeError("No portal crossing before deadline")
        check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
        stair.audit(cursors, changes)
        return verify(rows, lit, changes, events)
    except Exception:
        emit("failure_context", last=rows[-1], changes=changes, lit=lit,
             path=[r["pos"] for r, prev in zip(rows[1:], rows) if r["pos"] != prev["pos"]][-32:])
        if lab.owns_control(proc, NAME):
            try:
                emit("diagnostic", campaign=mq.call("agent.campaign_status", timeout=2),
                     navigation=mq.call("baritone.get_status", timeout=2))
            except Exception as exc:
                emit("diagnostic", unavailable=str(exc))
        raise


def run(version):
    check(field.INSTANCE==mq.INSTANCE==NAME, "Wrong portal pit session")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing resources")
    lab.CACHE.mkdir(parents=True, exist_ok=True, mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE, prefix="pit-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp", prefix="pit-") as tmp:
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
                proof = trial(proc, epoch)
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode==0, "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, epoch=epoch, version=version, **proof)


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)
    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,interrupt)
    try:
        emit("verdict",**run(parser.parse_args().version))
    except (Exception,KeyboardInterrupt) as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
