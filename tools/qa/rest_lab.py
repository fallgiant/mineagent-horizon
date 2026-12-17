"""Watch an ordinary bed interaction and natural wake-up on a disposable FleetLab.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 240 -- python3 -B -u tools/qa/rest_lab.py VERSION

By default the arena, bed and initial night are supplied. Add --craft to
supply a borrowed table and ingredients instead of a bed. Require exit 0
and the final verdict. Neither fixture counts toward credits.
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


TABLE = [X-3, Y, Z]
KIT = dict(red_wool=3, oak_planks=17)
REMAINDER = dict(oak_planks=14)
CRAFT_POLICY = dict(POLICY, allowPlace=True, allowBreak=False)


def setup(craft=False):
    field.reset()
    field.cmd("weather clear")
    field.cmd("gamerule minecraft:advance_time true")
    field.cmd("gamerule minecraft:players_sleeping_percentage 100")
    if craft:
        field.cmd(f"setblock {field.xyz(TABLE)} minecraft:crafting_table")
        field.expect(TABLE, "crafting_table")
        field.supply(**KIT)
        field.server_items("red_bed", 0)
    else:
        # Strict placement avoids neighbor updates destroying the first half.
        for pos, part in ((FOOT, "foot"), (HEAD, "head")):
            block = f"red_bed[facing=east,occupied=false,part={part}]"
            field.cmd(f"setblock {field.xyz(pos)} minecraft:{block} strict")
    for pos, part in ((FOOT, "foot"), (HEAD, "head")):
        x, y, z = pos
        field.expect(pos, "air" if craft else f"red_bed[facing=east,occupied=false,part={part}]")
        field.expect((x, y-1, z), "smooth_stone")
        field.expect((x, y+1, z), "air")
    field.cmd("time set 18000")
    field.ticks(8)


def reject_input(stream, event):
    # Never include raw keys, command lines, pointer positions or unknown
    # strings from a malformed trace in a lab log.
    def counter(value):
        return value if type(value) is int and 0 <= value < 2**64 else None

    user_event = stream == "events"
    origin = "user" if user_event else event.get("origin")
    kind = event.get("input" if user_event else "kind")
    emit("rejected_input", source=stream,
         origin=origin if origin in ("agent", "game", "user") else "unknown",
         kind=kind if kind in ("key", "mouse", "wheel", "cursor", "motion", "pad", "command") else "unknown",
         seq=counter(event.get("seq")), tick=counter(event.get("tick")))
    raise RuntimeError("Interrupted trial" if user_event else "External input or command")


def audit(cursors):
    for stream, cursor in cursors.items():
        page = mq.ctl(stream, "--since", cursor)
        for event in page["events"]:
            cursor += 1
            check(event["seq"] == cursor, "Discontinuous input or event history")
            if stream == "input-log":
                if event.get("origin") != "game" or event.get("kind") in (None, "command"):
                    reject_input(stream, event)
            else:
                if event["event"] == "user-input":
                    reject_input(stream, event)
                check(event["event"] not in ("world", "dimension", "teleport", "death"),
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
                uses=bridge["adapter"]["useClicks"], cursor=bridge["cursor"])


def craft_history(epoch, cursor, until, *, birch=False):
    expected = [("minecraft:birch_planks", 8), ("minecraft:white_bed", 1)] if birch else [("minecraft:red_bed", 1)]
    receipts = []
    while cursor < until:
        page = mq.call("agent.wait", after=cursor, all=True, limit=min(128, until-cursor))
        check(page["epoch"] == epoch and page["truncated"] is False and page["events"],
              "Lost workshop history")
        for e in page["events"]:
            cursor += 1
            check(type(e["id"]) is int and e["id"] == cursor <= until
                  and e["type"] not in ("crafting_failed", "workshop_interrupted", "player_died", "world_left", "disconnected"), "Incomplete or failed workshop job")
            if e["type"] != "crafting_completed":
                continue
            data = e["data"]
            check(len(receipts) < len(expected) and data["phase"] == "completed" and data["cleanupComplete"] is True
                  and data["failure"] is None and data["ownedTable"] is None
                  and (not birch or data["ownedStations"] == []) and len(data["completed"]) == 1, "Unexpected workshop receipt")
            item = data["completed"][0]
            name, count = expected[len(receipts)]
            check(item["item"] == name and item["requestedGain"] == item["verifiedGain"] == count,
                  "Unverified or out-of-order recipe")
            receipts.append(dict(eventId=cursor, item=name, verifiedGain=count))
    check(len(receipts) == len(expected), "Missing workshop completion before placement")
    return receipts if birch else receipts[0]


def check_bed():
    # Independent server checks after cancellation. Preserve the borrowed table.
    field.expect(TABLE, "crafting_table")
    for pos, part in ((FOOT, "foot"), (HEAD, "head")):
        field.expect(pos, f"red_bed[facing=east,occupied=false,part={part}]")
    field.inventory(REMAINDER)
    for item, count in (("red_wool", 0), ("red_bed", 0), ("oak_planks", 14)):
        field.server_items(item, count)
    emit("server_bed", head=HEAD, foot=FOOT, table=TABLE, inventory=REMAINDER)


def valid_night(start, birch):
    night = 21100 if birch else 18000
    return night <= start["clock"] % 24000 < night+200


def verify(start, rows, craft=False, *, head=HEAD, birch=False):
    check(not birch or craft, "Birch requires two crafts")
    check(valid_night(start, birch) and start["sleeping"] is None,
          "Expected an awake nighttime start")
    dawn = (start["clock"] // 24000 + 1) * 24000
    # One opening click on the borrowed table, one placement and one sleep.
    expected_uses = 4 if birch else 3 if craft else 1  # Carried table also costs a placement.
    crafts = 2 if birch else 1
    previous = start
    sleep = []
    woke = None
    split = None
    for row in rows:
        tick, clock, rest = row["tick"], row["clock"], row["rest"]
        check(0 < tick - previous["tick"] <= 25 and tick-start["tick"] <= 400
              and row["active"] is True and row["respawns"] == 0 and row["creativeSeen"] is False,
              "Discontinuous or unsafe sample")
        check(previous["clock"] <= clock and row["sleeping"] in (None, head)
              and row["sleepingHead"] in (None, head) and rest["refusals"] == 0
              and 0 <= rest["clicks"] <= 1 and 0 <= row["uses"] - start["uses"] <= expected_uses,
              "Unexpected clock, bed or use action")
        if craft:
            supply = row["bedSupply"]
            counts = [supply[k] for k in ("crafts", "clicks", "placements")]
            check(all(type(n) is int and 0 <= n <= cap for n, cap in zip(counts, (crafts, 1, 1)))
                  and (not counts[1] or counts[0] == crafts)
                  and counts[0] >= counts[1] >= counts[2]
                  and supply["ownedHead"] == (head if supply["placements"] else None)
                  and row["cursor"] >= previous["cursor"]
                  and row["uses"] >= previous["uses"]
                  and all(n >= previous.get("bedSupply", {}).get(k, 0)
                          for k, n in zip(("crafts","clicks","placements"), counts)),
                  "Inconsistent bed preparation")
            if rest["sleeps"] or clock >= dawn:
                check(counts == [crafts,1,1] and supply["status"] == "placed", "Missing owned bed")
        if split is not None:
            check(clock >= dawn and tick - split <= 10, "Unconfirmed wake transition")
            split = None
        if clock < dawn:
            check(abs((clock-start["clock"]) - (tick-start["tick"])) <= 10,
                  "Unexplained nighttime clock change")
            if sleep and row["sleeping"] is None:
                # Clock, pose and controller are distinct RPCs. A split sample
                # never earns wake credit. The next clock must confirm dawn.
                check(row["sleepingHead"] is None and row["canSleepNow"] is False
                      and type(row["dayTime"]) is int and 0 <= row["dayTime"] <= 10
                      and rest["status"] == "morning" and rest["head"] == head
                      and rest["clicks"] == rest["sleeps"] == rest["mornings"] == 1
                      and row["uses"] == start["uses"]+expected_uses, "Premature wake")
                split = tick
            if (row["sleeping"] == row["sleepingHead"] == rest["head"] == head
                    and rest["status"] == "sleeping" and row["canSleepNow"] is True
                    and type(row["dayTime"]) is int and abs(row["dayTime"] - clock % 24000) <= 10):
                check(rest["clicks"] == rest["sleeps"] == 1 and row["uses"]-start["uses"] == expected_uses
                      and rest["mornings"] == 0, "Missing native bed interaction")
                sleep.append(tick)
        else:
            check(sleep and clock-dawn <= 60 and row["sleeping"] is None,
                  "Morning without an observed sleep")
            if (row["sleepingHead"] is None and row["canSleepNow"] is False
                    and type(row["dayTime"]) is int and abs(row["dayTime"] - (clock-dawn)) <= 10
                    and rest["status"] == "morning" and rest["clicks"] == rest["sleeps"] == rest["mornings"] == 1
                    and row["uses"] == start["uses"]+expected_uses):
                woke = tick
        previous = row
    check(woke is not None and woke == previous["tick"] and len(sleep) >= 4
          and sleep[-1]-sleep[0] >= 60 and 75 <= woke-sleep[0] <= 150,
          "Missing sustained sleep and confirmed natural wake")
    return dict(head=head, sleepSamples=len(sleep), observedTicks=sleep[-1]-sleep[0],
                wakeTick=woke, morningClock=previous["clock"])


def trial(proc, epoch, cancelled, craft=False):
    field_lab.session(proc, epoch)
    check(not cancelled(), "Interrupted")
    setup(craft)
    return observe(proc, epoch, cancelled, craft, CRAFT_POLICY if craft else POLICY, KIT if craft else {})


def observe(proc, epoch, cancelled, craft, policy, kit, *, birch=False):
    field_lab.session(proc, epoch)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    start = sample(proc, epoch, cancelled)
    emit("start", epoch=epoch, head=HEAD, policy=policy, craft=craft,
         kit=kit, table=TABLE if craft and not birch else None, **start)
    check(start["sleeping"] is None and valid_night(start, birch), "Bad fixture")
    check(mq.call("agent.campaign_start", **policy).get("active") is True, "Cannot start campaign")
    # After handoff only read observations until the morning receipt.
    rows = []
    deadline = time.monotonic()+24
    while time.monotonic() < deadline:
        time.sleep(.1)
        row = sample(proc, epoch, cancelled)
        status = mq.call("agent.campaign_status")
        row.update({key: status[key] for key in
                    ("rest", "active", "respawns", "creativeSeen", "sleepingHead", "canSleepNow", "dayTime")})
        if craft:
            row["bedSupply"] = status["bedSupply"]
            if birch:
                check(status["current"] == policy, "Campaign changed during overnight trial")
        rows.append(row)
        check(row["active"] is True and not row["rest"]["refusals"], "Campaign or bed refused")
        woke = (row["clock"] >= (start["clock"] // 24000 + 1) * 24000
                and row["sleeping"] is None and row["sleepingHead"] is None
                and row["rest"]["status"] == "morning" and row["rest"]["mornings"] == 1
                and row["canSleepNow"] is False)
        if woke:
            # Stop before logging or querying the session. Otherwise ordinary
            # morning work can open the table and consume the retained boards.
            stopped = mq.call("agent.campaign_cancel")
        emit("sample", **row)
        if woke:
            check(stopped.get("active") is False and stopped.get("phase") == "cancelled",
                  "No cancellation receipt at wake")
            break
    else:
        raise RuntimeError("No confirmed morning before timeout")
    field_lab.session(proc, epoch)
    audit(cursors)
    # Picking up a recovered table can shift the stance before placement.
    head = rows[-1]["bedSupply"]["ownedHead"] if birch else HEAD
    check(isinstance(head, list) and len(head)==3 and all(type(v) is int for v in head)
          and head[1] == Y and max(abs(head[0]-X), abs(head[2]-Z)) <= 6, "Missing owned arena bed")
    proof = verify(start, rows, craft, head=head, birch=birch)
    if craft:
        placed = next(r for r in rows if r["bedSupply"]["placements"] == 1)
        proof["recipe"] = craft_history(epoch, start["cursor"], placed["cursor"], birch=birch)
        audit(cursors)
    return dict(cursors=cursors, craft=craft, cancelledAtWake=True, **proof)


def run(version, cancelled, craft=False):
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
                proof = trial(proc, epoch, cancelled, craft)
                field_lab.session(proc, epoch)
                mq.call("agent.stop", reason="rest lab complete")
                if craft:
                    field_lab.session(proc, epoch)
                    check(not cancelled() and mq.call("agent.campaign_status")["active"] is False,
                          "Campaign did not stop")
                    audit(proof["cursors"])
                    check_bed()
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
    parser.add_argument("--craft", action="store_true")
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        args = parser.parse_args()
        emit("verdict", **run(args.version, lambda: interrupted, args.craft))
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
