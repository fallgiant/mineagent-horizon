"""Optional, passive End witness for new managed fresh attempts.

Set MINEAGENT_END_TRACE=1 before launching credits_lab or credits_streak.
Each end-trace.jsonl is supplementary. Neither gaps nor errors can certify
or invalidate credits. The normal input audit and save checks remain required.
Status reports client-visible fight data. A health drop is not a damage-source
receipt. Podium observations follow the status read, bounded by the next tick
sample. Inventory is sampled separately, without reading player input.
"""
import json
import math
import os
import time

END = "minecraft:the_end"
FILE = "end-trace.jsonl"
WINDOW = (3,5,6,7)
MAX_FRAMES = 24000


def bed_count(items):
    return sum(n for item,n in items.items() if item.endswith("_bed"))


def podium(control, y):
    cells = control("blocks", -5,y-5,-5,5,y+5,5,timeout=1)["blocks"]
    # An empty or unloaded scan does not prove that a bed disappeared.
    if not any(x==z==0 and state.split("[")[0]=="minecraft:bedrock"
               for x,_,z,state in cells):
        return None
    return sorted([x,h,z,state] for x,h,z,state in cells
                  if state.split("[")[0].endswith("_bed"))


def frame(control, previous, inventory_due):
    began = time.monotonic()
    status = control("status",timeout=1)
    server = status["server"]
    if (status["dimension"] != END or status["creative"] or server["address"]!="local"
            or server["players"] != [server["name"]] or status["screen"]!="playing"):
        return None
    tick = status["ticks"]
    fight = status["fight"]
    boss = fight.get("dragon") or {}
    player = status["player"]
    x,y,z = map(math.floor,player["position"])
    phase = boss.get("phase")
    previous = previous or {}
    gap = tick-previous["tick"] if "tick" in previous else None
    if gap is not None and gap < 0:
        raise ValueError("tick_reset")
    hp = boss.get("health")
    change = None
    if (boss.get("id") is not None and boss["id"]==previous.get("boss")
            and hp is not None and previous.get("hp") is not None):
        change = hp-previous["hp"]
    beds = None
    near = max(abs(x),abs(z))<=9
    if near and (phase in WINDOW or previous.get("beds")):
        beds = podium(control,y)
    inventory = bed_count(control("inventory",timeout=1)["counts"]) if inventory_due else None
    return dict(event="fight", tick=tick, gapTicks=gap, phase=phase,
                readMillis=round((time.monotonic()-began)*1000,2),
                boss=boss.get("id"), hp=hp, hpDelta=change, dying=boss.get("death_time"),
                killed=fight.get("killed"), reportedCrystals=fight.get("alive_crystals"),
                visibleCrystals=sorted(c["id"] for c in fight["crystal_list"]),
                playerHP=player["health"], pos=[x,y,z], beds=beds, carriedBeds=inventory)


