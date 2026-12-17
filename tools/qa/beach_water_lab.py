"""Supplied FleetLab beach pickup and unsupported sand refusal, one copy per case.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 600 -- python3 -B -u tools/qa/beach_water_lab.py VERSION --case all

The campaign receives a credits goal only. The negative fixture uses strict
setup to remove backing under the sand without scheduling a collapse. Both
cases require the original three layers to remain intact through cancellation.
"""
import argparse
import math
import os
import signal
import sys
import time

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-2"

from forage_bank_lab import stair, field, field_lab, mq, check, emit, audit, playing_tick, require_test
from edge_approach_lab import clicks, DRY_KIT, POLICY, at

CASES = ("supported", "suspended")
KIT = dict(DRY_KIT, cobblestone=40)
START = at(0, 0, 0)
# The near source allows an unobstructed sight ray to the sampled far
# source. Neither can regenerate after a pickup with just one neighbour.
SOURCE = at(16, -1, 0)
SPRING = (at(15, -1, 0), SOURCE)
STATS = dict(bw_hurt="damage_taken", bw_swim="swim_one_cm", bw_dive="walk_under_water_one_cm",
             bw_wade="walk_on_water_one_cm")


def layout(case):
    check(case in CASES, "Unknown beach case")
    yield (-17,-7,-16), (29,8,16), "stone hollow"
    yield (-16,-6,-15), (28,-4,15), "stone"
    yield (-16,-3,-15), (28,-1,15), "sand"
    yield (15,-1,0), (16,-1,0), "water"
    if case == "suspended":
        yield (10,-4,-6), (22,-4,6), "air strict"


def terrain(case, filled):
    cells = mq.ctl("blocks", *at(9,-5,-7), *at(23,1,7))["blocks"]
    actual = {tuple(b[:3]): b[3].removeprefix("minecraft:") for b in cells}
    expected = {}
    for x in range(9,24):
        for z in range(-7,8):
            for y in range(-5,0):
                if case == "suspended" and y == -4 and 10 <= x <= 22 and abs(z) <= 6:
                    continue
                p = at(x,y,z)
                if p not in SPRING:
                    expected[p] = "sand" if y > -4 else "stone"
    sources = [p for p in SPRING if actual.get(p) == "water[level=0]"]
    check(len(sources) == 2-int(filled), "Wrong count of spring sources")
    for p in sources:
        expected[p] = "water[level=0]"
    lost = next((p for p in SPRING if p not in sources), None)
    if lost and lost in actual:
        check(actual[lost] == "water[level=1]", "Unexpected spring change")
        expected[lost] = actual[lost]
    check(actual == expected, ("Changed shore or wrong spring state",
          [(p, expected.get(p), actual.get(p)) for p in expected.keys() | actual.keys()
           if expected.get(p) != actual.get(p)][:6]))

    return lost


def setup(proc, epoch, cancelled, case):
    field_lab.session(proc, epoch)
    field.reset()
    for a,b,state in layout(case):
        field.cmd(f"fill {field.xyz(at(*a))} {field.xyz(at(*b))} {state}")
    field.tp(*START)
    field.ticks(15)
    field.supply(**KIT)
    mq.call("inventory.organize_survival")
    field.until("supplied armor", lambda: mq.ctl("inventory"),
                lambda inv: sum(bool(a.get("item")) for a in inv["armor"]) == 4
                and (inv.get("offhand") or {}).get("item") == "minecraft:shield")
    playing_tick(proc, epoch, cancelled)
    field.inventory(KIT)
    field.server_items("bucket", 2)
    field.server_items("water_bucket", 0)
    for key, stat in STATS.items():
        field.cmd(f"scoreboard objectives add {key} minecraft.custom:minecraft.{stat}")
        field.cmd(f"scoreboard players set @s {key} 0")
        require_test(f"if score @s {key} matches 0")
    for p in SPRING:
        field.expect(p, "water[level=0]")
    field.expect(at(15,-4,0), "stone" if case == "supported" else "air")
    terrain(case, False)
    field_lab.session(proc, epoch)
    check(not mq.call("agent.campaign_status")["active"], "Campaign already running")
    emit("fixture", case=case, start=START, spring=SPRING, goal=POLICY, kit=KIT)


def sample(proc, epoch, cancelled, running):
    r = stair.sample(proc, epoch, cancelled, running)
    status = mq.call("agent.campaign_status")
    inv = field.counts()
    r.update(scan=status.get("waterSurvey") if running else None,
             empty=inv.get("bucket",0), filled=inv.get("water_bucket",0), uses=clicks(epoch))
    return r


