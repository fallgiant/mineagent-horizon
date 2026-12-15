"""Destructive native regression tests for an already running, disposable local FleetLab.

MQ_INSTANCE=mineagent-lab-2 python3 -B tools/qa/field.py craft smelt
Use --list for names or omit names for all. Emits JSON Lines and returns nonzero
on failure. Replaces the arena, clears inventory/effects and resets difficulty.
"""
import argparse
import json
import time
from uuid import uuid4

from mq import INSTANCE, call, ctl, wait_until
from scenarios import X, Y, Z, cmd, give, tp, wait_job

LABS = {"mineagent-qa", *(f"mineagent-lab-{i}" for i in range(2, 6))}
SITE = X + 2, Y, Z
CRAFT = "crafting.craft"
SMELT = "furnace.smelt"
IRON = dict(input="raw_iron", output="iron_ingot", count=2)
PICK = {"diamond_pickaxe": 1}
CASES = {}


def case(fn):
    CASES[fn.__name__] = fn
    return fn


def check(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def guard():
    check(INSTANCE in LABS, f"Refusing instance {INSTANCE}")
    state = ctl("state")
    server = ctl("status")["server"]
    bridge = call("mineagent.bridge_status")
    check(state["world"] == "FleetLab" and state["dimension"] == "minecraft:overworld"
          and server["address"] == "local" and server["players"] == [server["name"]]
          and bridge["instance"] == INSTANCE and bridge["inWorld"] is True,
          "Expected a solo local FleetLab overworld and matching native bridge")
    return state


def player():
    return ctl("state")["player"]


def until(label, read, accept, seconds=6):
    last = None

    def ready():
        nonlocal last
        last = read()
        return accept(last)

    check(wait_until(ready, timeout=seconds, step=0.15), (label, last))
    return last


def ticks(n=5):
    reply = ctl("wait", n)
    check(isinstance(reply, dict) and not reply.get("error") and reply.get("ok", True), reply)


def xyz(pos):
    return " ".join(map(str, pos))


def expect(pos, name):
    # Ask the integrated server, independent of both the mod and client block cache.
    reply = cmd(f"execute if block {xyz(pos)} minecraft:{name}")
    check(reply.get("chat", [])[-1:] == ["Test passed"], (pos, name, reply))


def server_items(item, count, owner="entity @s", slots="container.*"):
    predicate = "*" if item == "*" else f"minecraft:{item}"
    condition = "if" if count else "unless"
    reply = cmd(f"execute {condition} items {owner} {slots} {predicate}")
    message = f"Test passed. Count: {count}" if count else "Test passed"
    check(reply.get("chat", [])[-1:] == [message], (item, count, reply))


def reset():
    check(guard()["screen"] == "playing", "Enter the world with menus closed")
    call("agent.stop", reason="field reset")
    ctl("release")
    cmd("difficulty peaceful")
    cmd("time set 6000")
    cmd("gamemode survival @s")
    cmd("effect clear @s")
    cmd("effect give @s minecraft:instant_health 1 10 true")
    cmd("effect give @s minecraft:saturation 1 20 true")
    cmd(f"fill {X-9} {Y-1} {Z-9} {X+9} {Y+9} {Z+9} glass hollow")
    cmd(f"fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} smooth_stone")
    tp(X, Y, Z)
    ticks()
    cmd("kill @e[type=minecraft:item,distance=..18]")
    cmd("clear @s")
    ticks(22)
    check(player()["block_pos"] == [X, Y, Z], player())
    expect((X, Y-1, Z), "smooth_stone")
    inventory({})


def cleanup():
    state = guard()
    call("agent.stop", reason="field teardown")
    if state["screen"] != "playing":
        ctl("close")
    ctl("release")
    tp(X, Y, Z)
    cmd("effect clear @s")
    cmd("difficulty peaceful")


def counts():
    return {k.removeprefix("minecraft:"): v for k, v in ctl("inventory")["counts"].items()}


def inventory(want):
    until(f"expected inventory {want}", counts, lambda actual: actual == want)
    ticks()
    actual = counts()
    check(actual == want and ctl("inventory")["carried"] is None, (want, actual))
    return actual


def supply(**items):
    for name, n in items.items():
        give(name, n)
    inventory(items)


def start(log, tool, args, request=None):
    guard()
    result = call("agent.job_start", tool=tool, requestId=request or uuid4().hex, arguments=args)
    log.setdefault("starts", []).append(result)
    check(result.get("id"), result)
    return result["id"]


def finish(log, jid, expected="completed", timeout=85):
    job = wait_job(jid, timeout)
    log.setdefault("jobs", []).append(job)
    check(job.get("id") == jid and job.get("state") == expected, job)
    guard()
    return job.get("result")


def station(name):
    cmd(f"setblock {xyz(SITE)} {name}")
    ticks()
    expect(SITE, name)


def verify(log, want, borrowed=None):
    log["inventory"] = inventory(want)
    check(ctl("state")["screen"] == "playing", "station menu left open")
    blocks = ctl("blocks", X-6, Y, Z-6, X+6, Y+4, Z+6)["blocks"]
    for b in blocks:
        b[3] = b[3].split("[", 1)[0]
    check(blocks == ([list(SITE) + ["minecraft:" + borrowed]] if borrowed else []), blocks)
    for item, count in want.items():
        server_items(item, count)
    if borrowed:
        expect(SITE, borrowed)


@case
def craft(log):
    """Queue dependent recipes, merge with existing output and replay safely."""
    supply(oak_log=2, stick=3)
    args = {"items": [{"item": "oak_planks", "count": 8}, {"item": "stick", "count": 8}]}
    request = uuid4().hex
    jid = start(log, CRAFT, args, request)
    finish(log, jid)
    check(start(log, CRAFT, args, request) == jid, "replay started a new job")
    verify(log, dict(oak_planks=4, stick=11))


@case
def craft_table(log):
    supply(oak_planks=8, crafting_table=1, iron_axe=1)
    finish(log, start(log, CRAFT, {"item": "chest"}))
    verify(log, dict(chest=1, crafting_table=1, iron_axe=1))


@case
def craft_borrow(log):
    station("crafting_table")
    supply(wheat=6)
    finish(log, start(log, CRAFT, dict(item="bread", count=2)))
    verify(log, dict(bread=2), "crafting_table")


@case
def craft_short(log):
    station("crafting_table")
    supply(wheat=2)
    result = finish(log, start(log, CRAFT, {"item": "bread"}), "failed")
    check("missing_ingredients" in result["failure"], result)
    verify(log, dict(wheat=2), "crafting_table")
    give("wheat")
    inventory(dict(wheat=3))
    finish(log, start(log, CRAFT, {"item": "bread"}))
    verify(log, dict(bread=1), "crafting_table")


@case
def smelt(log):
    """Force a private placement despite a nearby furnace. Check surplus fuel recovery."""
    station("furnace")
    supply(**PICK, raw_iron=2, coal=2, iron_ingot=3, furnace=1)
    jid = start(log, SMELT, dict(IRON, privateFurnace=True, fuel="coal"))
    blocks = until("private furnace placement",
                   lambda: ctl("blocks", X-6, Y, Z-6, X+6, Y+4, Z+6)["blocks"],
                   lambda cells: len(cells) == 2, 20)
    private = next(b[:3] for b in blocks if tuple(b[:3]) != SITE)
    expect(private, "furnace")
    log["private"] = private
    finish(log, jid)
    expect(private, "air")
    verify(log, dict(PICK, furnace=1, coal=1, iron_ingot=5), "furnace")
    empty_furnace()


def empty_furnace():
    server_items("*", 0, f"block {xyz(SITE)}")


@case
def smelt_food(log):
    """Cook one meal with automatic fuel, then eat the exact output."""
    station("furnace")
    supply(beef=1, coal=1, oak_planks=1)
    args = dict(input="beef", output="cooked_beef", count=1)
    finish(log, start(log, SMELT, args))
    verify(log, dict(cooked_beef=1, coal=1), "furnace")
    empty_furnace()
    hungry(log)
    log["eat"] = call("player.eat")
    log["after"] = until("meal consumed", lambda: player()["food"], lambda n: n > log["before"])
    inventory(dict(coal=1))
    server_items("cooked_beef", 0)


@case
def smelt_occupied(log):
    station("furnace")
    cmd(f"item replace block {xyz(SITE)} container.0 with minecraft:raw_gold 3")
    server_items("raw_gold", 3, f"block {xyz(SITE)}", "container.0")
    supply(raw_iron=2, coal=1)
    result = finish(log, start(log, SMELT, IRON), "failed")
    check(result["failure"] == "furnace_occupied_contents_preserved", result)
    server_items("raw_gold", 3, f"block {xyz(SITE)}", "container.0")
    server_items("*", 3, f"block {xyz(SITE)}")
    verify(log, dict(raw_iron=2, coal=1), "furnace")


@case
def smelt_interrupt(log):
    """Close a loaded borrowed furnace during cooking. Require recovery without double loading."""
    station("furnace")
    supply(raw_iron=2, coal=1, stick=1)
    jid = start(log, SMELT, IRON)
    log["loaded"] = until("waiting for input and ignition", counts,
                          lambda c: c == {"stick": 1}, 20)
    until("ignition", lambda: cmd(f"execute if block {xyz(SITE)} furnace[lit=true]"),
          lambda r: r.get("chat", [])[-1:] == ["Test passed"])
    server_items("raw_iron", 2, f"block {xyz(SITE)}", "container.0")
    check(call("agent.job_get", id=jid)["state"] == "running", "missed interruption")
    guard()
    check(ctl("state")["screen"] != "playing", "furnace already closed")
    closed = ctl("close")
    check(isinstance(closed, dict) and not closed.get("error") and closed.get("ok", True), closed)
    finish(log, jid)
    verify(log, dict(iron_ingot=2, stick=1), "furnace")
    empty_furnace()


@case
def inventory_sort(log):
    items = dict(iron_chestplate=1, diamond_chestplate=1, shield=1, dirt=37, bread=6, **PICK)
    supply(**items)
    for _ in range(2):
        call("inventory.organize_survival")
        slots = until("equipment", lambda: ctl("inventory"), lambda v:
                      v["offhand"]["item"] == "minecraft:shield" and
                      any(a["part"] == "chest" and a["item"] == "minecraft:diamond_chestplate"
                          for a in v["armor"]))
        log["armor"] = slots["armor"]
        inventory(items)
    call("inventory.select", item="diamond_pickaxe")
    log["held"] = until("held pick", lambda: ctl("inventory")["held"],
                        lambda s: s and s["item"] == "minecraft:diamond_pickaxe")
    inventory(items)


def hungry(log):
    cmd("difficulty normal")
    cmd("effect give @s minecraft:hunger 12 254 true")
    until("hunger fixture", player, lambda p: p["food"] <= 14, 14)
    cmd("effect clear @s minecraft:hunger")
    ticks(6)
    log["before"] = player()["food"]
    check(0 < log["before"] <= 14, log)


@case
def hunger(log):
    hungry(log)
    log["empty"] = call("player.eat")
    check(log["empty"].get("error") == "no_food", log)
    supply(bread=2, cooked_beef=2, rotten_flesh=3)
    log["eat"] = call("player.eat")
    log["after"] = until("food restored", lambda: player()["food"], lambda n: n > log["before"])
    log["inventory"] = inventory(dict(bread=2, cooked_beef=1, rotten_flesh=3))


@case
def food_cancel(log):
    supply(bread=2)
    check(player()["food"] == 20 and call("player.eat").get("ate") is False, "full bar")
    hungry(log)
    call("player.eat")
    until("started eating", lambda: ctl("state")["using"], bool, 3)
    call("agent.stop", reason="interrupt eating")
    ticks(42)
    inventory(dict(bread=2))
    check(player()["food"] == log["before"], player())
    call("player.eat")
    log["after"] = until("retry eating", lambda: player()["food"], lambda n: n > log["before"])
    inventory(dict(bread=1))


@case
def oxygen(log):
    cmd(f"fill {X+1} {Y} -3 {X+7} {Y+7} 3 glass")
    cmd(f"fill {X+2} {Y} -2 {X+6} {Y+7} 2 water")
    expect((X+4, Y+1, 0), "water")
    tp(X+4, Y, 0)
    log["minAir"] = 300

    def surfaced(p):
        log["minAir"] = min(log["minAir"], p["air"])
        check(p["health"] == 20 and p["air"] > 0, p)
        return log["minAir"] <= 120 and p["air"] == 300 and p["position"][1] > Y+6

    log["surface"] = until("dive and full refill", player, surfaced, 30)["position"]
    tp(X, Y, Z)


@case
def mine_pickup(log):
    # Near enough to mine from spawn, too far to pick up both drops without moving.
    supply(**PICK)
    targets = [SITE, (X+5, Y, Z)]
    for pos in targets:
        cmd(f"setblock {xyz(pos)} gold_block")
        expect(pos, "gold_block")
    ticks()
    log["mine"] = call("baritone.mine", blocks=["minecraft:gold_block"], quantity=2)
    until("two drops collected", counts, lambda c: c.get("gold_block") == 2, 45)
    for x, y, z in targets:
        expect((x, y, z), "air")
        expect((x, y-1, z), "smooth_stone")
    log["inventory"] = inventory(dict(PICK, gold_block=2))
    server_items("gold_block", 2)


LOW = X+2, Y, -2
HIGH = X+6, Y, 2
AREA = {(x, Y, z) for x in range(LOW[0], HIGH[0]+1) for z in range(-2, 3)}


def remaining():
    return {tuple(b[:3]) for b in ctl("blocks", *LOW, *HIGH)["blocks"]}


def clearing(log):
    supply(**PICK)
    cmd(f"fill {xyz(LOW)} {xyz(HIGH)} stone")
    until("stone fixture", remaining, lambda cells: cells == AREA)
    args = {"from": dict(zip("xyz", LOW)), "to": dict(zip("xyz", HIGH)), "timeoutSeconds": 120}
    jid = start(log, "baritone.clear_area", args)
    left = until("partial clearance", remaining, lambda cells: 5 <= len(cells) < len(AREA), 25)
    log["partial"] = len(left)
    check(call("agent.job_get", id=jid)["state"] == "running", "missed active job")
    guard()
    return jid, args, left


def cleared(log, jid):
    result = finish(log, jid, timeout=130)
    check(result["verified"] and not remaining(), result)
    for x, y, z in sorted(AREA):
        expect((x, y, z), "air")
        expect((x, y-1, z), "smooth_stone")


@case
def rollback(log):
    jid, _, left = clearing(log)
    # Restore a confirmed break behind the miner without encasing the player.
    foot = tuple(player()["block_pos"])
    broken = AREA - left - {foot}
    if not broken:
        broken = AREA - until("second break", remaining, lambda s: len(s) < len(left)) - {foot}
    pos = min(broken)
    expect(pos, "air")
    cmd(f"setblock {xyz(pos)} stone")
    expect(pos, "stone")
    log["restored"] = pos
    cleared(log, jid)


@case
def cancel_resume(log):
    jid, args, _ = clearing(log)
    call("agent.job_cancel", id=jid)
    finish(log, jid, "cancelled", 5)
    ticks(8)
    frozen = remaining()
    ticks(30)
    check(frozen and remaining() == frozen, "mining continued after cancellation")
    log["atRest"] = len(frozen)
    cleared(log, start(log, "baritone.clear_area", args))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true")
    parser.add_argument("names", nargs="*", metavar="SCENARIO")
    options = parser.parse_args()
    if options.list:
        print(json.dumps(list(CASES)))
        return 0
    names = options.names or list(CASES)
    for name in names:
        if name not in CASES:
            parser.error(f"unknown scenario {name}, use --list")
    failed = []
    for name in names:
        log = dict(instance=INSTANCE, scenario=name)
        started = time.monotonic()
        try:
            reset()
            try:
                CASES[name](log)
            finally:
                cleanup()
        except Exception as exc:
            failed.append(name)
            log["error"] = f"{type(exc).__name__}: {exc}"
        log.update(ok="error" not in log, seconds=round(time.monotonic()-started, 2))
        print(json.dumps(log), flush=True)
    print(json.dumps(dict(instance=INSTANCE, total=len(names), failed=failed)))
    return int(bool(failed))


if __name__ == "__main__":
    raise SystemExit(main())
