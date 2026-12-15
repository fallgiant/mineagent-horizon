"""An open runway, reserve rejection, obstructed launch and controlled landing."""
from field import guard,reset,cleanup,check,cmd,ticks,player,counts,supply,expect,X,Y,Z
from mq import call,ctl
import time,json
def run(case):
    reset()
    cmd(f'fill {X-10} {Y} -10 {X+63} {Y+16} 10 air')
    cmd(f'fill {X-10} {Y-1} -10 {X+63} {Y-1} 10 stone')
    supply(firework_rocket=5)
    cmd("item replace entity @s armor.chest with minecraft:elytra")
    cmd(f'tp @s {X+.5} {Y} 0.5 -90 0')
    if case=='ceiling':cmd(f'setblock {X} {Y+2} 0 stone')
    ticks(10)
    target=X+38
    r=call('baritone.elytra',x=target+.5,y=Y,z=.5,reserve=5 if case=='reserve' else 2)
    if case=='reserve':
        check(r.get('error')=='flight_unavailable' and counts()['firework_rocket']==5,r)
        return r
    check(r.get('started'),r)
    phases=set()
    start=time.monotonic()
    while time.monotonic()-start<28:
        f=call('baritone.get_status')['flight']
        phases.add(f['phase'])
        if f['finished']:break
        time.sleep(.15)
    result=dict(status=f,phases=sorted(phases),position=player()['position'],health=player()['health'],items=counts())
    if case=='ceiling':
        check(f['phase']=='launch_blocked' and counts()['firework_rocket']==5,result)
    else:
        check(f['arrived'] and f['boosts']>0 and counts().get('firework_rocket',0)>=2 and player()['on_ground'] and result['health']>0,result)
    return result
if __name__=='__main__':
    guard()
    failed=False
    for case in ['reserve','ceiling','runway']:
        try:
            print(json.dumps(dict(case=case,result=run(case),passed=True)),flush=True)
        except Exception as exc:
            failed=True
            print(json.dumps(dict(case=case,passed=False,error=str(exc))),flush=True)
        finally:
            cleanup()
    raise SystemExit(int(failed))
