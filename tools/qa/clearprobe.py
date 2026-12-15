import json, time
from scenarios import *
arena()
give('diamond_pickaxe'); give('diamond_shovel')
a, b = (X + 2, Y, Z - 1), (X + 4, Y + 1, Z + 1)
cmd(f'fill {a[0]} {a[1]} {a[2]} {b[0]} {b[1]} {b[2]} minecraft:dirt')
cmd(f'setblock {X+3} {Y} {Z} minecraft:cobblestone')
time.sleep(1)
seq0 = S('input-log').get('last', 0) if isinstance(S('input-log'), dict) else 0
r = call('agent.job_start', tool='baritone.clear_area', requestId=f'qa-clear-{time.time():.0f}',
         arguments={'from': dict(zip('xyz', a)), 'to': dict(zip('xyz', b)), 'timeoutSeconds': 120})
time.sleep(4)
for i in range(8):
    print(json.dumps(call("mineagent.bridge_status").get("adapter"))); time.sleep(0.3)
st = S('state')
print('screen', st.get('screen'), 'mining', st.get('mining'), 'input', json.dumps(st.get('input'))[:300])
il = S('input-log')
print(json.dumps(call("mineagent.bridge_status"))[:1500]); print(json.dumps(S("inventory"))[:1800])
call('agent.stop', reason='probe')
