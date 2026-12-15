"""Supplied gravel-scouting regression. No ore, flint or gravel is planted.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/valley_lab.py VERSION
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
from field import X, Y, Z, check
import field_lab
from field_lab import NAME, lab
import mq
from reserve_lab import GOAL, KIT, playing_tick

BANK = Y - 4
STRATEGY = "survey_gravel_valley"


def bank(p):
    x, y, z = p
    return y == BANK and X + 16 <= x < X + 19 and abs(z-Z) <= 2


def verify(rows):
    goal = None
    start = None
    previous = rows[0]
    check(previous["pos"] == [X, Y, Z] and previous["screen"] == "playing", "Missing ridge start")
    for row in rows:
        check(row["screen"] == "playing" or (row["screen"] == "inventory"
              and goal is None and not row["strategy"] and row["pos"] == [X, Y, Z]
              and row["tick"] - rows[0]["tick"] <= 100), "Unexpected menu during survey")
        check(row["health"] == 20 and row["wet"] is False and row["air"] == 300
              and row["broken"] == 0 and 0 <= row["tick"]-previous["tick"] <= 18
              and abs(row["pos"][0]-previous["pos"][0]) <= 6
              and 0 <= previous["pos"][1]-row["pos"][1] <= 2,
              ("Unsafe or discontinuous descent", row))
        previous = row
        if row["strategy"]:
            check(row["strategy"] == STRATEGY and row["checked"] is True and bank(row["goal"]),
                  ("Wrong survey", row))
            if goal is None:
                check(row["pos"][0] <= X + 5, "Missing strategy dispatch at ridge")
                goal, start = row["goal"], row["tick"]
            check(row["goal"] == goal and row["legs"] == 1, "Survey repeated")
    end = rows[-1]
    check(goal and end["tick"] > start and end["ground"] is True and bank(end["pos"])
          and sum((x-y)**2 for x, y in zip(goal, end["pos"])) <= 1, "Missing dry arrival")
    return dict(strategy=STRATEGY, destination=goal, arrival=end["pos"],
                elapsedTicks=end["tick"]-start, samples=len(rows))


def sample(proc, epoch, cancelled, running):
    # Record the equipment transition instead of waiting for the inventory
    # to close. The host supplies the tick and position in the same frame.
    check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
    server = mq.ctl("status", instance=NAME, timeout=5)["server"]
    bridge = mq.call("mineagent.bridge_status", instance=NAME, timeout=5)
    status = mq.call("agent.campaign_status")
    nav = mq.call("baritone.get_status")
    state = mq.call("game.get_state")
    host = mq.ctl("state", instance=NAME, timeout=5)
    check(host["world"] == lab.WORLD and host["dimension"] == server["dimension"] == lab.credits.OVERWORLD
          and server["address"] == "local" and server["players"] == ["CourseQA2"]
          and server["name"] == bridge["player"] == "CourseQA2"
          and bridge["instance"] == NAME and bridge["inWorld"] is True
          and epoch and bridge["epoch"] == epoch, "Changed valley session")
    check(host["gamemode"] == "survival" and host["screen"] in ("inventory", "playing")
          and state["health"] == host["player"]["health"] == 20, "Lost healthy survival")
    check(status["active"] is running and (not running or
          (not status["creativeSeen"] and status["respawns"] == 0)), "Unexpected campaign state")
    last = (status.get("lastResult") or {}) if running else {}
    row = dict(tick=host["ticks"], strategy=last.get("strategy"), checked=last.get("surfaceWalk"),
               goal=last.get("destination"), legs=status["lakeLegs"] if running else 0,
               pos=host["player"]["block_pos"], health=host["player"]["health"],
               wet=state["inWater"], air=state["air"], ground=state["onGround"],
               broken=nav["blocksBroken"], screen=host["screen"])
    print(json.dumps(dict(event="sample", supplied=True, creditsEligible=False, **row)), flush=True)
    return row, bridge["cursor"]


def trial(proc, epoch, cancelled):
    def guard():
        return playing_tick(proc, epoch, cancelled)

    field_lab.session(proc, epoch)
    field.reset()
    guard()
    # Glass enclosure with a four-step descent into an exposed stone valley.
    # A recessed two-wide pool provides two visible adjacent source blocks.
    field.cmd(f"fill {X+1} {BANK-2} {Z-9} {X+27} {Y+9} {Z+9} glass hollow")
    field.cmd(f"fill {X+1} {BANK} {Z-8} {X+26} {Y+8} {Z+8} air")
    field.cmd(f"fill {X+1} {BANK-2} {Z-8} {X+26} {BANK-1} {Z+8} stone")
    for n in range(1, 4):
        field.cmd(f"fill {X+n} {BANK} {Z-8} {X+n} {Y-n-1} {Z+8} stone")
    field.cmd(f"fill {X+19} {BANK-1} {Z-2} {X+20} {BANK-1} {Z+2} water")
    field.ticks()
    for n in range(1, 5):
        field.expect((X+n, Y-n-1, Z), "stone")
    field.expect((X+19, BANK-1, Z), "water")
    field.expect((X+20, BANK-1, Z), "water")
    field.supply(**KIT, bucket=2, iron_ingot=1, stone_axe=1)
    guard()
    scout = mq.call("agent.progression", pinnedGather=True, **GOAL)["next"]
    check(scout["kind"] == "scout" and scout["lookFor"] == ["gravel"]
          and scout.get("forFlint") is True and scout.get("seekLake") is True,
          ("Expected gravel search", scout))
    for item in ("flint", "flint_and_steel", "gravel"):
        field.server_items(item, 0)
    guard()
    initial, after = sample(proc, epoch, cancelled, False)
    rows = [initial]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+30
    while time.monotonic() < deadline:
        row, _ = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if row["ground"] and bank(row["pos"]):
            break
    guard()
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
    proof = verify(rows)
    page = mq.call("agent.wait", after=after, all=True, limit=128)
    check(page["epoch"] == epoch and page["truncated"] is False
          and [e["id"] for e in page["events"]] == list(range(after+1, page["cursor"]+1))
          and not any(e["type"] in ("block_mined", "block_placed", "player_died", "disconnected")
                      for e in page["events"]), "Interrupted or edited terrain")
    guard()
    field.expect((proof["arrival"][0], BANK-1, proof["arrival"][2]), "stone")
    field.expect((X+19, BANK-1, Z), "water")
    return proof


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="valley-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="valley-", dir="/tmp") as tmp:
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
                mq.call("agent.stop", reason="gravel survey complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(event="verdict", passed=True, supplied=True, creditsEligible=False, instance=NAME, epoch=epoch, **proof)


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
        print(json.dumps(dict(event="verdict", passed=False, supplied=True, creditsEligible=False, reason=str(exc))), flush=True)
        sys.exit(1)
