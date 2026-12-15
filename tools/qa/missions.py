"""End-to-end mission tests. Only the local FleetLab suite is permitted."""
from field import guard,reset,cleanup,check,cmd,ticks,until,player,counts,supply,expect,hungry,X,Y,Z,server_items
from mq import call,ctl
import json,sys,time

def run(name):
    guard()
    reset()
    args={'goal':'resource','item':'oak_log','count':2,'returnHome':True,'seconds':60}
    origin=player()['block_pos']
    if name in ['logs','planks','limits']:
        supply(diamond_axe=1)
        cmd(f'fill {X+3} {Y} 0 {X+3} {Y+1} 0 oak_log')
        if name=='planks':args.update(item='oak_planks',count=8)
        if name=='limits':args.update(maxSteps=1)
    elif name in ['route','cancel','provision']:
        args.update(goal='route',waypoints=[dict(x=X+5,y=Y,z=4),dict(x=X-4,y=Y,z=6)])
        if name=='provision':
            supply(bread=6)
            hungry({})
    elif name=='food':
        args={'goal':'food','seconds':50}
        supply(wheat=12)
        cmd(f'setblock {X+2} {Y} 0 crafting_table')
    elif name=='missing':
        args.update(item='diamond',count=1)
        supply(iron_pickaxe=1)
    elif name=='iron':
        args={'goal':'iron','count':1,'seconds':90}
        supply(raw_iron=1,coal=1,diamond_pickaxe=1,furnace=1)
    else: raise ValueError(name)
    ticks()
    result=call('agent.mission',**args)
    check(result.get('active'),result)
    if name=='cancel':
        ticks(3)
        call('agent.mission_cancel')
        ticks(8)
        p=player()['block_pos']
        ticks(10)
        check(p==player()['block_pos'],'movement after cancel')
    result=until('mission',lambda:call('agent.mission_status'),lambda m:not m.get('active'),args['seconds']+3)
    ticks(7)
    phase={'cancel':'cancelled','missing':'needs_assistance','limits':'step_limit'}.get(name,'completed')
    check(result.get('phase')==phase,result)
    if name in ['logs','planks','route','provision']:
        check(player()['block_pos']==origin,(origin,player()['block_pos']))
    if name in ['logs','planks','iron','food']:
        item,count={'logs':('oak_log',2),'planks':('oak_planks',8),'iron':('iron_ingot',1),'food':('bread',4)}[name]
        check(counts().get(item,0)>=count,counts())
        server_items(item,counts()[item])
    if name=='provision':check(player()['food']>14,player()['food'])
    if name=='limits':check(counts().get('oak_log')==1,counts())
    return dict(phase=phase,steps=result['steps'],inventory=counts(),food=player()['food'])

if __name__=='__main__':
    failed=False
    for name in sys.argv[1:] or ['route','cancel','missing','logs','limits','planks','food','provision','iron']:
        try:
            row=run(name)
            print(json.dumps(dict(case=name,passed=True,**row)),flush=True)
        except Exception as e:
            failed=True
            print(json.dumps(dict(case=name,passed=False,error=str(e))),flush=True)
        finally:
            cleanup()
    sys.exit(int(failed))
