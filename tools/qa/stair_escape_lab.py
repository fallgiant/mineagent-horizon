"""Supplied FleetLab regression for a blocked gravel stair in series 5.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/stair_escape_lab.py VERSION

Only the surrounding stone and four ore patches are synthetic. Terrain
within six blocks horizontally and six below to four above is a translated
replay of credits7-s5-stair.json. Supplies and tools are fresh.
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
from field import X, Z, check
import field_lab
from field_lab import NAME, lab
import mq
import qa_incidents
from reserve_lab import GOAL, playing_tick
from rest_lab import audit, emit

Y = 75
ORIGIN = [X, Y, Z]
POLICY = dict(GOAL, seconds=120)
KIT = dict(stone_pickaxe=2, stone_axe=1, furnace=1, crafting_table=1, shield=1,
           iron_ingot=3, stick=2, spruce_log=2, spruce_planks=1, cobblestone=64,
           cooked_mutton=3, coal=2)
AXES = [(1,0),(-1,0),(0,1),(0,-1)]
ORE = {(X+7*dx+i*dz, Y-9, Z+7*dz+i*dx) for dx,dz in AXES for i in (-1,0,1)}
MATERIAL = {".":"air", "s":"stone", "a":"andesite", "d":"dirt", "g":"gravel",
            "c":"coal_ore", "u":"copper_ore", "e":"emerald_ore"}
# Increasing Y. Each group is a Z row with X increasing within the row.
LAYERS = [
    # Y-6
    """sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       sssssssssssss sssssssssssss sssssssssssss sssssssssssus sssssssssssuu
       sssssssssssss ssssssuusssss ssssssuusssss""",
    # Y-5
    """sssssssssssss eesssssssssss esssssssggsss sssssssgggsss ssssssggggsss
       ssssssgggssss sssssggggssss sssssggggssss ssssssgssssss sssssssssssss
       sssssssssssuu ssssssssssssu sssssssssssss""",
    # Y-4
    """sssssssssggss sssssssssggss sccssssggggss scccsssggggss sscccsgggggss
       sssccgggggsss sssssgggggsss sssssggggssss sssssgggsssss sssssssssssse
       sscssssssssss dscsssssssssu dssssssssssss""",
    # Y-3
    """sssssssssggss sssssssssggss sccssssggggss scccsssggggss sscccsgggggss
       sssccgggggsss sssssgggggsss sssssggggssss sssssgggsssss sssssssssssss
       ssccsssssssss dcccsssssssss dccssssssssss""",
    # Y-2
    """sssssssssssss sssssssssssss ssssssssggsss sssssssgggsss ssssssggggsss
       ssssssgggssss sssssggggssss sssssggggssss ssssssgssssss sssssssssssss
       sssssssssssss sssssssssssss ccsssssssssss""",
    # Y-1
    """ssssuuussssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       sssssssssssss sssssssssssss sssssssssssss sssssssssssss sssssssssssss
       ssussssssssss sssssssssssss sssssssssssss""",
    # Y+0
    """ssssuuussssss sssssssssssss ssssssscsssss ssssssccsssss sssssscssssss
       sssssssssssss ssssss.ssssss sssssssssssss sssssssssssss sssssssssssss
       suusssssssccs suusssssssccs ssssssssssccc""",
    # Y+1
    """sssssssssssss sssssssssssss ssssssscsssss ssssccccsssss sssscccssssss
       sssscc.asssss ssssaa.asssss ssssaaaasssss sssaaaaasssss sssaaaaasssss
       ssssaaaassccs sussssssssccs ssssssssssccc""",
    # Y+2
    """ssssssassssss sssssaaasssss sssssaaasssss ssssaacasssss sssaccaaassss
       sssaca..assss sssaaa.aassss sssaaaaaassss ssaaaaaaassss ssaaaaaaassss
       sssaaaaaassss sssaaaaasssss sssaaaaasssss""",
    # Y+3
    """ssssaaaaassss ssssaaaaassss ssssaaaaassss sssaaaaaassss sssaaaaaaasss
       ssaaaa...asss ssaaaaaaaasss ssaaaaaaaasss ssaaaaaaaasss ssaaaaaaaasss
       ssaaaaaaaasss sssaaaaaassss sssaaaaaassss""",
    # Y+4
    """dddsaaa.assss ssssaaaaassss sssaaaaaassss sssaaaaaaasss ssaaaaaaaasss
       ssaaaaa...sss ssaaaaaaaasss ssaaaaaaaasss ssaaaaaaaasss ssaadaaaaasss
       sdadddaaadsss ssaddadddddss ddadddddddddd""",
]


def terrain():
    cells = {}
    for y, layer in enumerate(LAYERS, Y-6):
        for z, row in enumerate(layer.split(), Z-6):
            for x, letter in enumerate(row, X-6):
                cells[x,y,z] = MATERIAL[letter]
    return cells


def setup(proc, epoch, cancelled):
    field_lab.session(proc,epoch)
    field.reset()
    playing_tick(proc,epoch,cancelled)
    # Work well below the reset platform and inside a solid envelope.
    field.cmd(f"fill {X-15} {Y-15} {Z-15} {X+15} {Y+10} {Z+15} stone")
    cells = terrain()
    for y in range(Y-6,Y+5):
        playing_tick(proc,epoch,cancelled)
        for z in range(Z-6,Z+7):
            x = X-6
            while x <= X+6:
                material = cells[x,y,z]
                end = x
                while end < X+6 and cells[end+1,y,z] == material:
                    end += 1
                if material != "stone":
                    field.cmd(f"fill {x} {y} {z} {end} {y} {z} {material}")
                x = end+1
    for p in sorted(ORE):
        field.cmd(f"setblock {field.xyz(p)} iron_ore")
    field.ticks()
    # The blocks command omits air. Check the generated solid terrain,
    # including the approach stair, and independently query the server.
    seen = mq.ctl("blocks",X-6,Y-6,Z-6,X+6,Y+4,Z+6)["blocks"]
    actual = {tuple(b[:3]): b[3].split("[")[0].removeprefix("minecraft:") for b in seen}
    check(all(actual.get(p,"air") == name for p,name in cells.items()), "Incomplete terrain replay")
    for p in sorted(ORE):
        field.expect(p,"iron_ore")
    for dx,dz in AXES:
        field.expect((X+dx,Y-2,Z+dz),"gravel")
    field.tp(*ORIGIN)
    field.ticks(10)
    field.supply(**KIT)
    field.server_items("raw_iron",0)
    playing_tick(proc,epoch,cancelled)
    hint = mq.call("agent.progression",pinnedGather=True,**POLICY)["next"]
    check(hint["kind"]=="scout" and "iron_ore" in hint["lookFor"] and hint["nearbyMatches"]==0,
          ("Expected initial iron scout",hint))
    emit("fixture", origin=ORIGIN, cells=len(cells), kit=KIT, policy=POLICY,
         suppliedOre=sorted(ORE), epoch=epoch)


def sample(proc,epoch,cancelled,running):
    tick = playing_tick(proc,epoch,cancelled)
    state = mq.call("game.get_state",entities=False)
    status = mq.call("agent.campaign_status")
    check(state["instance"]==NAME and state["dimension"]==lab.credits.OVERWORLD and state["inWorld"]
          and not state["dead"] and not state["creative"] and status["active"] is running
          and (not running or status["creativeSeen"] is False and status["respawns"]==0),
          "Lost survival campaign")
    last = (status.get("lastResult") or {}) if running else {}
    raw = sum(i["count"] for i in state["inventory"] if i["item"]=="minecraft:raw_iron")
    row = dict(tick=tick, pos=state["block"], hp=state["health"], ground=state["onGround"],
               wet=state["inWater"], air=state["air"], raw=raw, strategy=last.get("strategy"),
               bypass=last.get("gravelBypass"), cursor=state["cursor"])
    emit("sample",**row)
    return row


def verify(rows, epoch, page):
    start,end = rows[0],rows[-1]
    check(start["pos"]==ORIGIN and start["raw"]==0 and start["ground"],"Missing empty pocket start")
    bypass = level = descent = None
    previous = start
    for r in rows:
        x,y,z = r["pos"]
        check(r["hp"]==20 and r["wet"] is False and r["air"]==300
              and abs(x-X)<15 and abs(z-Z)<15 and Y-14<=y<=Y+2
              and 0<=r["tick"]-previous["tick"]<=40 and previous["pos"][1]-y<=2
              and r["cursor"]>=previous["cursor"],"Unsafe or discontinuous escape")
        if r["strategy"]=="cut_return_step" and r["bypass"] is True and y==Y and bypass is None:
            bypass = r["tick"]
        if bypass and r["ground"] and y==Y and r["pos"]!=ORIGIN and not level:
            level = r
        if level and r["ground"] and y<Y and not descent:
            descent = r["tick"]
        previous = r
    check(level and descent and bypass<=level["tick"]<descent<=end["tick"]
          and end["ground"] and end["pos"][1]<=Y-5 and end["raw"]==1, "No proven bypass, descent and pickup")
    events = page["events"]
    check(page["epoch"]==epoch and page["truncated"] is False and page["cursor"]>=end["cursor"]
          and [e["id"] for e in events]==list(range(start["cursor"]+1,page["cursor"]+1))
          and not any(e["type"] in ("player_died","disconnected","block_placed") for e in events),
          "Interrupted campaign or missing history")
    pins = [e for e in events if e["type"]=="mission_step_started" and e["data"].get("tool")=="baritone.mine"]
    mined = [e for e in events if e["type"]=="block_mined" and tuple(e["data"]["pos"]) in ORE]
    check(len(mined)==1 and 1<=len(pins)<=2 and pins[0]["id"]<mined[0]["id"]<=end["cursor"]
          and pins[0]["data"]["observedAt"]==mined[0]["data"]["pos"], "Missing pinned ore receipt")
    # The campaign can already have selected the next ore before the
    # inventory sample arrives. A second break is still a failing trial.
    pending = None
    if len(pins) == 2:
        pending = pins[1]["data"]["observedAt"]
        check(pins[1]["id"] > mined[0]["id"] and tuple(pending) in ORE
              and pending != mined[0]["data"]["pos"], "Invalid next ore target")
    return dict(ore=mined[0]["data"]["pos"], pending=pending, level=level["pos"], end=end["pos"],
                bypassTick=bypass, descentTick=descent, elapsedTicks=end["tick"]-start["tick"])


def trial(proc,epoch,cancelled):
    setup(proc,epoch,cancelled)
    cursors = {key:mq.ctl(key)["last"] for key in ("input-log","events")}
    rows = [sample(proc,epoch,cancelled,False)]
    check(mq.call("agent.campaign_start",**POLICY)["active"] is True,"Campaign refused")
    deadline = time.monotonic()+120
    while time.monotonic()<deadline:
        time.sleep(.1)
        row = sample(proc,epoch,cancelled,True)
        rows.append(row)
        if len(rows)%10==0:
            audit(cursors)
        if row["raw"] and row["ground"]:
            break
    else:
        raise RuntimeError("No verified iron gain before timeout")
    playing_tick(proc,epoch,cancelled)
    check(mq.call("agent.campaign_cancel")["active"] is False,"Campaign remained active")
    field_lab.session(proc,epoch)
    audit(cursors)
    page = mq.call("agent.wait",after=rows[0]["cursor"],all=True,limit=128)
    emit("history", events=[e for e in page["events"] if e["type"] in ("mission_step_started", "block_mined", "mine_failed", "mine_completed")])
    proof = verify(rows,epoch,page)
    field.expect(proof["ore"],"air")
    if proof["pending"]:
        field.expect(proof["pending"],"iron_ore")
    field.server_items("raw_iron",1)
    for p in (ORIGIN,proof["level"]):
        field.expect(p,"air")
        field.expect((p[0],Y-1,p[2]),"stone")
    for dx,dz in AXES:
        field.expect((X+dx,Y-2,Z+dz),"gravel")
    # The old return riser from the capture must remain intact.
    field.expect((X,Y,Z-1),"stone")
    return proof


def run(version, cancelled, *, scenario=None, final_session=None):
    check(field.INSTANCE == mq.INSTANCE == NAME, "Wrong control instance")
    lab.private_display()
    folder = lab.build(version)
    check((lab.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = lab.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe field workspace")
    with tempfile.TemporaryDirectory(prefix="stair-escape-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="stair-escape-", dir="/tmp") as tmp:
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
                proof = (scenario or trial)(proc, epoch, cancelled)
                (final_session or field_lab.session)(proc, epoch)
                mq.call("agent.stop", reason="stair escape complete")
            finally:
                lab.shutdown(proc, NAME)
                qa_incidents.retain(game)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown")
        finally:
            mq.RUN = previous
    return dict(event="verdict", version=version, passed=True, supplied=True, creditsEligible=False, instance=NAME, epoch=epoch, **proof)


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
