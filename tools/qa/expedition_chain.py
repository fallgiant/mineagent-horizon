"""Guarded FleetLab milestones. Never score these supplied setups as credits."""
import time
import field
from field import X,Y,Z,guard,call,check,cmd,counts,expect,supply,ticks,server_items,player,ctl

def execute(log, stage, item, amount, seconds):
    guard()
    server_items(item,0)
    start = call("agent.campaign_start", stages=[stage], seconds=seconds, maxAttempts=45)
    check(start.get("active"),start)
    changes = log["changes"] = []
    deadline = time.monotonic()+seconds
    try:
        while time.monotonic()<deadline:
            state = call("agent.campaign_status")
            last = state.get("lastResult") or {}
            next_step = (state.get("mission") or {}).get("next") or {}
            mark = [state["phase"],state["steps"],last.get("action"),last.get("strategy"),
                    next_step.get("kind"),last.get("phase")]
            if not changes or changes[-1][0]!=mark:
                changes.append([mark,player()["block_pos"],counts()])
            if not state["active"] or (item=="obsidian" and counts().get(item,0)>=amount):
                break
            time.sleep(.2)
        guard()
        log["final"] = counts()
        if item=="iron_pickaxe":
            check(state.get("complete") and not state["active"],state)
        check(log["final"].get(item,0)>=amount, state)
        server_items(item,log["final"][item])
    finally:
        guard()
        call("agent.campaign_cancel")
        ticks()

def pool(log):
    supply(diamond_pickaxe=1,bucket=1)
    try:
        cmd(f"fill {X-3} {Y-2} {Z-2} {X+6} {Y-2} {Z+2} stone")
        cmd(f"setblock {X-2} {Y-1} {Z} water")
        cmd(f"fill {X+3} {Y-1} {Z-1} {X+5} {Y-1} {Z+1} lava")
        ticks()
        expect((X-2,Y-1,Z),"water")
        expect((X+3,Y-1,Z),"lava")
        execute(log,dict(goal="portal",allowBreak=True,allowPlace=True),"obsidian",1,90)
        server_items("water_bucket",1)
        check(player()["health"]==20,player())
    finally:
        guard()
        cmd(f"fill {X-3} {Y-1} {Z-2} {X+6} {Y-1} {Z+2} smooth_stone")
        cmd(f"fill {X-3} {Y-2} {Z-2} {X+6} {Y-2} {Z+2} air")
        cmd(f"fill {X-8} {Y} {Z-8} {X+8} {Y} {Z+8} air replace water")

def iron(log):
    supply(stone_pickaxe=1,crafting_table=1,stick=2,coal=1,cobblestone=8)
    cmd(f"fill {X+2} {Y} {Z-1} {X+2} {Y} {Z+1} iron_ore")
    ticks()
    execute(log,dict(goal="resource",item="iron_pickaxe",allowBreak=True),"iron_pickaxe",1,120)
    server_items("crafting_table",1)
    server_items("furnace",1)

def transit(log):
    """Score entry before post-test cleanup returns the local test player."""
    guard()
    supply(obsidian=10,cobblestone=12,flint_and_steel=1)
    cross(log, Y, 90)


