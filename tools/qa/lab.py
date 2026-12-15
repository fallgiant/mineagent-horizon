"""Five private Horizon test worlds. Only operates on the named QA instances."""
import concurrent.futures as cf
import json, os, re, subprocess, sys, time
from pathlib import Path
from mq import call, ctl, RUN

LABS=['mineagent-qa']+[f'mineagent-lab-{i}' for i in range(2,6)]
LOG=Path.home()/'.local/state/horizon-mineagent/bench'
LOG.mkdir(parents=True,exist_ok=True)
def guard(name):
    if name not in LABS:
        raise RuntimeError('Not a QA instance')
    st=ctl('state',instance=name,timeout=5)
    server=ctl('status',instance=name,timeout=5)['server']
    if st.get('world')!='FleetLab' or server['address']!='local' or server['players']!=[server['name']]:
        raise RuntimeError(f'Refusing to touch {name}: expected private FleetLab')
    return st

def check(name):
    st=guard(name)
    b=call('mineagent.bridge_status',instance=name)
    if not b['inWorld'] or b['instance']!=name:
        raise RuntimeError(f'Wrong socket: {name}')
    return dict(instance=name,tools=b['tools'],epoch=b['epoch'],tick=st['ticks'],health=st['player']['health'])

def start(name,version):
    if not re.fullmatch(r'native-7ec3f5b-[a-f0-9]+',version): raise ValueError(version)
    if (RUN/f'{name}.control.sock').exists():
        try: return check(name)
        except (ConnectionRefusedError,FileNotFoundError,TypeError): pass
    with (LOG/f'{name}.log').open('w') as out:
        p=subprocess.Popen(['horizon-launcher','play','--instance',name,'--version',version,'--world','FleetLab','--creative','--arg','--control-socket','--arg',str(RUN/f'{name}.control.sock')],stdin=subprocess.DEVNULL,stdout=out,stderr=out,start_new_session=True)
    for _ in range(90):
        time.sleep(1)
        if p.poll() is not None and p.returncode: raise RuntimeError(f'{name} exited {p.returncode}')
        try: return check(name)
        except (KeyError,TypeError,OSError,RuntimeError,ValueError): pass
    raise RuntimeError(f'{name} startup timeout')

def stop(name):
    guard(name)
    call('agent.stop',instance=name)
    for c in ['release','save','quit']: ctl(c,instance=name)
    return name

if __name__=='__main__':
    op=sys.argv[1]
    count=int(os.getenv('LAB_COUNT','5'))
    if not 1<=count<=5: raise ValueError(count)
    futures=[]
    with cf.ThreadPoolExecutor(max_workers=5) as pool:
        for name in LABS[:count]:
            if op=='start':
                futures.append(pool.submit(start,name,sys.argv[2]))
                time.sleep(2)
            else:
                futures.append(pool.submit({'check':check,'stop':stop}[op],name))
        rows=[f.result() for f in futures]
        print(json.dumps(rows,indent=2))
        if op=='check':
            if len({r['epoch'] for r in rows})!=count: raise RuntimeError('shared control epoch')
            (LOG/'fleet.json').write_text(json.dumps(rows,indent=2))
