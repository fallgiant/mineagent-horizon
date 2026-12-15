import json, time
from scenarios import *
arena()
give('diamond_pickaxe'); give('diamond_shovel')
a, b = (X + 2, Y, Z - 1), (X + 4, Y + 1, Z + 1)
cmd(f'fill {a[0]} {a[1]} {a[2]} {b[0]} {b[1]} {b[2]} minecraft:dirt')
cmd(f'setblock {X+3} {Y} {Z} minecraft:cobblestone')
time.sleep(1)
r = call('agent.job_start', tool='baritone.clear_area', requestId=f'qa-clear-{time.time():.0f}',
         arguments={'from': dict(zip('xyz', a)), 'to': dict(zip('xyz', b)), 'timeoutSeconds': 120})
t0 = time.time()
while time.time() - t0 < 45:
    time.sleep(0.7)
    st = S('state'); p = st['player']; la = (st.get('looking_at') or {}).get('block') or {}
    nv = call('baritone.get_status'); ac = nv.get('areaClear') or {}
    print(round(time.time() - t0, 1), [round(v, 2) for v in p['position']], 'look', la.get('pos'), la.get('block', '')[10:], 'mining', (st.get('mining') or {}).get('progress'),
          'held', (st.get('held') or {}).get('item', '')[10:], '| tgt', ac.get('target'), 'rem', ac.get('remaining'), 'nav', nv.get('state'), (nv.get('next') or {}).get('kind'), nv.get('goal'), flush=True)
    if ac.get('active') is False or (not ac and time.time() - t0 > 3):
        print(json.dumps(call('agent.job_get', id=r['id']).get('result'))[:600]); break
