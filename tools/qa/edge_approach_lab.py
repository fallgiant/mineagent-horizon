"""Supplied autonomous compact lake approaches in disposable FleetLab copies.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 900 -- python3 -B -u tools/qa/edge_approach_lab.py VERSION --case all

The only campaign instruction is a credits goal with ordinary survival permissions.
No supplied destinations, clicks, movement, gear changes or commands after setup.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import tempfile
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

import edge_cast_lab as edge
from edge_cast_lab import NAME, lab, field, field_lab, mq, stair, check, emit

KIT = {k: v for k, v in edge.KIT.items() if k not in ("dirt", "iron_shovel")}
KIT["cobblestone"] = 14
POLICY = dict(edge.POLICY)
CASES = {"ridge": (20, 2), "gully": (44, 3)}
FORBIDDEN = edge.FORBIDDEN + ("dirt",)


def at(x, y, z):
    return edge.at(0, x, y, z)


def start(case):
    distance, height = CASES[case]
    return at(1, height, -distance)


def layout(case):
    # At least six layers of soil under the starting ridge. The scout
    # cannot count a buried stone supply as part of the carried kit.
    distance, height = CASES[case]
    rear = -distance-8
    yield (-11, -8, rear-1), (11, 9, 12), "glass hollow"
    yield (-10, -7, rear), (10, -1, -7), "dirt"
    yield (-10, -7, -6), (10, -1, 11), "stone"
    levels = [-10, -15] if case == "ridge" else [-17, -26, -36]
    for h, end in enumerate(levels):
        yield (-10, h, rear), (10, h, end), "dirt"
    # An off-axis shoulder creates relief outside the chosen straight line.
    yield (-8, height, -distance-2), (-4, height, -distance+3), "grass_block"
    if case == "gully":
        # A three-block drop cuts the direct line. Both flanks remain open.
        yield (-1, -1, -32), (3, 1, -29), "air"
    yield (0, -1, 0), (3, -1, 5), "lava"


def setup(proc, epoch, case):
    field_lab.session(proc, epoch)
    field.reset()
    for a, b, material in layout(case):
        field.cmd(f"fill {field.xyz(edge.box(0, a, b))} {material}")
    x, y, z = start(case)
    field.cmd(f"tp @s {x+.5} {y} {z+.5} 137 0")
    field.ticks(12)
    field.supply(**KIT)
    stair.playing_tick(proc, epoch, lambda: False)
    field_lab.session(proc, epoch)
    check(field.player()["block_pos"] == [x, y, z], "Wrong approach start")
    field.expect((x, y-1, z), "dirt")
    if case == "gully":
        for i in (-1, 1, 3):
            for j in (-32, -29):
                field.expect(at(i, -2, j), "dirt")
                for h in (-1, 0, 1):
                    field.expect(at(i, h, j), "air")
        for i in (-2, 4):
            field.expect(at(i, 1, -30), "dirt")
    for name in FORBIDDEN + ("iron_shovel", "lava_bucket", "cobblestone", "water_bucket", "bucket"):
        field.server_items(name, KIT.get(name, 0))
    for p in edge.pool(0):
        field.expect(p, "lava[level=0]")
    edge.validate_start(0, edge.observe(0))
    check(not mq.call("agent.campaign_status")["active"], "Unexpected active campaign")
    emit("fixture", epoch=epoch, case=case, start=start(case), goal=POLICY, kit=KIT, terrain=list(layout(case)))


def verify(case, rows, changes, events):
    first, last = rows[0], rows[-1]
    check(first["pos"] == list(start(case)) and first["items"] == KIT and first["dim"] == stair.OVER
          and not first["cooled"] and not first["water"] and not first["gate"] and not first["scaffold"]
          and set(map(tuple, first["lava"])) == edge.pool(0), "Missing supplied ridge or untouched pool")
    check(last["dim"] == stair.NETHER and all(r["dim"] == stair.OVER for r in rows[:-1])
          and len(last["pos"]) == 3 and all(type(v) is int for v in last["pos"])
          and len(changes) == 1 and changes[0]["event"] == "dimension"
          and changes[0]["from"] == stair.OVER and changes[0]["to"] == stair.NETHER,
          "Missing single observed Nether crossing")
    check(all(r["hp"] == 20 and r["screen"] == "playing" and not r["obsidian"]
              and not any(v and (k in FORBIDDEN or k.endswith("_shovel")) for k, v in r["items"].items())
              for r in rows), "Damage or forbidden tool/material")
    check(all(a["tick"] <= b["tick"] and a["cursor"] <= b["cursor"] and a["seconds"] <= b["seconds"]
              for a, b in zip(rows, rows[1:])), "Clock regression")
    check([e["id"] for e in events] == list(range(first["cursor"]+1, last["cursor"]+1))
          and all(e["type"] not in ("player_died", "world_left", "disconnected")
                  and not (e["type"] == "mission_step_started"
                           and e["data"].get("tool") in ("baritone.mine", "crafting.craft", "furnace.smelt"))
                  for e in events), "Missing history or alternative acquisition")
    frames = rows[:-1]
    live = [r for r in frames if r["phase"] == "speedcasting"]
    check(live, "No compact edge controller")
    for row in live:
        edge.check_plan(row["plan"])
        check(row["plan"].get("plug") == "cobblestone", "Unexpected plug")
    cast = live[0]
    walk = frames[:frames.index(cast)+1]
    legs = [r for r in walk if r.get("strategy") == "approach_bank"]
    # The gully spawn is beyond the bank scanner. An ordinary scout leg can
    # carry us into range, then the compact controller must acquire the bank.
    route = [r for r in walk[:-1] if r.get("strategy")]
    check(legs and route and math.dist(route[0]["pos"], first["pos"]) <= 5 and cast["tick"] > legs[0]["tick"]
          and math.dist(cast["pos"], at(1, 0, -2)) <= 4, "Missing autonomous route from the ridge")
    split = walk.index(legs[0])
    scouts = [r for r in walk[:split] if r.get("strategy")]
    check((not scouts or case == "gully") and all(r["strategy"] in ("surface_forage", "survey_bank") for r in scouts)
          and all(r.get("strategy") == "approach_bank" for r in walk[split:-1])
          and all(r["phase"] == "exploring" and r.get("destination") for r in route)
          and all(r.get("strategy") or r["pos"] == first["pos"] for r in walk[:split]),
          "Unverified survey to bank handoff")
    check(all(not r["water"] and not r["cooled"] and not r["scaffold"] and not r["gate"]
              and set(map(tuple, r["lava"])) == edge.pool(0) for r in walk[:-1]), "Premature world edits")
    travel = 0.
    for a, b in zip(walk, walk[1:]):
        delta = math.dist(a["pos"], b["pos"])
        check(delta <= 2 + .42*(b["tick"]-a["tick"]) and delta <= 8, "Discontinuous approach")
        travel += delta
    check(any(0 < r["pos"][1]-edge.ORIGIN[1] < CASES[case][1] for r in walk), "No intermediate slope")
    if case == "gully":
        gully = [r["pos"] for r in walk if -33 <= r["pos"][2]-edge.ORIGIN[2] <= -28]
        check(gully and any(p[0]-edge.ORIGIN[0] not in range(-1, 4) for p in gully)
              and all(p[1] >= edge.ORIGIN[1]+2 for p in gully), "Missing safe gully bypass")
        check(len({tuple(r["destination"]) for r in route if r.get("destination")}) >= 2,
              "No independent second approach leg")
    lit = next((r for r in frames if edge.gate(0, r)), None)
    check(lit and cast["tick"] < lit["tick"] < changes[0]["tick"] <= last["tick"],
          "No complete frame and live aperture before entry")
    proof = edge.gate(0, lit)
    rim = set(proof["frame"])
    progress = [(r, rim.intersection(map(tuple, r["cooled"]))) for r in frames
                if cast["tick"] <= r["tick"] < lit["tick"]]
    wet = next((r for r, made in progress if any(sum(abs(a-b) for a, b in zip(p, q)) <= 1
                for p in r["water"] for q in rim-made)), None)
    check(wet and any(0 < len(made) < 10 for _, made in progress)
          and any(r["items"].get("lava_bucket") for r, _ in progress)
          and len(edge.pool(0)-set(map(tuple, lit["lava"]))) >= 10, "No staged water and lava casting")
    permitted = {at(x,y,z) for x in range(-3,7) for y in range(-1,6) for z in range(-3,8)}
    peak, generated = edge.scaffold_counts(0, frames)
    check(peak <= KIT["cobblestone"] and all(set(map(tuple, r["scaffold"])) <= permitted for r in frames),
          "Unexpected scaffolding")
    check(last["items"].get("water_bucket") == last["items"].get("bucket") == 1
          and not last["items"].get("lava_bucket"), "Bucket recovery failed")
    return dict(approachSeconds=cast["seconds"], approachTicks=cast["tick"]-first["tick"],
                sampledTravel=round(travel, 2), approachSamples=len(walk), firstWaterSeconds=wet["seconds"],
                ignitionSeconds=lit["seconds"], entrySeconds=last["seconds"], entryTicks=last["tick"]-first["tick"],
                peakScaffold=peak, generatedLakeCobble=generated, transition=changes[0], arrival=last["pos"], **proof)


def clicks(epoch):
    status = mq.call("mineagent.bridge_status")
    check(status["epoch"] == epoch and status["instance"] == NAME, "Changed client during terrain read")
    count = status["adapter"]["useClicks"]
    check(type(count) is int and count >= 0, "Missing native use counter")
    return count


def trial(proc, epoch, case):
    setup(proc, epoch, case)
    cursors = {k: mq.ctl(k)["last"] for k in ("input-log", "events")}
    first = stair.sample(proc, epoch, False)
    check(first is not None, "No pre-campaign sample")
    first.update(edge.read_scene(0, edge.observe(0)), items=field.counts(), seconds=0, plan={})
    rows, events, changes = [first], [], []
    after = first["cursor"]
    began = time.monotonic()
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    try:
        while time.monotonic()-began < POLICY["seconds"]-5:
            time.sleep(.06)
            row = stair.sample(proc, epoch, True)
            stair.audit(cursors, changes)
            if row is None:
                continue
            row.update(seconds=round(time.monotonic()-began, 3), items=field.counts())
            if row["dim"] == stair.OVER:
                status = mq.call("agent.campaign_status")
                row["compactEdgeTrace"] = status.get("compactEdgeTrace")
                result = status.get("lastResult") or {}
                row["beforeClicks"] = clicks(epoch)
                row.update(edge.read_scene(0, edge.observe(0)), phase=status["phase"], plan=result.get("next") or {},
                           strategy=result.get("strategy"), destination=result.get("destination"))
                row["afterClicks"] = clicks(epoch)
                if row["strategy"] in ("surface_forage", "survey_bank", "approach_bank"):
                    emit("approach", case=case, strategy=row["strategy"], pos=row["pos"], destination=row["destination"],
                         tick=row["tick"], elapsed=row["seconds"])
                if row["phase"] == "speedcasting":
                    edge.check_plan(row["plan"])
                if any(row[k] != rows[-1][k] for k in ("water", "cooled", "gate", "lava", "scaffold", "items")):
                    emit("shore", case=case, **row)
            rows.append(row)
            if row["cursor"]-after >= 64 or row["dim"] == stair.NETHER:
                page = mq.call("agent.wait", after=after, all=True, limit=128)
                check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= row["cursor"],
                      "Lost native events")
                events.extend(e for e in page["events"] if e["id"] <= row["cursor"])
                after = row["cursor"]
            if row["dim"] == stair.NETHER:
                break
        else:
            raise RuntimeError("Timed out before Nether entry")
        check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
        stair.audit(cursors, changes)
        return verify(case, rows, changes, events)
    except Exception:
        emit("failure_context", case=case, elapsed=round(time.monotonic()-began, 3),
             last=rows[-1], changes=changes, samples=len(rows),
             peakObsidian=max(len(r.get("cooled", [])) for r in rows))
        if lab.owns_control(proc, NAME):
            try:
                emit("diagnostic", campaign=mq.call("agent.campaign_status", timeout=2),
                     navigation=mq.call("baritone.get_status", timeout=2))
            except Exception as exc:
                emit("diagnostic", unavailable=str(exc))
        raise


def run(version, case):
    check(field.INSTANCE==mq.INSTANCE==NAME, "Wrong compact edge session")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing resources")
    lab.CACHE.mkdir(parents=True, exist_ok=True, mode=0o700)
    check(lab.CACHE.resolve()==lab.CACHE and lab.CACHE.stat().st_uid==os.getuid()
          and not lab.CACHE.stat().st_mode & 0o022, "Unsafe workspace")
    with tempfile.TemporaryDirectory(dir=lab.CACHE, prefix="edge-approach-") as home, \
         tempfile.TemporaryDirectory(dir="/tmp", prefix="edge-approach-") as tmp:
        game, runtime = Path(home), Path(tmp)
        lab.copy_world(game)
        previous = mq.RUN
        try:
            mq.RUN = runtime/"horizon-mineagent"
            mq.RUN.mkdir(mode=0o700)
            proc = lab.launch(game, folder, runtime)
            try:
                lab.wait_course(proc, lambda:False)
                epoch = field_lab.session(proc)
                proof = trial(proc, epoch, case)
            finally:
                lab.shutdown(proc, NAME)
            check(proc.returncode==0, "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(passed=True, epoch=epoch, version=version, case=case, **proof)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=[*CASES, "all"], default="ridge")
    args = parser.parse_args()

    def interrupt(signum, frame):
        raise KeyboardInterrupt(signal.Signals(signum).name)

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, interrupt)
    passed = True
    for case in (CASES if args.case == "all" else [args.case]):
        try:
            result = run(args.version, case)
        except (Exception, KeyboardInterrupt) as exc:
            result = dict(passed=False, version=args.version, case=case, reason=str(exc))
            if isinstance(exc, KeyboardInterrupt):
                emit("verdict", **result)
                sys.exit(1)
        emit("verdict", **result)
        passed &= result["passed"]
    sys.exit(int(not passed))
