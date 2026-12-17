"""Supplied distant valley survey, in an isolated disposable FleetLab copy.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 360 -- python3 -B -u tools/qa/horizon_lake_lab.py VERSION
Append --hidden to check the same ridge behind an opaque wall. That case
stops at the first survey and requires sampled but invisible sources.
"""
import argparse
import json
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import edge_cast_lab as edge
from edge_approach_lab import at
from edge_cast_lab import field, field_lab, check, emit, mq, stair
from retreat_meal_lab import run

START = at(1, 7, -63)
BANK = at(1, 0, -2)
GOAL = dict(edge.POLICY, seconds=100)
POOL = edge.pool(0)


def layout(hidden):
    # Keep the near disk at the valley elevation except for the seven
    # descending treads. A narrow strip would change the sampled mode.
    # Clear inherited FleetLab obstacles before placing the treads.
    for z in range(-96, 12, 27):
        yield (-32, 0, z), (34, 11, z + 26), "air"
    yield (-32, -2, -96), (34, -1, 11), "stone"
    for h in range(7):
        yield (-1, h, -66), (3, h, -57-h), "stone"
    if hidden:
        yield (-9, 0, -22), (9, 9, -22), "stone"
    yield (0, -1, 0), (3, -1, 5), "lava"


def setup(proc, epoch, cancelled, hidden):
    field_lab.session(proc, epoch)
    field.reset()
    # Stage at the midpoint to load both ends before issuing the long fill.
    field.cmd(f"fill {field.xyz(edge.box(0, (-1,-1,-36), (3,-1,-32)))} stone")
    field.tp(*at(1, 0, -34))
    field.ticks(30)
    for low, high, material in layout(hidden):
        check(not cancelled(), "Interrupted setup")
        field.cmd(f"fill {field.xyz(edge.box(0,low,high))} {material}")
    field.tp(*START)
    field.ticks(35)
    field.supply(**edge.KIT)
    stair.playing_tick(proc, epoch, cancelled)
    field_lab.session(proc, epoch)
    for h in range(7):
        field.expect(at(1, h, -57-h), "stone")
        field.expect(at(1, h+1, -57-h), "air")
    for x in (-30, 1, 32):
        for z in (-94, -42, -2):
            field.expect(at(x, -1, z), "stone")
    field.expect(at(1, 3, -22), "stone" if hidden else "air")
    for p in sorted(POOL):
        field.expect(p, "lava[level=0]")
    edge.validate_start(0, edge.observe(0))
    field.inventory(edge.KIT)
    check(not mq.call("agent.campaign_status")["active"], "Busy campaign")
    emit("fixture", hidden=hidden, terrain=list(layout(hidden)), start=START, bank=BANK,
         kit=edge.KIT, goal=GOAL, epoch=epoch)


def sample(proc, epoch, cancelled, running):
    stair.playing_tick(proc, epoch, cancelled)
    status = mq.call("agent.campaign_status")
    state = mq.call("game.get_state", entities=False)
    nav = mq.call("baritone.get_status")
    check(status["active"] is running and (not running or
          (status["creativeSeen"] is False and status["respawns"] == 0
           and status["current"]["goal"] == "credits" and status["stage"] == 0)),
          "Changed campaign")
    check(state["inWorld"] and not state["dead"] and not state["creative"]
          and state["dimension"] == stair.OVER, "Lost survival")
    last = (status.get("lastResult") or {}) if running else {}
    row = dict(tick=state["tick"], pos=state["block"], hp=state["health"],
               ground=state["onGround"], wet=state["inWater"] or state["eyeInWater"],
               air=state["air"], cursor=state["cursor"], broken=nav["blocksBroken"],
               strategy=last.get("strategy"), goal=last.get("destination"),
               trace=status.get("lavaSurvey") if running else None)
    emit("ridge", **row)
    return row


def arrived(row):
    return row["ground"] and tuple(row["pos"]) == BANK


