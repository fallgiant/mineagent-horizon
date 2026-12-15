"""Supplied ignition-reserve test on a disposable solo FleetLab. Never credits evidence.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/reserve_lab.py VERSION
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
from field import check, X, Y, Z
import field_lab
from field_lab import NAME, lab
import mq

GRAVEL = [X + 1, Y, Z]
ORE = [X - 8, Y, Z]  # Outside the initial six-block survey but on a dry level route.
KIT = dict(stone_pickaxe=1, iron_sword=1, iron_chestplate=1, shield=1, bread=4,
           cobblestone=40, crafting_table=1, stick=4, furnace=1, coal=2, oak_planks=12)
GOAL = dict(goal="dragon", freshWorld=True, fastStart=True, surveyLakes=True,
            allowBreak=True, allowPlace=True, autoRespawn=False, seconds=60)


def verify(epoch, after, page, pickup, final):
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False
          and [e["id"] for e in events] == list(range(after + 1, page["cursor"] + 1)),
          "Missing mission history")
    pins, mined = [], []
    for e in events:
        check(e["type"] not in ("player_died", "disconnected"), "Interrupted session")
        if e["type"] == "mission_step_started" and e["data"].get("tool") == "baritone.mine":
            pins.append(e)
        if e["type"] == "block_mined":
            mined.append(e)
    check([e["data"]["observedAt"] for e in pins] == [GRAVEL, ORE]
          and [e["data"]["pos"] for e in mined] == [GRAVEL, ORE], "Missing or unexpected pins or cuts")
    trial = pins[0]["data"]
    check(trial.get("ignitionReserve") is True and trial.get("noTerrainEdits") is True
          and pins[0]["id"] < mined[0]["id"] < pins[1]["id"] < mined[1]["id"],
          "Expected one reserve before resumed mining")
    check(pickup and pickup["tick"] < final["tick"] and pickup["raw_iron"] == 0
          and final["raw_iron"] == 1, "Missing separate pickup and iron samples")
    drop = (pickup["gravel"], pickup["flint"])
    check(drop in ((0, 1), (1, 0)) and drop == (final["gravel"], final["flint"]),
          "Expected one retained gravel or flint drop")
    return dict(drop="gravel" if drop[0] else "flint", reserveTick=pickup["tick"],
                ironTick=final["tick"], mineEvents=[e["id"] for e in mined])


def playing_tick(proc, epoch, cancelled):
    # Equipping the supplied chestplate and shield opens the player's
    # inventory. Validate identity throughout, but score only playing frames.
    deadline = time.monotonic() + 5
    while True:
        check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
        host = mq.ctl("state", instance=NAME, timeout=5)
        server = mq.ctl("status", instance=NAME, timeout=5)["server"]
        bridge = mq.call("mineagent.bridge_status", instance=NAME, timeout=5)
        check(host["world"] == lab.WORLD and host["dimension"] == server["dimension"] == lab.credits.OVERWORLD
              and server["address"] == "local" and server["players"] == ["CourseQA2"]
              and server["name"] == bridge["player"] == "CourseQA2"
              and bridge["instance"] == NAME and bridge["inWorld"] is True
              and epoch and bridge["epoch"] == epoch, "Changed reserve session")
        check(host["gamemode"] == "survival" and host["player"]["health"] > 0, "Lost survival")
        if host["screen"] == "playing":
            return host["ticks"]
        check(host["screen"] == "inventory" and time.monotonic() < deadline,
              ("Unexpected or persistent reserve screen", host["screen"]))
        time.sleep(.1)


def trial(proc, epoch, cancelled):
    def guard():
        return playing_tick(proc, epoch, cancelled)

    field_lab.session(proc, epoch)
    field.reset()
    field.cmd(f"setblock {field.xyz(ORE)} iron_ore")
    field.expect(ORE, "iron_ore")
    field.supply(**KIT)
    guard()
    scout = mq.call("agent.progression", pinnedGather=True, **GOAL)["next"]
    check(scout["kind"] == "scout" and "iron_ore" in scout["lookFor"], ("Expected iron scouting", scout))
    field.cmd(f"setblock {field.xyz(GRAVEL)} gravel")
    field.expect(GRAVEL, "gravel")
    field.ticks()
    for item in ("gravel", "flint", "raw_iron"):
        field.server_items(item, 0)
    guard()
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    after = mq.call("mineagent.bridge_status")["cursor"]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    print(json.dumps(dict(event="reserve_start", supplied=True, creditsEligible=False,
                          ironScout=scout["lookFor"])), flush=True)
    deadline = time.monotonic() + 45
    pickup = None
    while time.monotonic() < deadline:
        tick = guard()
        status = mq.call("agent.campaign_status")
        check(status["active"] and not status["creativeSeen"] and status["respawns"] == 0,
              "Campaign stopped or changed mode")
        stock = field.counts()
        row = dict(tick=tick, **{k: stock.get(k, 0) for k in ("gravel", "flint", "raw_iron")})
        if row["raw_iron"]:
            break
        if not pickup and (row["gravel"] or row["flint"]):
            pickup = row
        time.sleep(.1)
    else:
        raise RuntimeError(("No resumed iron pickup", pickup))
    guard()
    page = mq.call("agent.wait", after=after, all=True, limit=128)
    proof = verify(epoch, after, page, pickup, row)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still active")
    guard()
    for p in (GRAVEL, ORE):
        field.expect(p, "air")
        field.expect((p[0], Y - 1, Z), "smooth_stone")
    field.expect((X, Y - 1, Z), "smooth_stone")
    field.server_items(proof["drop"], 1)
    field.server_items("raw_iron", 1)
    return dict(ironScout=scout["lookFor"], **proof)


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="reserve-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="reserve-", dir="/tmp") as tmp:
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
                mq.call("agent.stop", reason="ignition reserve complete")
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
