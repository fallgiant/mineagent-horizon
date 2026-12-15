"""Live: a zombie trapped in a 2-deep pit next to the bot; checks that swings land from the rim."""
import math, time
from mq import *
X, Y, Z = -31, 124, 0
ctl('command', f'fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} minecraft:stone')
ctl('command', f'fill {X-8} {Y} {Z-8} {X+8} {Y+3} {Z+8} minecraft:air')
ctl('command', f'fill {X+1} {Y-5} {Z-1} {X+3} {Y-1} {Z+1} minecraft:stone')
ctl('command', f'fill {X+2} {Y-3} {Z} {X+2} {Y-1} {Z} minecraft:air')
ctl('command', 'kill @e[type=minecraft:zombie]'); ctl('command', f'tp @s {X-3+0.5} {Y} {Z+0.5}')
ctl('command', 'effect give @s minecraft:instant_health 1 10 true'); time.sleep(0.5)
ctl('command', f'summon minecraft:zombie {X+2+0.5} {Y-3} {Z+0.5} {{PersistenceRequired:1b}}'); time.sleep(1.5)
zid = str([e for e in state()['entities'] if e['type'] == 'minecraft:zombie'][0]['id'])
call('combat.start_entity', uuid=zid)
t0 = time.time()
while time.time() - t0 < 25:
    time.sleep(0.6)
    st = state(); cs = call('combat.get_status')
    zz = [e for e in st['entities'] if str(e['id']) == zid]
    me = st['position']; zp = zz[0]['pos'] if zz else None
    print(round(time.time() - t0, 1), [round(v, 1) for v in me], zz[0].get('health') if zz else 'gone',
          round(math.dist(me, zp), 2) if zp else None, cs.get('attackState'), cs.get('movementState'), cs.get('attacks'))
    if not cs.get('active'):
        break
call('combat.stop')