def verify(rows, epoch, page, hidden):
    start, end = rows[0], rows[-1]
    check(tuple(start["pos"]) == START and start["ground"] and not start["trace"], "Wrong start")
    previous = start
    first = None
    for r in rows:
        dt = r["tick"]-previous["tick"]
        check(0 <= dt <= 32 and r["cursor"] >= previous["cursor"] and r["hp"] == 20
              and not r["wet"] and r["air"] == 300 and r["broken"] == 0
              and math.dist(r["pos"], previous["pos"]) <= min(7, 2+.52*dt),
              ("Discontinuous or unsafe approach", r))
        previous = r
        t = r["trace"]
        if t and t.get("scanned"):
            check(0 < t["reads"] <= 12000 and t["readDenied"] is False, "Survey exceeded budget")
            first = first or r
    check(first and math.dist(first["pos"], START) <= 3, "Missing ridge dispatch")
    t = first["trace"]
    check(tuple(t["origin"]) == START and t["mode"] == "cast" and t["seeds"] > 0
          and t["horizon"] and 63 <= t["horizonRange"] <= 80
          and 0 < t["horizonThin"] <= t["horizonColumns"] <= 1876
          and 63 <= t["nearestTested"] < 69, ("Missing distant lava observation", t))
    events = page["events"]
    check(page["epoch"] == epoch and page["truncated"] is False and page["cursor"] >= end["cursor"]
          and [e["id"] for e in events] == list(range(start["cursor"]+1,page["cursor"]+1))
          and sum(e["type"]=="campaign_started" for e in events)==1
          and all(e["type"] not in ("block_mined","block_placed","player_hurt","damage_taken",
                                    "player_died","world_left","disconnected","campaign_ended","stopped")
                  for e in events), "Edited terrain or interrupted history")
    if hidden:
        check(t["outcome"] == "no_visible_source" and not t["visibleSeeds"] and t["bank"] is None
              and not t["dryRoutes"] and first["strategy"] != "approach_bank", "Saw through wall")
    else:
        check(t["outcome"] == "approach" and t["visibleSeeds"] and 63 <= t["nearestVisible"] < 69
              and t["dryRoutes"] and tuple(t["bank"]) == BANK and first["strategy"]=="approach_bank"
              and first["goal"][2] >= START[2]+24, ("No direct valley approach", first))
        check(arrived(end) and all(any(r["ground"] and r["pos"][1] == BANK[1]
              and low <= r["pos"][2]-START[2] < low+14 and r["strategy"]=="approach_bank"
              for r in rows) for low in (12, 38)), "No dry travel to verified bank")
    return dict(hidden=hidden, firstSurvey=t, arrival=end["pos"], ticks=end["tick"]-start["tick"])


def trial(proc, epoch, cancelled, hidden):
    setup(proc, epoch, cancelled, hidden)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    changes = []
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **GOAL)["active"] is True, "Campaign refused")
    deadline = time.monotonic()+80
    while time.monotonic() < deadline:
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if (hidden and (row["trace"] or {}).get("scanned")) or (not hidden and arrived(row)):
            break
        if len(rows) % 6 == 0:
            stair.audit(cursors, changes)
            check(not changes, "Dimension changed")
        time.sleep(.04)
    else:
        raise RuntimeError("No ridge survey or dry arrival before deadline")
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign did not stop")
    stair.audit(cursors, changes)
    check(not changes, "Dimension changed")
    emit("history", page=page)
    proof = verify(rows, epoch, page, hidden)
    field_lab.session(proc, epoch)
    # Only after cancellation, independently check the server's untouched rim.
    edge.validate_start(0, edge.observe(0))
    for p in sorted(POOL):
        field.expect(p, "lava[level=0]")
    if not hidden:
        field.expect(at(1,-1,-2), "stone")
    return proof


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--hidden", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    try:
        print(json.dumps(run(args.version, lambda: interrupted,
                             trial_fn=lambda *a: trial(*a, args.hidden))), flush=True)
    except Exception as exc:
        emit("verdict", passed=False, reason=str(exc))
        sys.exit(1)