def lake(log, dx, dz, *, depth=1, replenish=False, buckets=1, craft=False, blocks=40, terrain=None):
    """A separate elevated, bounded lab plane. No loose obsidian or diamond tools."""
    guard()
    y = Y + 32
    left = (X-17,y-2-depth,Z-17)
    right = (X+17,y+8,Z+17)
    # A continuous rim contains runoff on failed attempts.
    cmd(f"fill {field.xyz(left)} {field.xyz(right)} glass hollow")
    try:
        cmd(f"fill {X-16} {y-1-depth} {Z-16} {X+16} {y-1} {Z+16} stone")
        start = (X+2*dx-2*dz,y-depth,Z+2*dz-2*dx)
        end = (X+5*dx+2*dz,y-1,Z+5*dz+2*dx)
        cmd(f"fill {field.xyz(start)} {field.xyz(end)} lava")
        if terrain == "grass":
            cmd(f"setblock {X-7} {y-1} {Z-1} grass_block")
            cmd(f"setblock {X-7} {y} {Z-1} short_grass")
            expect((X-7,y,Z-1),"short_grass")
        elif terrain == "reuse":
            cmd(f"setblock {X-4} {y} {Z} andesite")
            cmd(f"setblock {X-7} {y} {Z+2} dirt")
            expect((X-4,y,Z),"andesite")
            expect((X-7,y,Z+2),"dirt")
        elif terrain == "slope":
            cmd(f"fill {X-12} {y} {Z-5} {X-4} {y} {Z+5} stone")
            cmd(f"setblock {X-4} {y+1} {Z} andesite")
            expect((X-4,y+1,Z),"andesite")
        if replenish:
            cmd(f"setblock {X-2*dx} {y-1} {Z-2*dz} water")
        field.tp(X,y,Z)
        ticks()
        check(player()["block_pos"]==[X,y,Z],player())
        expect((X+2*dx,y-1,Z+2*dz),"lava")
        kit={"bucket":2} if replenish else {"water_bucket":1,"bucket":buckets}
        if craft:
            kit.update(iron_ingot=6,crafting_table=1)
        supply(cobblestone=blocks,iron_pickaxe=1,flint_and_steel=1,bread=5,**kit)
        log["initial"]=counts()
        cross(log,y,320)
        if blocks <= 20:
            plan=log.get("castPlan") or {}
            check(plan.get("lightMould") is True and plan.get("blocksNeeded")==blocks,plan)
            server_items("cobblestone",0)
        if terrain == "reuse":
            expect((X-4,y,Z),"andesite")
            expect((X-7,y,Z+2),"dirt")
        if terrain == "grass":
            expect((X-7,y,Z-1),"cobblestone")
        if terrain == "slope":
            expect((X-4,y+1,Z),"andesite")
            # Reject a raised site whose downhill runoff reaches the lava.
            check(min(p[1] for p in log["gate"])==y+1, log["gate"])
            pool=ctl("blocks",X+2,y-1,Z-2,X+5,y-1,Z+2)["counts"]
            check(not pool.get("minecraft:obsidian"),pool)
        log["final"]=counts()
        server_items("water_bucket",1)
        server_items("bucket",3 if craft else buckets)
        if craft:
            server_items("iron_ingot",0)
            server_items("crafting_table",1)
    finally:
        guard()
        field.tp(X,Y,Z)
        ticks()
        cmd(f"fill {field.xyz(left)} {field.xyz(right)} air")


def dungeon_exit(log):
    """A rising mining route must bypass the intact dungeon floor."""
    supply(stone_pickaxe=1)
    field.tp(X+7,Y,Z)
    ticks()
    try:
        cmd(f"fill {X-6} {Y} {Z-6} {X+6} {Y+3} {Z+6} stone")
        cmd(f"fill {X-2} {Y+2} {Z-2} {X+2} {Y+2} {Z+2} mossy_cobblestone")
        cmd(f"fill {X} {Y} {Z} {X} {Y+1} {Z} air")
        for x,z in [(5,0),(-5,0),(0,5),(0,-5)]:
            cmd(f"setblock {X+x} {Y+4} {Z+z} oak_log")
        field.tp(X,Y,Z)
        ticks()
        stage=dict(goal="resource",item="oak_log",count=1,freshWorld=True,allowBreak=True,allowPlace=False)
        execute(log,stage,"oak_log",1,90)
        check(player()["health"]==20,player())
        floor=ctl("blocks",X-2,Y+2,Z-2,X+2,Y+2,Z+2)["blocks"]
        check(sum(p[3]=="minecraft:mossy_cobblestone" for p in floor)==25,"damaged floor")
    finally:
        guard()
        field.tp(X+7,Y,Z)
        ticks()
        cmd(f"fill {X-6} {Y} {Z-6} {X+6} {Y+4} {Z+6} air")


