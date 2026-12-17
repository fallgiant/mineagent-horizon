"""Supplied round trip, not credits evidence. Requires disposable lab-2.

eval "$(agentdesk env)"
python3 -B tools/qa/bounded.py --mib 2336 --seconds 300 -- python3 -B -u tools/qa/hungry_return_lab.py VERSION

The campaign starts empty in the Overworld. A finite Hunger effect applied
before handoff consumes the remaining food buffer after portal entry. The
portal milestone and credits milestone run in one campaign, with no target
coordinates, commands or further effects supplied while it plays.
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

import field
import mq
from field import check
from field_lab import NAME, lab, session
from nether_arrival_lab import Arrival, GATE, NETHER, OVER, Y, aperture, audit, emit, run, scan
from scenarios import server_food

TRIP = ((OVER, NETHER), (NETHER, OVER))
STAGES = [dict(goal=g, freshWorld=True, allowBreak=False, allowPlace=False) for g in ("portal", "credits")]
POLICY = dict(stages=STAGES, seconds=90, autoRespawn=False, autoShelter=False)
PULSE = "effect give @s minecraft:hunger 14 12 true"


def verify(rows, changes, events):
    first, last = rows[0], rows[-1]
    check(len(changes) == 2 and changes[0] < changes[1], "Expected two audited transitions")
    check(first["dim"] == last["dim"] == OVER and first["food"] == 18 and first["effect"] > 0
          and first["pos"] == [0,Y,4] and tuple(last["pos"]) in GATE and last["stage"] == 1,
          "Invalid supplied start or final landing")
    check([e["id"] for e in events] == list(range(first["cursor"]+1, last["cursor"]+1))
          and all(e["type"] not in ("player_died","player_hurt","disconnected","world_left",
                                    "damage_taken","block_mined","block_placed") for e in events),
          "Missing or unsafe native history")
    lifecycle = [e for e in events if e["type"] in ("campaign_started","campaign_checkpoint","campaign_ended")]
    check([e["type"] for e in lifecycle] == ["campaign_started","campaign_checkpoint"]
          and lifecycle[1]["data"]["dimension"] == NETHER and lifecycle[1]["data"]["goal"] == "portal"
          and lifecycle[1]["data"]["stage"] == 0, "Not one verified portal campaign")
    prev, crossings, contact, outside, intent = first, [], None, None, None
    for r in rows:
        t, p = r["tick"], tuple(r["pos"])
        dt = t-prev["tick"]
        check(0 <= dt <= 30 and r["cursor"] >= prev["cursor"] and r["hp"] == 20
              and not r["inventory"] and 0 < r["food"] <= prev["food"]
              and 0 <= r["effect"] <= prev["effect"] and p[1] == Y
              and r["stage"] in (0,1) and r["stage"] >= prev["stage"],
              "Hunger, kit, stage, health or sample discontinuity")
        if r["dim"] != prev["dim"]:
            check(len(crossings) < 2 and (prev["dim"], r["dim"]) == TRIP[len(crossings)]
                  and tuple(prev["pos"]) in GATE and p in GATE and contact is not None
                  and prev["tick"] - contact >= 12, "Missing sustained aperture contact")
            crossings.append(t)
            contact = None
        else:
            check(math.dist(prev["pos"],p) <= 1.5+.5*dt, "Discontinuous movement")
        if r["dim"] == NETHER:
            if p not in GATE and outside is None:
                outside = t
            if r["strategy"] == "return_for_food" and intent is None:
                check(outside is not None and r["food"] <= 14 and r["stage"] == 1,
                      "Return not initiated by hungry credits campaign")
                intent = t
        contact = (t if contact is None else contact) if p in GATE else None
        prev = r
    check(len(crossings) == 2 and outside is not None and intent is not None
          and crossings[0] <= outside <= intent < crossings[1] and last["food"] <= 14
          and last["effect"] == 0, "No hungry autonomous return after departure")
    return dict(entryTick=crossings[0], outsideTick=outside, foodReturnTick=intent,
                returnTick=crossings[1], food=last["food"], transitions=changes,
                emptyInventory=True, preHandoffEffect=PULSE)


class Hungry(Arrival):
    def prepare(self):
        session(self.proc,self.epoch)
        field.reset()
        self.command("gamerule minecraft:spawn_mobs false",OVER)
        self.command("gamemode spectator @s",OVER)
        self.command(f"tp @s 0.5 {Y} 4.5",OVER)
        for dim in (OVER,NETHER):
            if dim == NETHER:
                self.transfer(OVER,NETHER,f"0.5 {Y} 4.5")
            self.command(f"fill -8 {Y-1} -8 8 {Y+5} 8 blackstone hollow",dim)
            self.command("kill @e[type=minecraft:item,distance=..20]",dim)
            self.frame(dim)
        self.transfer(NETHER,OVER,f"0.5 {Y} 4.5")
        self.command("gamemode survival @s",OVER)
        self.command("clear @s",OVER)
        self.command("difficulty normal",OVER)
        self.command("difficulty",OVER,"The difficulty is Normal")
        self.command("effect give @s minecraft:hunger 35 59 true",OVER)
        field.until("18 food",field.player,lambda p:p["food"] <= 18,35)
        self.command("effect clear @s",OVER)
        server_food(18)
        field.inventory({})
        check(mq.call("agent.progression", **STAGES[0])["next"]["kind"] == "enter_portal",
              "Portal milestone unavailable")
        self.command(PULSE,OVER)
        field.ticks(2)

    def sample(self, running):
        check(not self.cancelled() and lab.owns_control(self.proc,NAME),"Lost disposable client")
        host = mq.ctl("state")
        server = mq.ctl("status")["server"]
        b = mq.call("mineagent.bridge_status")
        dim = host["dimension"]
        check(host["world"]=="FleetLab" and server["address"]=="local"
              and server["players"]==[server["name"]]==["CourseQA2"] and dim in (OVER,NETHER)
              and b["instance"]==NAME and b["epoch"]==self.epoch,"Invalid session")
        if not b["inWorld"] or not host.get("player") or server["dimension"]!=dim:
            return None
        status=mq.call("agent.campaign_status")
        check(b["player"]=="CourseQA2" and host["gamemode"]=="survival" and not host["paused"]
              and status["active"] is running and (not running or not status["creativeSeen"]
              and status["respawns"]==0 and status["stageCount"]==2 and not status["skippedStages"]),
              "Campaign stopped or left solo survival")
        if host["screen"]!="playing" or running and status["dimension"]!=dim:
            return None
        inv=mq.ctl("inventory")
        p=host["player"]
        effects=p["effects"]
        check(inv["carried"] is None and (not effects or len(effects)==1
              and effects[0]["amplifier"]==12 and str(effects[0]["id"]).split(":")[-1]=="hunger"),
              "Unexpected held item or effect")
        return dict(tick=host["ticks"],dim=dim,pos=p["block_pos"],cursor=b["cursor"],
                    inventory=inv["counts"],hp=p["health"],food=p["food"],
                    effect=effects[0]["duration_ticks"] if effects else 0,
                    stage=status["stage"] if running else 0,
                    strategy=(status.get("lastResult") or {}).get("strategy"))

    def execute(self):
        self.prepare()
        cursors={k:mq.ctl(k)["last"] for k in ("events","input-log")}
        start=self.sample(False)
        check(start is not None,"Unavailable initial observation")
        rows,changes,events=[start],[],[]
        after=start["cursor"]
        emit("prepared",epoch=self.epoch,policy=POLICY,pulse=PULSE,**start)
        self.playing=True
        check(mq.call("agent.campaign_start",**POLICY)["active"],"Campaign refused")
        deadline=time.monotonic()+80
        while time.monotonic()<deadline:
            time.sleep(.06)
            row=self.sample(True)
            audit(cursors,changes,itinerary=TRIP)
            if not row:
                continue
            rows.append(row)
            emit("sample",**row)
            done=len(changes)==2 and row["dim"]==OVER
            if row["cursor"]-after>=64 or done:
                page=mq.call("agent.wait",after=after,all=True,limit=128)
                check(page["epoch"]==self.epoch and not page["truncated"] and page["cursor"]>=row["cursor"],
                      "Incomplete bridge history")
                events.extend(e for e in page["events"] if e["id"]<=row["cursor"])
                after=row["cursor"]
            if done:
                break
        else:
            raise RuntimeError("Timed out without return")
        check(not mq.call("agent.campaign_cancel")["active"],"Campaign still active")
        audit(cursors,changes,itinerary=TRIP)
        proof=verify(rows,changes,events)
        self.playing=False
        session(self.proc,self.epoch)
        check(set(aperture(scan(-1,Y-1,0,2,Y+3,0))["gate"])==GATE,"Destination frame changed")
        server_food(rows[-1]["food"])
        field.inventory({})
        return proof


if __name__=="__main__":
    os.umask(0o077)
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    interrupted=False

    def cancel(*_):
        global interrupted
        interrupted=True

    for sig in (signal.SIGTERM,signal.SIGINT,signal.SIGHUP):
        signal.signal(sig,cancel)
    try:
        print(json.dumps(run(parser.parse_args().version,lambda:interrupted,
                             trial_fn=lambda *a:Hungry(*a,1).execute())),flush=True)
    except Exception as exc:
        emit("verdict",passed=False,reason=str(exc))
        sys.exit(1)
