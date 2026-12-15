"""Destructive survival workshop checks for disposable solo FleetLab worlds.

MQ_INSTANCE=mineagent-lab-2 python3 -B tools/qa/workshop_terrain.py slope forest
Uses field's guard, arena reset, inventory wipe and teardown for every case.
"""
import field
from field import X, Y, Z, check, cmd, expect, finish, guard, inventory, server_items, start, supply, ticks, xyz
from mq import ctl


def terrain():
    blocks = ctl("blocks", X-5, Y-1, Z-5, X+5, Y+4, Z+5)["blocks"]
    return sorted(blocks)


def craft(log, site):
    guard()
    ticks()
    expect(site, "air")
    before = terrain()
    supply(oak_planks=8, crafting_table=1, iron_axe=1)
    result = finish(log, start(log, field.CRAFT, {"item": "chest"}))
    check(result.get("cleanupComplete") and result.get("ownedStations") == [], result)
    check(result.get("cleanup", {}).get("placedByHelper") is True, result)
    check(result["cleanup"]["position"] == ", ".join(map(str, site)), result)
    check(guard()["screen"] == "playing", "menu left open")
    want = dict(chest=1, crafting_table=1, iron_axe=1)
    log["inventory"] = inventory(want)
    for item, count in want.items():
        server_items(item, count)
    expect(site, "air")
    check(terrain() == before, "terrain changed or station left behind")


def slope(log):
    # A tight uphill step. Only the block above the dirt has a clear approach.
    guard()
    for dx, dz in [(-1, 0), (0, -1), (0, 1)]:
        cmd(f"fill {X+dx} {Y} {Z+dz} {X+dx} {Y+2} {Z+dz} stone")
        expect((X+dx, Y+1, Z+dz), "stone")
    step = (X+1, Y, Z)
    cmd(f"setblock {xyz(step)} dirt")
    expect(step, "dirt")
    craft(log, (X+1, Y+1, Z))


def forest(log):
    # Empty floor cells under low branches compete with an open patch.
    guard()
    for dx, dz in [(-1, 0), (0, -1), (0, 1)]:
        branch = (X+dx, Y+1, Z+dz)
        cmd(f"setblock {xyz(branch)} oak_leaves[persistent=true]")
        expect(branch, "oak_leaves")
    cmd(f"fill {X+2} {Y} {Z} {X+2} {Y+3} {Z} oak_log")
    expect((X+2, Y, Z), "oak_log")
    craft(log, (X+1, Y, Z))


if __name__ == "__main__":
    field.CASES = dict(slope=slope, forest=forest)
    raise SystemExit(field.main())
