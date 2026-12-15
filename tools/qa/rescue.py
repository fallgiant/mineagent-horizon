"""Destructive solo FleetLab checks. Run with python3 -B tools/qa/rescue.py [fall20 fall30 slime lava]."""
import argparse
import json
import re
import time

from field import X, Y, Z, check, cleanup, cmd, expect, guard, player, reset, server_items, supply, ticks, until
from mq import call, ctl
from scenarios import tp


def rule(name):
    reply = cmd(f"gamerule minecraft:{name}")
    values = re.findall(r"\b(true|false)\b", " ".join(reply.get("chat", [])), re.I)
    check(len(values) == 1, reply)
    return values[0].lower()


def prepare():
    state = guard()
    if state["screen"] in ("dead", "death"):
        ctl("respawn")
        until("respawn", guard, lambda s: s["screen"] == "playing")
    reset()
    cmd("difficulty normal")
    cmd("effect clear @s")
    for slot in ("armor.head", "armor.chest", "armor.legs", "armor.feet", "weapon.offhand"):
        cmd(f"item replace entity @s {slot} with minecraft:air")
        server_items("*", 0, slots=slot)
    ticks()
    check(player()["health"] == 20, player())
    check(call("agent.survival_status")["enabled"], "Reflexes disabled")


def run(case, log):
    lava = case == "lava"
    slime = case == "slime"
    item = "slime_block" if slime else "water_bucket"
    supply(**{item: 1})
    server_items(item, 1)
    before = call("mineagent.bridge_status")["adapter"]["useClicks"]
    if lava:
        # A contained pool with a solid bottom, not a waterfall through the arena.
        cmd(f"fill {X+1} {Y-2} {Z-1} {X+3} {Y-2} {Z+1} stone")
        cmd(f"fill {X+1} {Y-1} {Z-1} {X+3} {Y-1} {Z+1} lava")
        expect((X+2, Y-1, Z), "lava")
        tp(X+2, Y-1, Z)
    else:
        height = 30 if case == "fall30" else 20
        # Open the roof built by field.reset and clear the entire drop column.
        cmd(f"fill {X-1} {Y} {Z-1} {X+1} {Y+height+2} {Z+1} air")
        expect((X, Y+9, Z), "air")
        expect((X, Y, Z), "air")
        tp(X, Y+height, Z)

    log.update(minHealth=20, entered=False, source=False)
    end = time.monotonic() + 15
    while time.monotonic() < end:
        state = ctl("state")
        p = state["player"]
        x, y, z = p["position"]
        log.update(minHealth=min(log["minHealth"], p["health"]), position=p["position"])
        check(p["health"] > 0 and state["screen"] not in ("dead", "death"), "died")
        if lava:
            status = call("agent.survival_status")
            log["entered"] |= status["inLava"] or status["hazard"] == "lava"
            if (log["entered"] and p["on_ground"] and y >= Y and not status["inLava"]
                    and not status["onFire"] and status["hazard"] is None):
                break
        else:
            log["entered"] |= not p["on_ground"] and y > Y + height / 2
            if not slime and y < Y+6 and not log["source"]:
                result = cmd(f"execute if block {X} {Y} {Z} minecraft:water[level=0]")
                log["source"] = result.get("chat", [])[-1:] == ["Test passed"]
            if log["entered"] and p["on_ground"] and abs(y - Y - int(slime)) < 0.05:
                if slime:
                    # Two contacts four ticks apart can be separate bounces.
                    for _ in range(5):
                        ticks(1)
                        landing = player()
                        check(landing["health"] == 20, "fall damage")
                        if (not landing["on_ground"] or abs(landing["position"][1] - Y - 1) >= 0.05
                                or landing["velocity"][1] > 0):
                            break
                    else:
                        break
                elif log["source"]:
                    # Wait for server-confirmed pickup within the same deadline.
                    result = cmd(f"execute if block {X} {Y} {Z} minecraft:air")
                    if result.get("chat", [])[-1:] == ["Test passed"]:
                        break
        time.sleep(0.025)
    else:
        raise RuntimeError("Missing entry, server source, pickup or stable landing")
    ticks(16)
    guard()
    p = player()
    log.update(health=p["health"], position=p["position"])
    status = call("agent.survival_status")
    check(not status["inLava"] and not status["onFire"] and status["hazard"] is None, status)
    check(p["on_ground"] and p["health"] > 0, p)
    if lava:
        x, y, z = p["block_pos"]
        check(y == Y and not (X+1 <= x <= X+3 and Z-1 <= z <= Z+1), p)
        expect((x, y-1, z), "smooth_stone")
        # Confirm the bucket at the original deadline. Flowing water can
        # outlast source retrieval. Require the same bank to drain and the
        # player to remain there safely through an additional 24 ticks.
        server_items("water_bucket", 1)
        server_items("bucket", 0)
        ticks(24)
        guard()
        settled = player()
        log["settledHealth"] = settled["health"]
        check(settled["block_pos"] == [x, y, z] and settled["on_ground"]
              and settled["health"] >= p["health"], settled)
        status = call("agent.survival_status")
        check(not status["inLava"] and not status["onFire"] and status["hazard"] is None, status)
        expect((x, y, z), "air")
    else:
        check(log["minHealth"] == p["health"] == 20, "fall damage")
        expect((X, Y, Z), "slime_block" if slime else "air")
    server_items(item, 0 if slime else 1)
    server_items("bucket", 0)
    adapter = call("mineagent.bridge_status")["adapter"]
    log["clicks"] = adapter["useClicks"] - before
    check(log["clicks"] >= (1 if slime else 2), "missing placement or pickup")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cases = ["fall20", "fall30", "slime", "lava"]
    parser.add_argument("cases", nargs="*")
    names = parser.parse_args().cases or cases
    if not set(names) <= set(cases):
        parser.error(f"Choose from {cases}")
    guard()
    saved = {key: rule(key) for key in ("natural_health_regeneration", "fall_damage", "fire_damage")}
    failed = False
    try:
        for key in saved:
            value = "false" if key == "natural_health_regeneration" else "true"
            cmd(f"gamerule minecraft:{key} {value}")
            check(rule(key) == value, key)
        for name in names:
            log = {"case": name}
            try:
                prepare()
                run(name, log)
                log["passed"] = True
            except Exception as exc:
                failed = True
                log.update(passed=False, error=str(exc))
            finally:
                state = guard()
                log["adapter"] = call("mineagent.bridge_status").get("adapter")
                print(json.dumps(log), flush=True)
                if state["screen"] in ("dead", "death"):
                    ctl("respawn")
                    until("respawn", guard, lambda s: s["screen"] == "playing")
                if "minHealth" in log:
                    if name == "lava":
                        cmd(f"fill {X+1} {Y-1} {Z-1} {X+3} {Y-1} {Z+1} smooth_stone")
                        cmd(f"fill {X+1} {Y-2} {Z-1} {X+3} {Y-2} {Z+1} air")
                    else:
                        cmd(f"setblock {X} {Y} {Z} air")
                        cmd(f"fill {X-1} {Y+9} {Z-1} {X+1} {Y+9} {Z+1} glass")
                    cmd(f"fill {X-8} {Y} {Z-8} {X+8} {Y} {Z+8} air replace water")
                cleanup()
    finally:
        guard()
        for key, value in saved.items():
            cmd(f"gamerule minecraft:{key} {value}")
            check(rule(key) == value, key)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
