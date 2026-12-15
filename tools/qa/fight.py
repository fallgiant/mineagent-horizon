"""Live: fight one summoned mob in a walled arena through combat.start_entity and watch it to the end."""
import math, sys, time
from mq import *
mob = sys.argv[1] if len(sys.argv) > 1 else 'zombie'
extra = sys.argv[2] if len(sys.argv) > 2 else '{PersistenceRequired:1b}'
X, Y, Z = -31, 124, 0
if ctl('state').get('screen') == 'dead':
    ctl('respawn'); time.sleep(2)
ctl('command', f'fill {X-9} {Y-1} {Z-9} {X+9} {Y+4} {Z+9} minecraft:glass hollow')
ctl('command', f'fill {X-8} {Y+4} {Z-8} {X+8} {Y+4} {Z+8} minecraft:air')
ctl('command', f'fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} minecraft:stone')
ctl('command', 'time set 18000'); ctl('command', 'effect clear @s')
ctl('command', f'tp @s {X-4+0.5} {Y} {Z+0.5}'); ctl('command', 'effect give @s minecraft:instant_health 1 10 true')
inv_now = inv()
for item in ('diamond_sword', 'iron_axe', 'iron_helmet', 'iron_chestplate', 'iron_leggings', 'iron_boots', 'shield'):
    if not any(item in k for k in inv_now):
        ctl('give', item)
time.sleep(1)
call('inventory.organize_survival'); time.sleep(2)
ctl('command', f'kill @e[type=minecraft:{mob}]'); time.sleep(0.5)
ctl('command', f'summon minecraft:{mob} {X+4+0.5} {Y} {Z+0.5} {extra}'); time.sleep(1.5)
z = [e for e in state()['entities'] if e['type'] == f'minecraft:{mob}']
zid = str(z[0]['id'])
r = call('combat.start_entity', uuid=zid)
t0 = time.time(); log = []
while time.time() - t0 < 60:
    time.sleep(0.5)
    st = state(); cs = call('combat.get_status')
    zz = [e for e in st['entities'] if str(e['id']) == zid]
    me = st['position']
    zp = zz[0]['pos'] if zz else None
    d = round(math.dist(me, zp), 2) if zp else None
    log.append((round(time.time() - t0, 1), round(st['health'], 1), zz[0].get('health') if zz else 'gone', d,
                [round(v, 1) for v in zp] if zp else None, cs.get('attackState'), cs.get('attacks'), cs.get('crits')))
    if not cs.get('active'):
        break
ev = [(e['kind'], short(e['data'], 160)) for e in call('agent.trace_tail', limit=120)['entries'] if e['kind'] in ('target_defeated', 'combat_ended', 'combat_failed', 'target_lost')]
print('\n'.join(map(str, log)))
print('end', short(cs, 200))
print('events', ev[-3:])
