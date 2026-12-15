import json, time
from scenarios import *
arena()
give('diamond_pickaxe'); give('diamond_shovel')
a, b = (X + 2, Y, Z - 1), (X + 4, Y + 1, Z + 1)
cmd(f'fill {a[0]} {a[1]} {a[2]} {b[0]} {b[1]} {b[2]} minecraft:dirt')
cmd(f'setblock {X+3} {Y} {Z} minecraft:cobblestone')
time.sleep(1)
r = call('agent.job_start', tool='baritone.clear_area', requestId=f'qa-clear-{time.time():.0f}',
         arguments={'from': dict(zip('xyz', a)), 'to': dict(zip('xyz', b)), 'timeoutSeconds': 60})
t0 = time.time()
while time.time() - t0 < 6:
    ms = state(); ac = call('baritone.get_status').get('areaClear') or {}
    ad = call('mineagent.bridge_status').get('adapter', {})
    g = S('state')
    sel = ms.get('selected'); inv_ = {i['slot']: i['item'][10:] for i in ms['inventory']}
    print(round(time.time() - t0, 2), 'tgt', ac.get('target'), 'rem', ac.get('remaining'), 'modSel', sel, inv_.get(sel), 'gameHeld', (g.get('held') or {}).get('item', '')[10:], 'gameSel', g.get('selected'),
          'screen', g.get('screen'), 'mining', (g.get('mining') or {}).get('progress'), '|', ad.get('held'), ad.get('lastControls', '')[12:70], flush=True)
    time.sleep(0.15)
call('agent.stop', reason='watch')