def swim_workshop(log):
    """A submerged start must reach dry land before placing a furnace."""
    supply(furnace=1,coal=1,raw_iron=1,stone_pickaxe=1)
    y=Y+4
    try:
        field.tp(X+7,Y,Z)
        ticks()
        cmd(f"fill {X-6} {Y} {Z-6} {X+6} {y-1} {Z+6} stone")
        cmd(f"fill {X-4} {Y} {Z-4} {X+4} {y-1} {Z+4} water")
        field.tp(X,Y,Z)
        ticks()
        stage=dict(goal="iron", count=1, freshWorld=True, allowPlace=True, allowBreak=True)
        execute(log,stage,"iron_ingot",1,65)
        check(any(mark[0]=="swimming_ashore" for mark,_,_ in log["changes"]), "no swim")
        check(player()["block_pos"][1]==y and player()["health"]==20,player())
        server_items("furnace",1)
    finally:
        guard()
        field.tp(X+7,Y,Z)
        ticks()
        cmd(f"fill {X-6} {Y} {Z-6} {X+6} {y-1} {Z+6} air")


def pocket(log):
    """Reproduce the trapped stone-pickaxe job from the dark forest run."""
    supply(wooden_pickaxe=1, crafting_table=1, cobblestone=3, stick=2)
    field.tp(X+5,Y,Z)
    ticks()
    cmd(f"fill {X-3} {Y} {Z-3} {X+3} {Y+3} {Z+3} stone")
    cmd(f"setblock {X} {Y} {Z} gravel")
    cmd(f"fill {X} {Y+1} {Z} {X} {Y+2} {Z} air")
    field.tp(X,Y+1,Z)
    ticks()
    stage = dict(goal="resource",item="stone_pickaxe",count=1,allowPlace=True,allowBreak=True)
    execute(log,stage,"stone_pickaxe",1,60)
    check(any(mark[3]=="cut_workshop" for mark,_,_ in log["changes"]), "no workshop cut")
    server_items("crafting_table",1)
    for x in range(-1,2):
        for z in range(-1,2):
            expect((X+x,Y-1,Z+z),"smooth_stone")
    cells=ctl("blocks",X-3,Y,Z-3,X+3,Y+3,Z+3)["blocks"]
    expect((X,Y,Z),"gravel")
    removed = 7*7*4 - 3 - sum(p[3]=="minecraft:stone" for p in cells)
    log["excavated"] = removed
    check(removed in (2,4),("unexpected excavation",removed))


def recycle(log):
    """One gravel item and no natural gravel. Verify the actual random drop."""
    supply(gravel=1)
    stage = dict(goal="resource", item="flint", count=1, allowBreak=True, allowPlace=True)
    execute(log, stage, "flint", 1, 150)
    check(any(mark[0]=="recycling_gravel" for mark,_,_ in log["changes"]), "no recycle phase")
    check(log["final"] == {"flint":1}, log["final"])
    server_items("gravel",0)


def bootstrap(log, rotation=0):
    """Empty inventory on a prepared resource field. No ingredient grants."""
    guard()
    y = Y+32
    low = (X-17, y-5, Z-17)
    high = (X+17, y+8, Z+17)
    cmd(f"fill {field.xyz(low)} {field.xyz(high)} glass hollow")
    try:
        log["quarterTurns"]=rotation
        def fill(x1,y1,z1,x2,y2,z2,block):
            for _ in range(rotation):
                x1,z1,x2,z2=-z1,x1,-z2,x2
            cmd(f"fill {X+x1} {y+y1} {Z+z1} {X+x2} {y+y2} {Z+z2} {block}")
        fill(-16,-4,-16,16,-1,16,"stone")
        fill(3,-1,-2,7,-1,2,"lava")
        fill(0,-1,4,2,-1,6,"water")
        fill(-4,0,-3,-2,1,-2,"iron_ore")
        fill(-4,0,-4,-2,1,-4,"coal_ore")
        fill(-4,0,2,-2,0,3,"oak_log")
        fill(-4,1,2,-2,1,3,"oak_log")
        fill(-1,0,-5,4,1,-4,"gravel")
        fill(-3,0,-1,-1,1,-1,"stone")
        field.tp(X,y,Z)
        ticks()
        check(player()["block_pos"]==[X,y,Z],player())
        log["initial"]=counts()
        check(not log["initial"], "expected an empty inventory")
        cross(log,y,900,fresh=True)
        log["final"]=counts()
        server_items("flint_and_steel",1)
    finally:
        guard()
        field.tp(X,Y,Z)
        ticks()
        cmd(f"fill {field.xyz(low)} {field.xyz(high)} air")


