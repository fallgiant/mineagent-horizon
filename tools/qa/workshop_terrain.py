"""Destructive survival workshop checks for disposable solo FleetLab worlds.

MQ_INSTANCE=mineagent-lab-2 python3 -B tools/qa/workshop_terrain.py slope forest full_hotbar
Uses field's guard, arena reset, inventory wipe and teardown for every case.
"""
import field
from field import X, Y, Z, check, cmd, expect, finish, guard, inventory, server_items, start, supply, ticks, xyz
from mq import call, ctl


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


def full_hotbar(log):
    """Reproduce the credits run's two inventory swaps around a private smelt."""
    guard()
    before = terrain()
    hotbar = dict(crafting_table=1, leaf_litter=5, dirt=33, pink_wool=1, iron_ingot=1,
                  cobblestone=64, wooden_pickaxe=1, stone_pickaxe=1, cooked_mutton=2)
    main = dict(raw_iron=2, diorite=7, furnace=1, cobblestone=23, coal=1)
    for area, contents in [("hotbar", hotbar), ("inventory", main)]:
        for index, (item, count) in enumerate(contents.items()):
            slot = f"{area}.{index}"
            cmd(f"item replace entity @s {slot} with minecraft:{item} {count}")
            server_items(item, count, slots=slot)
    initial = {**hotbar, **main, "cobblestone": 87}
    inventory(initial)
    call("inventory.select", slot=7)
    field.until("selected stone pick", lambda: ctl("inventory")["held"],
                lambda held: held and held["item"] == "minecraft:stone_pickaxe")
    args = dict(field.IRON, privateFurnace=True, cleanupAfter=True, fuel="coal")
    jid = start(log, field.SMELT, args)
    blocks = field.until("full-hotbar furnace placement",
                         lambda: ctl("blocks", X-6, Y, Z-6, X+6, Y+4, Z+6)["blocks"],
                         lambda cells: len(cells) == 1 and cells[0][3].split("[")[0] == "minecraft:furnace", 15)
    site = log["private"] = blocks[0][:3]
    expect(site, "furnace")
    # Prove staging displaced the pick into main inventory. A test with
    # the furnace already in hand would miss the adapter's deferred click.
    server_items("stone_pickaxe", 1, slots="inventory.2")
    result = finish(log, jid, timeout=50)
    check(result.get("phase") == "cleaned" and result.get("placedByHelper") is True
          and result.get("collectedOutput") == 2 and result.get("ownedStations") == [], result)
    expect(site, "air")
    want = dict(initial, iron_ingot=3)
    del want["raw_iron"], want["coal"]
    field.verify(log, want)
    server_items("stone_pickaxe", 1, slots="hotbar.7")
    pick = log["recoveryPick"] = ctl("inventory")["hotbar"][7]
    check(pick.get("item") == "minecraft:stone_pickaxe" and pick.get("damage") == 1, pick)
    check(terrain() == before, "terrain changed or station left behind")


if __name__ == "__main__":
    field.CASES = dict(slope=slope, forest=forest, full_hotbar=full_hotbar)
    raise SystemExit(field.main())
