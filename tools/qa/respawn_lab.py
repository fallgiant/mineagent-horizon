"""Destructive death recovery test for the disposable solo lab 4 only.

MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/respawn_lab.py --epoch EPOCH

Every death is a fixture command. No further commands, clicks, or respawns
are issued while evaluating recovery. Cleanup revives deliberately dead players.
"""
import argparse
import time

from field import check
from mq import call
from nether_field import OVER, Trial, emit


def observe(lab, expected, count):
    start = time.monotonic()
    last = None
    saw_death = False
    while time.monotonic() - start < 17:
        state = lab.guard(OVER)
        s = call("game.get_state")
        c = call("agent.campaign_status")
        key = (state["screen"], s["screen"], s["dead"], c["phase"], c["respawns"])
        if last != key:
            emit("observation", seconds=round(time.monotonic() - start, 3),
                 host=key[0], native=key[1], dead=key[2], phase=key[3], respawns=key[4],
                 hp=s["health"], block=state["player"]["block_pos"])
            last = key
        check(state["gamemode"] == "survival" and c["respawns"] <= count, key)
        dead = state["screen"] == "dead" and s["dead"] and s["health"] <= 0
        saw_death |= dead
        if expected == "revived":
            check(c["active"], key)
            if (saw_death and c["respawns"] == count and state["screen"] == "playing"
                    and not s["dead"] and s["health"] == 20 and not s["screen"]
                    and c["phase"] == "travel"):
                return
        elif not c["active"]:
            check(c["phase"] == expected and c["respawns"] == count, key)
            if dead and time.monotonic() - start > 1.6:
                return
        time.sleep(.1)
    raise RuntimeError((expected, last))


def run(lab, recovery):
    s = lab.guard(OVER)
    check(s["screen"] == "playing" and s["gamemode"] == "survival"
          and s["player"]["block_pos"] == [-31, 124, 0]
          and not call("agent.campaign_status")["active"]
          and call("game.get_state")["job"] is None, "expected idle survival lab")
    check(lab.command("gamerule immediate_respawn", OVER)[-1].endswith(" false"),
          "immediate_respawn must be off")
    try:
        stage = dict(goal="route", waypoints=[dict(x=x, y=124, z=0) for x in [-26, -31] * 3],
                     allowBreak=False, allowPlace=False)
        c = call("agent.campaign_start", stages=[stage], seconds=60, autoRespawn=recovery,
                 maxRespawns=1)
        check(c.get("active"), c)
        for expected, count in ([("revived", 1), ("respawn_limit", 1)] if recovery else [("death", 0)]):
            check(call("agent.campaign_status")["active"], "campaign ended before fixture")
            lab.command("kill @s", OVER)
            lab.playing = True
            observe(lab, expected, count)
            lab.playing = False
            emit("pass", case=expected)
    finally:
        lab.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--epoch", required=True)
    trial = Trial(parser.parse_args().epoch, False)
    run(trial, True)
    run(trial, False)
