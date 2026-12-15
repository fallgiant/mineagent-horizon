"""Hit the player once during an actual iron campaign on a temporary FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/furnace_defense_lab.py VERSION

The fixture uses server-side generic damage. It measures the menu interruption
and quiet period, not combat against a live mob. Requires a successful exit.
"""
import argparse
import json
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
import mq


def loaded(state, menu):
    job = state["job"] or {}
    if not (state["screen"] and menu["menuType"] == "minecraft:furnace"
            and job.get("tool") == "furnace.smelt" and job.get("state") == "running"
            and job.get("id") and menu["carried"]["empty"] is True):
        return False
    slot = menu["slots"][0]
    return slot["slot"] == 0 and slot.get("item") == "minecraft:raw_iron" and slot["count"] == 1


def verify(before, job, samples):
    check(loaded(before["game"], before["menu"]) and before["game"]["health"] == 20
          and before["lit"] is True and before["host"] == "container",
          "Missing loaded, burning furnace")
    check(before["hit"]["ok"] is True
          and before["hit"]["chat"][-1:] == ["Applied 6.0 damage to CourseQA2"],
          "Missing server confirmation of fixture damage")
    result = job["result"]
    check(job["id"] == before["game"]["job"]["id"] and job["tool"] == "furnace.smelt"
          and job["state"] == "failed" and result["failure"] == "workshop_interrupted_by_damage"
          and result["closedScreen"] is True and result["cleanupComplete"] is False
          and type(result["closeAttempts"]) is int and 1 <= result["closeAttempts"] <= 3,
          ("Interrupted job did not verify closure", job))
    previous = before["tick"]
    closed = None
    minimum = 20
    for row in samples:
        check(0 < row["tick"] - previous <= 16 and row["dead"] is False
              and row["active"] is True and row["respawns"] == 0
              and 0 < row["hp"] <= 20 and row["host"] != "dead", ("Invalid sample", row))
        previous = row["tick"]
        minimum = min(minimum, row["hp"])
        if closed is None and row["host"] == "playing" and row["screen"] is None and row["job"] is None:
            check(minimum <= 16 and previous - before["tick"] <= 30, "Missing prompt, damage-linked close")
            closed = previous
        if closed is not None:
            check(row["host"] == "playing" and row["screen"] is None and row["job"] is None,
                  ("Reopened during cooldown", row))
    check(closed is not None and previous - closed >= 60, "Missing uninterrupted survival interval")
    return dict(job=job["id"], minHealth=minimum, closeTicks=closed-before["tick"],
                survivedTicks=previous-closed, closeAttempts=result["closeAttempts"])


def trial(proc, epoch, cancelled):
    def guard():
        check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
        state = field.guard()
        check(mq.call("mineagent.bridge_status")["epoch"] == epoch
              and state["gamemode"] == "survival", "Changed bridge or game mode")
        return state

    field_lab.session(proc, epoch)
    field.reset()
    field.supply(raw_iron=1, coal=1, diamond_pickaxe=1, furnace=1)
    guard()
    campaign = mq.call("agent.campaign_start", goal="iron", count=1, seconds=60,
                       freshWorld=True, autoRespawn=False, allowPlace=True, allowBreak=True)
    check(campaign.get("active") is True, campaign)
    x, y, z = field.X, field.Y, field.Z
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        check(not cancelled(), "Interrupted during setup")
        state = mq.call("game.get_state", entities=False)
        if state["screen"] and loaded(state, mq.call("inventory.get")):
            blocks = mq.ctl("blocks", x-6, y, z-6, x+6, y+4, z+6)["blocks"]
            furnaces = [b[:3] for b in blocks if b[3].split("[")[0] == "minecraft:furnace"]
            if len(furnaces) == 1:
                pos = field.xyz(furnaces[0])
                lit = f"execute if block {pos} furnace[lit=true]"
                if field.cmd(lit).get("chat", [])[-1:] == ["Test passed"]:
                    break
        time.sleep(.1)
    else:
        raise RuntimeError(("No burning furnace with open input slot", state))
    guard()
    game = mq.call("game.get_state", entities=False)
    menu = mq.call("inventory.get")
    host = mq.ctl("state")
    before = dict(game=game, menu=menu,
                  tick=host["ticks"], host=host["screen"], lit=True)
    check(loaded(before["game"], before["menu"]) and before["game"]["job"]["id"] == state["job"]["id"]
          and host["screen"] == "container" and before["game"]["health"] == 20,
          "Missed interruption window")
    # Require real server-side fuel and input at the instant of the hit.
    reply = field.cmd(f"{lit} if items block {pos} container.0 minecraft:raw_iron run damage @s 6 minecraft:generic")
    before["hit"] = reply
    print(json.dumps(dict(event="hit", tick=before["tick"], furnace=pos, menu=menu["menuType"],
                          host=host["screen"], input=menu["slots"][0], hp=game["health"],
                          job=state["job"]["id"], response=reply)), flush=True)
    samples = []
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        check(not cancelled(), "Interrupted during observation")
        host = mq.ctl("state")
        game = mq.call("game.get_state", entities=False)
        status = mq.call("agent.campaign_status")
        row = dict(tick=host["ticks"], host=host["screen"], screen=game["screen"], hp=game["health"],
                   dead=game["dead"], active=status["active"], respawns=status["respawns"], job=game["job"])
        print(json.dumps(dict(event="sample", **row)), flush=True)
        samples.append(row)
        if row["tick"] - before["tick"] >= 90:
            break
        time.sleep(.12)
    guard()
    job = mq.call("agent.job_get", id=before["game"]["job"]["id"])
    return verify(before, job, samples)


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="defense-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="defense-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            check(not cancelled(), "Interrupted")
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, cancelled)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, cancelled)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="furnace defense complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(event="verdict", passed=True, fixtureDamage=True, instance=NAME, epoch=epoch, **proof)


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
        print(json.dumps(run(parser.parse_args().version, lambda: interrupted)), flush=True)
    except Exception as exc:
        print(json.dumps(dict(event="verdict", passed=False, reason=str(exc))), flush=True)
        sys.exit(1)