class Observer:
    """Use only the existing sleep interval. No worker thread or pending reads."""
    def __init__(self, directory, world, instance, epoch, start, control):
        self.enabled = directory is not None and os.environ.get("MINEAGENT_END_TRACE")=="1"
        self.directory = directory
        self.header = dict(event="header",schema=1,world=world,instance=instance,epoch=epoch)
        self.start, self.control = start, control
        self.file = self.previous = None
        self.frames = self.failures = 0
        self.inventory_due = 0.

    def write(self, row):
        self.file.write(json.dumps(dict(row,seconds=round(time.monotonic()-self.start,4)),
                                   separators=(",",":"), allow_nan=False)+"\n")

    def pause(self, state, campaign):
        if not self.enabled or state.get("dimension") != END or state.get("screen") != "playing":
            self.previous = None
            time.sleep(1)
            return
        until = time.monotonic()+1
        try:
            if self.file is None:
                self.file = (self.directory/FILE).open("x",buffering=1)
                self.write(self.header)
            c = campaign.get("dragonCycle") or {}
            self.write(dict(event="native", guardTick=state.get("ticks"), phase=campaign.get("dragonPhase"),
                            usePhase=c.get("phase"),
                            **{k:c.get(k) for k in ("placed","uses","confirmed","beforePerch","firstPerch",
                               "bossBefore","bossAfter","bossDamage","useTick","perchSeen","terminal")}))
            while time.monotonic() < until-.015:
                if self.frames >= MAX_FRAMES:
                    self.close("frame_limit")
                    break
                now = time.monotonic()
                due = now >= self.inventory_due
                row = frame(self.control,self.previous,due)
                if row is None:
                    self.write(dict(event="gap",reason="not_playing_in_solo_end"))
                    self.previous = None
                    break
                if due:
                    self.inventory_due = now+1
                if (row["gapTicks"] != 0 or row["beds"] != self.previous["beds"]
                        or row["hp"] != self.previous["hp"] or due):
                    self.write(row)
                    self.frames += 1
                    self.previous = row
                interval = .095 if row["phase"] in WINDOW else .24
                time.sleep(max(0,min(until,now+interval)-time.monotonic()))
        except Exception as exc:
            # No raw control replies or exception text in the trace.
            self.failures += 1
            self.previous = None
            try:
                self.write(dict(event="gap",reason=type(exc).__name__))
            except Exception:
                self.enabled = False
            if not self.enabled or self.failures >= 3:
                self.close("read_failure")
        time.sleep(max(0,until-time.monotonic()))

    def close(self, reason="loop_exit"):
        self.enabled = False
        if self.file is not None:
            try:
                self.write(dict(event="end",frames=self.frames,failures=self.failures,reason=reason))
            except Exception:
                pass
            try:
                self.file.close()
            except Exception:
                pass
            self.file = None


def pair(blocks):
    if not blocks or len(blocks)!=2:
        return False
    a,b = blocks
    return (a[1]==b[1] and abs(a[0]-b[0])+abs(a[2]-b[2])==1
            and a[3].split("[")[0]==b[3].split("[")[0] and a[3].split("[")[0].endswith("_bed")
            and (("part=head" in a[3] and "part=foot" in b[3])
                 or ("part=head" in b[3] and "part=foot" in a[3])))


def review(rows, world, instance):
    """Return observations, never a damage-source or eligibility verdict."""
    header = rows[0]
    if (header["event"]!="header" or header["schema"]!=1 or not header["epoch"]
            or header["world"]!=world or header["instance"]!=instance):
        raise ValueError("wrong_trace_identity")
    end = rows[-1]
    if end["event"]!="end" or end["reason"]!="loop_exit" or end["failures"]!=0:
        raise ValueError("incomplete_trace")
    previous = None
    max_gap = 0
    gaps = frames = 0
    observed = []
    native = []
    seen = set()
    last_time = -1
    for r in rows[1:-1]:
        if not math.isfinite(r["seconds"]) or r["seconds"]<last_time:
            raise ValueError("invalid_clock")
        last_time = r["seconds"]
        if r["event"]=="native":
            if not native or native[-1]["confirmed"]!=r["confirmed"]:
                native.append({k:r[k] for k in ("guardTick","confirmed","uses","useTick","usePhase")})
            continue
        if r["event"]!="fight":
            raise ValueError("missing_observation")
        frames += 1
        seen.update(r["visibleCrystals"])
        if previous:
            gap = r["tick"]-previous["tick"]
            if gap < 0 or r["gapTicks"] not in (None,gap):
                raise ValueError("invalid_tick_gap")
            max_gap = max(max_gap,gap)
            if gap>8 or r["gapTicks"] is None:
                gaps += 1
            elif (gap>0 and r["boss"] is not None and previous["boss"]==r["boss"]
                  and r["hp"] is not None and previous["hp"] is not None
                  and previous["phase"] in WINDOW and r["hp"]<previous["hp"]
                  and pair(previous["beds"]) and r["beds"]==[]):
                observed.append(dict(fromTick=previous["tick"],toTick=r["tick"],
                                     fromPhase=previous["phase"],toPhase=r["phase"],
                                     hpBefore=previous["hp"],hpAfter=r["hp"]))
        previous = r
    if not frames or frames != end["frames"] or frames>MAX_FRAMES:
        raise ValueError("invalid_frame_count")
    return dict(status="gaps" if gaps else "recorded",frames=frames, overEightOrInterrupted=gaps,
                maxGapTicks=max_gap, visibleCrystalIds=len(seen-{0}), nativeSnapshots=native,
                bedLossWithHpDrop=observed)