def verify(case, rows, epoch, page):
    first, last = rows[0], rows[-1]
    check(case in CASES and tuple(first["pos"]) == START and first["ground"]
          and (first["empty"], first["filled"]) == (2,0), "Invalid dry departure")
    events = page["events"]
    check(page["epoch"] == epoch and not page["truncated"] and page["cursor"] >= last["cursor"]
          and [e["id"] for e in events] == list(range(first["cursor"]+1, page["cursor"]+1))
          and sum(e["type"] == "campaign_started" for e in events) == 1
          and not any(e["type"] in ("damage_taken","player_hurt","player_died","world_left",
                      "disconnected","block_mined","block_placed","campaign_ended","stopped")
                      for e in events), "Interrupted history or collateral edits")
    old = first
    for row in rows:
        dt = row["tick"] - old["tick"]
        check(0 <= dt <= 24 and row["cursor"] >= old["cursor"]
              and math.dist(row["pos"], old["pos"]) <= 2+.45*dt
              and row["hp"] == 20 and row["air"] == 300 and not row["wet"]
              and row["pos"][1] in (START[1], START[1]+1)
              and row["uses"] >= old["uses"] and row["filled"] >= old["filled"]
              and (row["empty"], row["filled"]) in ((2,0),(1,1)), "Unsafe or discontinuous route")
        if case == "suspended":
            check(max(abs(row["pos"][i]-SOURCE[i]) for i in (0,2)) > 6,
                  "Entered unsupported sand")
        old = row
    probe = next((r for r in rows if (r.get("scan") or {}).get("scanned")), None)
    check(probe, "No water survey")
    scan = probe["scan"]
    check(scan["mode"] == "fill" and scan["visibleSeeds"] > 0 and scan["largestOpenPool"] == 2
          and tuple(scan["origin"]) == START and scan["nearestVisible"] == math.sqrt(257),
          "Missing observed spring from start")
    uses = last["uses"] - first["uses"]
    ticks = last["tick"] - first["tick"]
    if case == "supported":
        check(scan["outcome"] == "approach" and scan["dryRoutes"] > 0
              and scan["bank"] and math.dist(scan["bank"], SOURCE) <= 2.5
              and any(r["strategy"] == "approach_bank" for r in rows)
              and probe["filled"] == 0 and last["filled"] == uses == 1
              and last["ground"] and math.dist(last["pos"], SOURCE) <= 4.6
              and any(4 <= r["pos"][0]-START[0] <= 10 for r in rows)
              and ticks <= 180, "No witnessed dry approach and single pickup")
    else:
        check(scan["outcome"] == "no_bank" and scan["bankCandidates"] == 0
              and not scan["readDenied"] and uses == last["filled"] == 0
              and not any(r["strategy"] == "approach_bank" for r in rows)
              and last["tick"] - probe["tick"] >= 40, "Unproven refusal")
    return dict(case=case, elapsedTicks=ticks, uses=uses, waterBuckets=last["filled"], survey=scan)


def trial(proc, epoch, cancelled, case):
    setup(proc, epoch, cancelled, case)
    cursors = {k:mq.ctl(k)["last"] for k in ("input-log","events")}
    rows = [sample(proc, epoch, cancelled, False)]
    check(mq.call("agent.campaign_start", **POLICY)["active"] is True, "Campaign refused")
    began = time.monotonic()
    observed = None
    while time.monotonic()-began < 35:
        time.sleep(.04)
        row = sample(proc, epoch, cancelled, True)
        rows.append(row)
        if len(rows)%8 == 0:
            audit(cursors)
        if observed is None and (row["scan"] or {}).get("scanned"):
            observed = row["tick"]
            emit("water_survey", case=case, scan=row["scan"])
        if row["filled"] or row["tick"]-rows[0]["tick"] > 180 or (
                case == "suspended" and observed is not None and row["tick"]-observed >= 40):
            break
    page = mq.call("agent.wait", after=rows[0]["cursor"], all=True, limit=128)
    check(mq.call("agent.campaign_cancel")["active"] is False, "Campaign still running")
    audit(cursors)
    field_lab.session(proc, epoch)
    check(clicks(epoch) == rows[-1]["uses"], "Unobserved late click")
    proof = verify(case, rows, epoch, page)
    filled = int(case == "supported")
    lost = terrain(case, filled)
    for p in SPRING:
        if p == lost:
            require_test(f"unless block {field.xyz(p)} minecraft:water[level=0]")
            check(math.dist(rows[-1]["pos"], p) <= 4.6, "Unreachable depleted source")
        else:
            field.expect(p, "water[level=0]")
    field.server_items("bucket", 2-filled)
    field.server_items("water_bucket", filled)
    for key in STATS:
        require_test(f"if score @s {key} matches 0")
    return dict(proof, serverConfirmed=True, depleted=lost)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=(*CASES,"all"), default="all")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig, cancel)
    ok = True
    for case in CASES if args.case == "all" else (args.case,):
        try:
            result = stair.run(args.version, lambda: interrupted,
                               scenario=lambda p,e,c: trial(p,e,c,case))
            emit("verdict", **{k:v for k,v in result.items() if k not in ("event","supplied","creditsEligible")})
        except Exception as exc:
            emit("verdict", passed=False, case=case, reason=str(exc))
            ok = False
            if interrupted:
                break
    sys.exit(int(not ok))