def cross(log,y,limit,*,fresh=False):
    epoch=call("mineagent.bridge_status")["epoch"]
    cursor=ctl("events")["last"]
    began=time.monotonic()
    started_tick=ctl("state")["ticks"]
    start=call("agent.campaign_start",goal="portal",allowBreak=True,allowPlace=True,seconds=limit,freshWorld=fresh)
    check(start.get("active"),start)
    changes=log["changes"]=[]
    try:
        deadline=began+limit-2
        while time.monotonic()<deadline:
            c=call("agent.campaign_status")
            st=ctl("state")
            last=c.get("lastResult") or {}
            plan=last.get("next") or {}
            if plan.get("kind")=="speedcast" and "castPlan" not in log:
                log["castPlan"]=plan
            mark=[c.get("phase"),last.get("action"),st.get("dimension"),(st.get("player") or {}).get("block_pos")]
            if not changes or changes[-1]!=mark:
                changes.append(mark)
            if st.get("dimension")=="minecraft:overworld" and st.get("player") and "ignitionSeconds" not in log:
                cells=ctl("blocks",X-16,y-1,Z-16,X+16,y+7,Z+16)["blocks"]
                gate=[p[:3] for p in cells if p[3].startswith("minecraft:nether_portal")]
                if gate:
                    log.update(gate=gate,ignitionSeconds=round(time.monotonic()-began,3),
                               ignitionTicks=st["ticks"]-started_tick)
                    check(len(gate)==6,gate)
                    bottom=min(p[1] for p in gate)
                    x0=min(p[0] for p in gate)
                    z0=min(p[2] for p in gate)
                    dx=int(any(p[0]!=x0 for p in gate))
                    dz=1-dx
                    frame=[[x0+x*dx,bottom+h,z0+x*dz]
                           for x in (-1,0,1,2)
                           for h in ((0,1,2) if x in (-1,2) else (-1,3))]
                    obsidian={tuple(p[:3]) for p in cells if p[3]=="minecraft:obsidian"}
                    check(all(tuple(p) in obsidian for p in frame),("incomplete frame",gate,obsidian))
                    log["frame"]=frame
                    for pos in gate:
                        expect(pos,"nether_portal")
            if st.get("dimension")=="minecraft:the_nether" and c.get("complete"):
                log["entrySeconds"]=round(time.monotonic()-began,3)
                check("ignitionSeconds" in log, "no lit aperture witnessed")
                if y!=Y:
                    check(st["player"]["health"]==20,st["player"])
                    check(any(m[0]=="speedcasting" for m in changes), "direct casting never ran")
                check(st["gamemode"]=="survival" and st["player"]["health"]>0,st)
                events=ctl("events","--since",cursor)["events"]
                log["dimensions"]=[e for e in events if e["event"]=="dimension"]
                check(any(e.get("to")=="minecraft:the_nether" for e in log["dimensions"]),log["dimensions"])
                return
            if c.get("active")==False:
                break
            time.sleep(.3)
        log.update(last=c,nav=call("baritone.get_status"))
        raise RuntimeError("portal transit was not confirmed")
    finally:
        st=field.until("dimension settled",lambda:ctl("state"),lambda s:s.get("screen")=="playing",30)
        srv=ctl("status")["server"]
        check(st["world"]=="FleetLab" and srv["address"]=="local" and srv["players"]==[srv["name"]]
              and call("mineagent.bridge_status")["epoch"]==epoch,"changed client")
        call("agent.campaign_cancel")
        if st["dimension"]=="minecraft:the_nether":
            cmd(f"execute in minecraft:overworld run tp @s {X+.5} {Y} {Z+.5}")
            field.until("return",lambda:ctl("state"),lambda s:s.get("dimension")=="minecraft:overworld",20)
        guard()
        if y==Y:
            cmd(f"fill {X-7} {Y} {Z-7} {X+7} {Y+6} {Z+7} air")


