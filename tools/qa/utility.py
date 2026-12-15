"""Destructive live utility tests for disposable, solo FleetLab worlds only.

MQ_INSTANCE=mineagent-lab-2 python3 -B tools/qa/utility.py hotbar placement
Use --list for names. The field harness resets the arena and clears inventory.
"""
import field
from field import SITE, X, Y, Z, check, cmd, expect, guard, inventory, server_items, station, ticks, until, xyz
from mq import call, ctl

TARGET = dict(zip("xyz", SITE))
CHEST = f"block {xyz(SITE)}"


def action(log, tool, *, error=None, **args):
    # Never replay a click on timeout. The brain owns any preparation retries.
    guard()
    reply = call(tool, **args)
    log.setdefault("actions", []).append(dict(tool=tool, args=args, reply=reply))
    check(reply.get("error") == error, (tool, reply, error))
    if not error:
        check("stage" in reply, reply)
        ticks(5)
    return reply


def put(owner, slot, item, count):
    cmd(f"item replace {owner} {slot} with minecraft:{item} {count}")
    server_items(item, count, owner, slot)


def menu():
    return call("inventory.get")


def selected(slot):
    until("selected hotbar", menu, lambda m: m.get("selectedHotbarSlot") == slot)


def hotbar(log):
    put("entity @s", "hotbar.7", "apple", 2)
    put("entity @s", "inventory.0", "stone", 3)
    inventory(dict(apple=2, stone=3))
    action(log, "inventory.select_hotbar", slot=1)
    selected(1)
    for _ in range(2):  # A second ensure must not swap the old stack back.
        action(log, "inventory.ensure_hotbar", item="stone", preferredSlot=7)
        selected(7)
        inventory(dict(apple=2, stone=3))
        server_items("stone", 3, slots="hotbar.7")
        server_items("apple", 2, slots="inventory.0")


def open_chest(log):
    action(log, "world.use_block", **TARGET, face="west")
    until("single chest", menu, lambda m: m.get("slotCount") == 63)


def close_chest(log):
    action(log, "inventory.close")
    until("menu closed", lambda: ctl("state"), lambda s: s.get("screen") == "playing")


def transfer(log):
    station("chest")
    put(CHEST, "container.0", "gold_ingot", 3)
    put(CHEST, "container.1", "gold_ingot", 5)
    put(CHEST, "container.2", "stick", 2)
    open_chest(log)
    for direction, taken in (("to_player", 3), ("to_container", 0)):
        r = action(log, "inventory.transfer", direction=direction, item="gold_ingot", maxStacks=1)
        check(r.get("stacksRequested") == 1, r)
        close_chest(log)
        inventory(dict(gold_ingot=taken) if taken else {})
        server_items("gold_ingot", 8-taken, CHEST)
        server_items("stick", 2, CHEST, "container.2")
        if taken:
            server_items("gold_ingot", 5, CHEST, "container.1")
            open_chest(log)


def clicks(log):
    station("chest")
    put(CHEST, "container.0", "brick", 4)
    open_chest(log)
    for slot, button, remaining in ((0, 0, 4), (1, 1, 3), (0, 0, 0)):
        action(log, "inventory.click", slot=slot, action="PICKUP", button=button)
        cursor = menu()["carried"]
        check(cursor["empty"] == (remaining == 0) and cursor.get("count", 0) == remaining, cursor)
        if remaining:
            action(log, "inventory.transfer", direction="to_player", error="cursor_occupied")
    close_chest(log)
    server_items("brick", 3, CHEST, "container.0")
    server_items("brick", 1, CHEST, "container.1")
    inventory({})


def placement(log):
    put("entity @s", "inventory.0", "cobblestone", 3)
    inventory(dict(cobblestone=3))
    tool = "world.place_block"
    options = dict(item="cobblestone", preferredSlot=6)
    action(log, tool, **options, x=X, y=Y, z=Z, error="target_obstructed")
    action(log, tool, **options, x=X+7, y=Y, z=Z, error="out_of_reach")
    action(log, tool, **options, x=X+2, y=Y+2, z=Z, error="no_support")
    action(log, tool, **options, **TARGET)
    inventory(dict(cobblestone=2))
    expect(SITE, "cobblestone")
    action(log, tool, **options, **TARGET, error="target_occupied")
    ticks()
    server_items("cobblestone", 2, slots="hotbar.6")
    expect((X+2, Y-1, Z), "smooth_stone")
    expect((X+2, Y+1, Z), "air")


def discards(log):
    put("entity @s", "inventory.0", "dirt", 2)
    put("entity @s", "hotbar.0", "dirt", 5)
    put("entity @s", "hotbar.1", "stone", 1)
    inventory(dict(dirt=7, stone=1))
    action(log, "inventory.select_hotbar", slot=0)
    selected(0)
    action(log, "inventory.drop_selected", item="stone", error="item_mismatch")
    action(log, "inventory.throw_away", item="dirt", count=8, error="insufficient_items")
    action(log, "inventory.throw_away", item="dirt", count=1, guardTicks=10, error="unsupported_guard")
    inventory(dict(dirt=7, stone=1))
    # Face into the empty arena to avoid picking the dropped stacks back up.
    cmd("tp @s ~ ~ ~ -90 0")
    ticks()
    action(log, "inventory.throw_away", item="dirt", count=4)
    inventory(dict(dirt=3, stone=1))
    server_items("dirt", 3, slots="hotbar.0")
    for whole, left in ((False, 2), (True, 0)):
        action(log, "inventory.drop_selected", item="dirt", entireStack=whole)
        inventory(dict(dirt=left, stone=1) if left else dict(stone=1))
        server_items("dirt", left)
    server_items("stone", 1, slots="hotbar.1")


def invalid_inputs(log):
    put("entity @s", "hotbar.0", "apple", 1)
    inventory(dict(apple=1))
    for tool, args in (
        ("inventory.select_hotbar", dict(slot=9)),
        ("inventory.select_hotbar", dict(slot=0.5)),
        ("inventory.ensure_hotbar", dict(item="apple", preferredSlot=-1)),
        ("inventory.click", dict(slot=-999, action="PICKUP")),
        ("inventory.click", dict(slot=36, action="PICKUP", button=2)),
        ("inventory.throw_away", dict(item="apple", count=0)),
        ("inventory.transfer", dict(direction="to_player", maxStacks=129)),
        ("world.use_block", dict(x=X, y=Y-1, z=Z, hand="off")),
    ):
        action(log, tool, **args, error="invalid_arguments")
    action(log, "inventory.transfer", direction="to_player", error="no_container")
    action(log, "world.use_block", **TARGET, error="empty_target")
    inventory(dict(apple=1))
    server_items("apple", 1, slots="hotbar.0")
    check(guard()["screen"] == "playing", "invalid request opened a menu")
    expect(SITE, "air")


if __name__ == "__main__":
    field.CASES = {fn.__name__: fn for fn in (hotbar, transfer, clicks, placement, discards, invalid_inputs)}
    raise SystemExit(field.main())
