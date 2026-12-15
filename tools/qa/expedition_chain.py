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

if __name__=="__main__":
    field.CASES={"pool":pool,"iron":iron}
    raise SystemExit(field.main())
