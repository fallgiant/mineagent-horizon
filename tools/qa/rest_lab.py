"""Watch an ordinary bed interaction and natural wake-up on a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/rest_lab.py VERSION

The arena, bed and initial night are supplied. Require exit 0 and the final verdict.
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

FOOT, HEAD = [X+2, Y, Z], [X+3, Y, Z]
POLICY = dict(goal="credits", freshWorld=True, autoShelter=True, autoRespawn=False, seconds=60)


def emit(event, **values):
    print(json.dumps(dict(event=event, supplied=True, creditsEligible=False, **values),
                     allow_nan=False), flush=True)


def setup():
    field.reset()
    field.cmd("weather clear")
    field.cmd("gamerule minecraft:advance_time true")
    field.cmd("gamerule minecraft:players_sleeping_percentage 100")
    # Strict placement avoids neighbor updates destroying the first half.
    for pos, part in ((FOOT, "foot"), (HEAD, "head")):
        block = f"red_bed[facing=east,occupied=false,part={part}]"
        field.cmd(f"setblock {field.xyz(pos)} minecraft:{block} strict")
    for pos, part in ((FOOT, "foot"), (HEAD, "head")):
        x, y, z = pos
        field.expect(pos, f"red_bed[facing=east,occupied=false,part={part}]")
        field.expect((x, y-1, z), "smooth_stone")
        field.expect((x, y+1, z), "air")
    field.cmd("time set 18000")
    field.ticks(8)


def audit(cursors):
    for stream, cursor in cursors.items():
        page = mq.ctl(stream, "--since", cursor)
        for event in page["events"]:
            cursor += 1
            check(event["seq"] == cursor, "Discontinuous input or event history")
            if stream == "input-log":
                check(event["origin"] == "game" and event["kind"] != "command", "External input or command")
            else:
                check(event["event"] not in ("user-input", "world", "dimension", "teleport", "death"),
                      "Interrupted trial")
                if event["event"] == "screen":
                    check(event["to"] not in ("creative", "gamemode-switcher"), "Creative UI")
        check(page["last"] == cursor, "Missing input or event history")
        cursors[stream] = cursor


def sample(proc, epoch, cancelled):
    check(not cancelled() and lab.owns_control(proc, NAME), "Interrupted or lost client")
    state = mq.ctl("state")
    bridge = mq.call("mineagent.bridge_status")
    check(bridge["instance"] == NAME and bridge["epoch"] == epoch and bridge["inWorld"] is True
          and state["world"] == field_lab.WORLD and state["dimension"] == lab.credits.OVERWORLD
          and state["gamemode"] == "survival" and state["paused"] is False
          and state["player"]["health"] > 0, "Lost solo Survival session")
    return dict(tick=state["ticks"], clock=state["time"]["day_time"], sleeping=state["sleeping"],
                uses=bridge["adapter"]["useClicks"])


def verify(start, rows):
    check(18000 <= start["clock"] % 24000 < 18200 and start["sleeping"] is None,
          "Expected an awake nighttime start")
    dawn = (start["clock"] // 24000 + 1) * 24000
    previous = start
    sleep = []
    woke = None
    for row in rows:
        tick, clock, rest = row["tick"], row["clock"], row["rest"]
        check(0 < tick - previous["tick"] <= 25 and tick-start["tick"] <= 400
              and row["active"] is True and row["respawns"] == 0 and row["creativeSeen"] is False,
              "Discontinuous or unsafe sample")
        check(previous["clock"] <= clock and row["sleeping"] in (None, HEAD)
              and row["sleepingHead"] in (None, HEAD) and rest["refusals"] == 0
              and 0 <= rest["clicks"] <= 1 and 0 <= row["uses"] - start["uses"] <= 1,
              "Unexpected clock, bed or use action")
        if clock < dawn:
            check(abs((clock-start["clock"]) - (tick-start["tick"])) <= 10,
                  "Unexplained nighttime clock change")
            if sleep:
                check(row["sleeping"] == HEAD, "Premature wake")
            if (row["sleeping"] == row["sleepingHead"] == rest["head"] == HEAD
                    and rest["status"] == "sleeping" and row["canSleepNow"] is True
                    and type(row["dayTime"]) is int and abs(row["dayTime"] - clock % 24000) <= 10):
                check(rest["clicks"] == rest["sleeps"] == row["uses"]-start["uses"] == 1
                      and rest["mornings"] == 0, "Missing native bed interaction")
                sleep.append(tick)
        else:
            check(sleep and clock-dawn <= 60 and row["sleeping"] is None,
                  "Morning without an observed sleep")
            if (row["sleepingHead"] is None and row["canSleepNow"] is False
                    and type(row["dayTime"]) is int and abs(row["dayTime"] - (clock-dawn)) <= 10
                    and rest["status"] == "morning" and rest["clicks"] == rest["sleeps"] == rest["mornings"] == 1
                    and row["uses"] == start["uses"]+1):
                woke = tick
        previous = row
    check(woke is not None and woke == previous["tick"] and len(sleep) >= 4
          and sleep[-1]-sleep[0] >= 60 and 75 <= woke-sleep[0] <= 150,
          "Missing sustained sleep and confirmed natural wake")
    return dict(head=HEAD, sleepSamples=len(sleep), observedTicks=sleep[-1]-sleep[0],
                wakeTick=woke, morningClock=previous["clock"])


def trial(proc, epoch, cancelled):
    field_lab.session(proc, epoch)
    check(not cancelled(), "Interrupted")
    setup()
    field_lab.session(proc, epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    start = sample(proc, epoch, cancelled)
    emit("start", epoch=epoch, head=HEAD, policy=POLICY, **start)
    check(start["sleeping"] is None and 18000 <= start["clock"] % 24000 < 18200, "Bad fixture")
    check(mq.call("agent.campaign_start", **POLICY).get("active") is True, "Cannot start campaign")
    # After handoff only read observations until the morning receipt.
    rows = []
    deadline = time.monotonic()+24
    while time.monotonic() < deadline:
        time.sleep(.1)
        row = sample(proc, epoch, cancelled)
        status = mq.call("agent.campaign_status")
        row.update({key: status[key] for key in
                    ("rest", "active", "respawns", "creativeSeen", "sleepingHead", "canSleepNow", "dayTime")})
        emit("sample", **row)
        rows.append(row)
        check(row["active"] is True and not row["rest"]["refusals"], "Campaign or bed refused")
        if row["clock"] > start["clock"]+1000 and row["rest"]["mornings"] and row["canSleepNow"] is False:
            break
    field_lab.session(proc, epoch)
    audit(cursors)
    return dict(cursors=cursors, **verify(start, rows))


def run(version, cancelled):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="rest-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="rest-", dir="/tmp") as tmp:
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
                mq.call("agent.stop", reason="rest lab complete")
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, version=version, instance=NAME, epoch=epoch, **proof)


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
        emit("verdict", **run(parser.parse_args().version, lambda: interrupted))
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
