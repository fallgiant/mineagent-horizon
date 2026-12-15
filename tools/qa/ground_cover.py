"""Verify that an intercepted stair dig never removes the supporting tread."""
import time
import field
from field import X, Y, Z, call, check, expect, guard, player, supply, ticks
from navigation import fill
from scenarios import tp


def stair(log):
    cover = log["scenario"]
    guard()
    tp(X+7, Y, Z)
    ticks()
    try:
        # Only the grass block is excavatable. The adjacent air at foot height
        # contains a selectable plant, as on the forest spawn regression.
        fill((-1, 0, -1), (2, 5, 1), "bedrock")
        fill((0, 3, 0), (1, 4, 0), "air")
        fill((1, 2, 0), (1, 2, 0), "grass_block")
        fill((1, 3, 0), (1, 3, 0), cover)
        supply(iron_shovel=1)
        tp(X, Y+3, Z)
        ticks(8)
        expect((X+1, Y+3, Z), cover.split("[")[0])
        target = [X+1, Y+2, Z]
        result = call("baritone.goto", x=target[0], y=target[1], z=target[2],
                      allowBreak=True, allowPlace=False, allowParkour=False, maxFall=1)
        check(result.get("started"), result)
        start = time.monotonic()
        while time.monotonic()-start < 10:
            state = player()
            check(state["health"] == 20 and state["block_pos"][1] >= Y+2, state)
            if state["block_pos"] == target and state["on_ground"]:
                break
            time.sleep(.1)
        log.update(elapsed=round(time.monotonic()-start, 3), end=state["block_pos"],
                   nav=call("baritone.get_status"))
        check(state["block_pos"] == target and state["on_ground"], "failed to descend")
        for pos in [(X, Y+2, Z), (X+1, Y+1, Z)]:
            expect(pos, "bedrock")
        for y in [Y+2, Y+3]:
            expect((X+1, y, Z), "air")
    finally:
        guard()
        call("agent.stop", reason="stair teardown")
        tp(X+7, Y, Z)
        ticks()
        fill((-1, 0, -1), (2, 5, 1), "air")


if __name__ == "__main__":
    field.CASES = {cover: stair for cover in
                   ("leaf_litter[segment_amount=4]", "wildflowers[flower_amount=4]", "short_grass", "fern")}
    raise SystemExit(field.main())
