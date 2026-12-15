"""Live: fight one summoned mob through combat.start_entity and watch it to the end."""
import sys, time
from mq import *
mob = sys.argv[1] if len(sys.argv) > 1 else 'zombie'
extra = sys.argv[2] if len(sys.argv) > 2 else '{PersistenceRequired:1b}'
ctl('command', 'time set 18000'); ctl('command', 'tp @s -31.5 124 0.5'); ctl('command', 'effect clear @s')
ctl('command', f'kill @e[type=minecraft:{mob}]'); time.sleep(0.5)
ctl('command', f'summon minecraft:{mob} -25.5 124 6.5 {extra}'); time.sleep(1.5)
z = [e for e in state()['entities'] if e['type'] == f'minecraft:{mob}']
zid = str(z[0]['id'])
r = call('combat.start_entity', uuid=zid)
t0 = time.time(); log = []
while time.time() - t0 < 60:
    time.sleep(0.5)
    st = state(); cs = call('combat.get_status')
    zz = [e for e in st['entities'] if str(e['id']) == zid]
    log.append((round(time.time() - t0, 1), round(st['health'], 1), zz[0].get('health') if zz else 'gone', cs.get('attackState'), cs.get('attacks'), cs.get('crits')))
    if not cs.get('active'):
        break
ev = [(e['kind'], e['data']) for e in call('agent.trace_tail', limit=80)['entries'] if e['kind'] in ('target_defeated', 'combat_ended', 'combat_failed', 'target_lost')]
print('\n'.join(map(str, log[::2])))
print('end', short(cs, 300))
print('events', short(ev[-4:], 800))
