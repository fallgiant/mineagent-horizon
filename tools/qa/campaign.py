"""FleetLab verification for campaign checkpoints, conditional work and shelter."""
import field
from field import X,Y,Z,call,check,cmd,counts,expect,guard,player,supply,ticks,until,server_items

def run(log,stages,**opts):
    guard()
    result=call('agent.campaign_start',stages=stages,seconds=70,**opts)
    check(result.get('active'),result)
    log['start']=result
    result=until('campaign',lambda:call('agent.campaign_status'),lambda r:not r['active'],75)
    log['result']=result
    return result

def chain(log):
    cmd(f'setblock {X+3} {Y} {Z} birch_log')
    ticks()
    result=run(log,[dict(goal='resource',item='birch_log'),
        dict(goal='resource',item='diamond',when=[dict(kind='inventory',item='apple')]),
        dict(goal='resource',item='birch_planks',count=4),
        dict(goal='route',waypoints=[dict(x=X+4,y=Y,z=Z+3),dict(x=X,y=Y,z=Z)])])
    check(result['complete'] and result['stage']==4 and result['steps']>=4,result)
    check(player()['block_pos']==[X,Y,Z] and counts().get('birch_planks')==4,counts())
    server_items('birch_planks',4)
    expect((X+3,Y,Z),'air')

def floor(log):
    supply(wooden_pickaxe=1)
    cmd(f"setblock {X+2} {Y-2} {Z} smooth_stone")
    cmd(f'setblock {X+2} {Y-1} {Z} stone')
    ticks()
    result=run(log,[dict(goal='resource',item='cobblestone',allowBreak=True)],maxAttempts=1)
    check(result['complete'],result)
    expect((X+2,Y-1,Z),'air')
    expect((X,Y-1,Z),'smooth_stone')
    server_items('cobblestone',1)

def budget(log):
    result=run(log,[dict(goal='resource',item='oak_log')],maxAttempts=1)
    check(not result['complete'] and result['phase']=='attempt_limit',result)

def cancel(log):
    result=call('agent.campaign_start',goal='route',waypoints=[dict(x=X+9,y=Y,z=Z)])
    check(result.get('active'),result)
    ticks(4)
    result=call('agent.campaign_cancel')
    check(result.get('phase')=='cancelled' and not result['active'],result)
    ticks(12)
    p=player()['position']
    ticks(20)
    check(player()['block_pos']==[int(v//1) for v in p],player()['position'])
    log['result']=result

def shelter(log):
    supply(cobblestone=20)
    start=call('baritone.shelter',block='cobblestone',timeoutSeconds=35)
    check(start.get('started'),start)
    log['plan']=start['plan']
    result=until('shelter',lambda:call('baritone.get_status').get('builder'),lambda r:r and r['finished'],40)
    check(result['completed'] and all(c['verified'] for c in result['cells']),result)
    for c in start['plan']['cells']:
        expect((c['x'],c['y'],c['z']),'cobblestone')
    x,y,z=start['plan']['exit']
    expect((x,y,z),'air')
    expect((x,y+1,z),'air')

def armor(log):
    call('agent.resume_loop')
    try:
        supply(iron_helmet=1)
        r=call('meteor.set_module',module='auto-armor',enabled=True)
        check(r.get('active'),r)
        ticks(25)
        server_items('iron_helmet',1,slots='armor.head')
        log['policy']=r
    finally:
        call('meteor.disable_all',confirm=True)

def pocket(log):
    """Replay an underground stone pickaxe craft with no free station cell."""
    supply(wooden_pickaxe=1, cobblestone=3, stick=2, crafting_table=1)
    server_items("stone_pickaxe",0)
    try:
        for dx,dz in [(1,0),(-1,0),(0,-1),(0,1)]:
            cmd(f"fill {X+dx} {Y} {Z+dz} {X+dx} {Y+1} {Z+dz} stone")
        cmd(f"fill {X-1} {Y+2} {Z-1} {X+1} {Y+2} {Z+1} stone")
        ticks(5)
        result=run(log,[dict(goal="tools",allowBreak=True)],maxAttempts=1)
        check(result["complete"],result)
        server_items("stone_pickaxe",1)
        server_items("crafting_table",1)
        expect((X,Y-1,Z),"smooth_stone")
        expect((X,Y+2,Z),"stone")
        check(player()["health"]==20,player())
    finally:
        guard()
        cmd(f"fill {X-1} {Y} {Z-1} {X+1} {Y+2} {Z+1} air")


if __name__=='__main__':
    field.CASES={f.__name__:f for f in (chain,floor,budget,cancel,shelter,armor,pocket)}
    raise SystemExit(field.main())