def frame(log):
    # Observe a lit portal before the bot is allowed to travel through it.
    supply(obsidian=10, cobblestone=12,flint_and_steel=1)
    staged=dict(goal="portal",allowBreak=True,allowPlace=True)
    check(call("agent.campaign_start",stages=[staged],seconds=120).get("active"),"start")
    changes=log["changes"]=[]
    deadline=time.monotonic()+110
    try:
        while time.monotonic()<deadline:
            st=call("agent.campaign_status")
            nav=call("baritone.get_status")
            last=st.get("lastResult") or {}
            builder=nav.get("builder") or {}
            mark=[st["phase"],last.get("action"),builder.get("phase"),counts().get("obsidian",0),player()["block_pos"]]
            if not changes or changes[-1]!=mark:
                changes.append(mark)
            cells=ctl("blocks",X-7,Y,Z-7,X+7,Y+6,Z+7)["blocks"]
            gate=[p[:3] for p in cells if p[3].startswith("minecraft:nether_portal")]
            if gate:
                call("agent.campaign_cancel")
                log["gate"]=gate
                check(len(gate)==6,gate)
                for pos in gate:
                    expect(pos,"nether_portal")
                server_items("obsidian",0)
                return
            if not st["active"]:
                break
            time.sleep(.2)
        log.update(last=st,nav=nav)
        raise RuntimeError("no verified portal")
    finally:
        guard()
        call("agent.campaign_cancel")
        cmd(f"fill {X-7} {Y} {Z-7} {X+7} {Y+6} {Z+7} air")


if __name__=="__main__":
    field.CASES={"dungeon_exit":dungeon_exit,"swim_workshop":swim_workshop,"pocket":pocket,"recycle":recycle,"bootstrap":bootstrap,"pool":pool,"iron":iron,"frame":frame,"transit":transit}
    for turn in range(1,4):
        field.CASES[f"bootstrap_{turn}"]=lambda log,q=turn: bootstrap(log,q)
    for name,dx,dz in [("east",1,0),("west",-1,0),("north",0,-1),("south",0,1)]:
        field.CASES["lake_"+name]=lambda log,dx=dx,dz=dz: lake(log,dx,dz)
        field.CASES["batch_"+name]=lambda log,dx=dx,dz=dz: lake(log,dx,dz,buckets=3)
    field.CASES["batch_craft"]=lambda log: lake(log,1,0,craft=True)
    field.CASES["lake_light_reuse"]=lambda log: lake(log,1,0,buckets=3,blocks=18,terrain="reuse")
    field.CASES["lake_light_slope"]=lambda log: lake(log,1,0,buckets=3,blocks=20,terrain="slope")
    field.CASES["lake_light_grass"]=lambda log: lake(log,1,0,buckets=3,blocks=20,terrain="grass")
    field.CASES["lake_light"]=lambda log: lake(log,1,0,buckets=3,blocks=20)
    field.CASES["lake_light_north"]=lambda log: lake(log,0,-1,buckets=3,blocks=20)
    field.CASES["lake_batch"]=lambda log: lake(log,1,0,buckets=3)
    field.CASES["batch_deep"]=lambda log: lake(log,1,0,depth=3,buckets=3)
    field.CASES["lake_deep"]=lambda log: lake(log,1,0,depth=3)
    field.CASES["lake_refill"]=lambda log: lake(log,0,-1,replenish=True)
    raise SystemExit(field.main())
