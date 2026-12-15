"""Live scenarios for the native MineAgent mod in FleetLab. Each prints PASS/FAIL with evidence.

python3 scenarios.py [name ...]    (no names: all)
The arena is a stone floor at y=123 with glass walls; a glass catch floor sits 10 below so a fall
off the floating platform lands on something instead of the lake at y≈52.
"""
import json, math, sys, time
from mq import *

X, Y, Z = -31, 124, 0
S = ctl  # Horizon control socket


def cmd(c):
    return S('command', c)


def server_check(command, expected):
    reply = cmd(command)
    if reply.get("chat", [])[-1:] != [expected]:
        raise RuntimeError(f"server fixture {command!r} expected {expected!r}, got {short(reply, 240)}")


def server_food(level):
    # The integrated server serializes the player's current foodLevel for /execute.
    server_check(f'execute if entity @s[nbt={{foodLevel:{level}}}]', 'Test passed. Count: 1')


def arena():
    # This module supplies helpers to field.py too. Import at call time to
    # avoid a circular import when another suite starts with "import field".
    from field import check, expect, guard, inventory, ticks, until
    st = guard()
    if st['screen'] == 'dead':
        S('respawn')
        until('respawn', lambda: S('state'), lambda r: r.get('screen') == 'playing')
    call('agent.stop', reason='qa reset')
    call('combat.stop')
    call('combat.self_defense', enabled=False)
    S('release')
    if S('state')['screen'] != 'playing':
        S('close')
    check(guard()['screen'] == 'playing', 'Cannot reset while a menu owns the cursor')
    # Both the difficulty and the previous player's gear survive a relaunch.
    # Peaceful restores food automatically and removes summoned hostiles.
    cmd('difficulty normal')
    server_check('difficulty', 'The difficulty is Normal')
    cmd('gamerule minecraft:spawn_mobs false')
    cmd(f'fill {X-12} {Y-10} {Z-12} {X+12} {Y-10} {Z+12} minecraft:glass')
    cmd(f'fill {X-12} {Y-9} {Z-12} {X+12} {Y-2} {Z+12} minecraft:air')
    cmd(f'fill {X-9} {Y} {Z-9} {X+9} {Y+6} {Z+9} minecraft:air')
    cmd(f'fill {X-9} {Y-1} {Z-9} {X+9} {Y+3} {Z+9} minecraft:glass hollow')
    cmd(f'fill {X-8} {Y-1} {Z-8} {X+8} {Y-1} {Z+8} minecraft:stone')
    cmd(f'fill {X-8} {Y+3} {Z-8} {X+8} {Y+3} {Z+8} minecraft:air')
    cmd(f'execute positioned {X} {Y} {Z} run kill @e[type=!minecraft:player,distance=..24]')
    cmd('time set 6000')
    cmd('effect clear @s')
    cmd('gamemode survival @s')
    tp(X, Y, Z)
    cmd('effect give @s minecraft:instant_health 1 10 true')
    cmd('effect give @s minecraft:saturation 1 20 true')
    ticks(24)  # death animations, drops and both one-second effects must finish
    cmd('kill @e[type=minecraft:item,distance=..24]')
    cmd('clear @s')
    inventory({})
    st = guard()
    player = st['player']
    check(st['gamemode'] == 'survival' and player['block_pos'] == [X, Y, Z]
          and player['health'] == 20 and player['food'] == 20, ('unsafe reset', player))
    server_food(20)
    expect((X, Y - 1, Z), 'stone')


def tp(x, y, z):
    cmd(f'tp @s {x + 0.5} {y} {z + 0.5}')


def give(item, n=1):
    S('give', item, n)


def have(item):
    return sum(c for k, c in inv().items() if k.endswith(item))


def block(x, y, z):
    return S('block', x, y, z).get('block', '?')


def hp():
    return S('state')['player']['health']


def pos():
    return S('state')['player']['position']


def wait_job(jid, timeout):
    end = time.time() + timeout
    j = {}
    while time.time() < end:
        j = call('agent.job_get', id=jid)
        if j.get('state') in ('completed', 'failed', 'cancelled') or j.get('status') in ('completed', 'failed', 'cancelled'):
            break
        time.sleep(1)
    return j


def wait_nav(timeout):
    end = time.time() + timeout
    st = {}
    while time.time() < end:
        time.sleep(0.5)
        st = call('baritone.get_status')
        if st.get('task') is None and st.get('state') != 'moving':
            break
    return st


RESULTS = []


def report(name, ok, evidence):
    RESULTS.append((name, ok))
    print(('PASS' if ok else 'FAIL'), name, '|', evidence, flush=True)


def t_clear_area():
    arena()
    give('diamond_pickaxe'); give('diamond_shovel')
    a, b = (X + 2, Y, Z - 1), (X + 4, Y + 1, Z + 1)
    cmd(f'fill {a[0]} {a[1]} {a[2]} {b[0]} {b[1]} {b[2]} minecraft:dirt')
    cmd(f'setblock {X+3} {Y} {Z} minecraft:cobblestone')
    time.sleep(1)  # the client sees the fill a tick later; a scan before then finds the area clear
    d0, c0 = have('dirt'), have('cobblestone')
    r = call('agent.job_start', tool='baritone.clear_area', requestId=f'qa-clear-{time.time():.0f}',
             arguments={'from': dict(zip('xyz', a)), 'to': dict(zip('xyz', b)), 'timeoutSeconds': 120})
    jid = r.get('id') or r.get('job', {}).get('id')
    t1 = time.time()
    j = wait_job(jid, 130)
    left = [c for c in S('blocks', *a, *b)['blocks']]
    floor = S('blocks', a[0], Y - 1, a[2], b[0], Y - 1, b[2])['blocks']
    ok = not left and len(floor) == 9 and all(f[3] == 'minecraft:stone' for f in floor) and (j.get('state') or j.get('status')) == 'completed'
    report('clear_area', ok, f"job={j.get('state') or j.get('status')} left={len(left)} floorIntact={len(floor)}/9 dirt+{have('dirt') - d0} cobble+{have('cobblestone') - c0} t={time.time() - t1:.0f}s")


def t_pillar():
    arena()
    give('cobblestone', 32)
    tp(X - 3, Y, Z - 3)
    time.sleep(0.5)
    # Climb in place: a goal 4 up over open floor needs a pillar.
    r = call('baritone.goto', x=X - 3, y=Y + 3, z=Z - 3, allowPlace=True, allowBreak=True)
    st = wait_nav(40)
    p = pos()
    ok = abs(p[1] - (Y + 3)) < 0.6
    report('pillar', ok, f"start={r.get('ok', r)} end={[round(v, 1) for v in p]} placed={st.get('blocksPlaced', st.get('placed'))} hp={hp()}")


def t_bridge():
    arena()
    give('cobblestone', 32)
    cmd(f'fill {X-1} {Y-1} {Z-8} {X+2} {Y-1} {Z+8} minecraft:air')
    tp(X - 5, Y, Z)
    time.sleep(0.5)
    call('baritone.goto', x=X + 6, y=Y, z=Z, allowPlace=True, allowBreak=False)
    st = wait_nav(45)
    p = pos()
    ok = abs(p[0] - (X + 6.5)) < 1.2 and abs(p[1] - Y) < 0.6
    report('bridge', ok, f"end={[round(v, 1) for v in p]} placed={st.get('blocksPlaced', st.get('placed'))} hp={hp()}")


def t_fall_clutch(height=30):
    arena()
    if have('water_bucket') == 0:
        give('water_bucket')
    tp(X, Y + height, Z)
    t0 = time.time()
    while time.time() - t0 < 12:
        time.sleep(0.5)
        st = S('state')['player']
        if st['on_ground'] and time.time() - t0 > 2:
            break
    time.sleep(4)
    h = hp()
    ok = h >= 19.5 and have('water_bucket') == 1
    report(f'fall_clutch_{height}', ok, f"hp={h} water_bucket={have('water_bucket')} bucket={have('bucket')} water@feet={block(X, Y, Z)}")


def t_lava():
    arena()
    cmd(f'fill {X+1} {Y-1} {Z-1} {X+3} {Y-1} {Z+1} minecraft:lava')
    tp(X + 2, Y - 1, Z)
    t0 = time.time(); low = 20
    while time.time() - t0 < 10:
        time.sleep(0.5)
        low = min(low, hp())
    p = S('state')['player']
    out = not (X + 1 <= p['position'][0] < X + 4 and Z - 1 <= p['position'][2] < Z + 2 and p['position'][1] < Y)
    ok = out and p['health'] > 8
    report('lava', ok, f"escaped={out} lowestHp={low} hp={p['health']} pos={[round(v, 1) for v in p['position']]}")
    cmd(f'fill {X+1} {Y-1} {Z-1} {X+3} {Y-1} {Z+1} minecraft:stone')
    cmd('effect give @s minecraft:fire_resistance 3 0 true')


def t_eat():
    from field import check, hungry, inventory, server_items, supply, until
    arena()
    # Drain saturation first. Wait for an actual hunger deficit and remove
    # the effect before eating, independent of the client's frame rate.
    setup = {}
    hungry(setup)
    f0 = setup['before']
    server_food(f0)
    supply(bread=4)
    server_items('bread', 4)
    check(state()['food'] == f0, 'Hunger changed before the eat request')
    r = call('player.eat')
    check(r.get('eating') == 'minecraft:bread', r)
    f1 = until('bread restored food', lambda: S('state')['player']['food'], lambda n: n > f0, 8)
    inventory(dict(bread=3))
    server_items('bread', 3)
    server_food(f1)
    ok = f1 > f0
    report('eat', ok, f"food {f0}->{f1} reply={short(r, 120)} bread={have('bread')}")


def combat_fixture(mob, offset):
    from field import check, server_items, supply, ticks, until
    arena()
    cmd('time set 18000')
    gear = dict(diamond_sword=1)
    if mob == 'zombie':
        gear['iron_chestplate'] = 1
    supply(**gear)
    call('inventory.organize_survival')
    ticks(12)
    server_items('diamond_sword', 1)
    if mob == 'zombie':
        server_items('iron_chestplate', 1, slots='armor.chest')
    profile = call('combat.configure', mode='legit', style='sword')
    check((profile.get('mode'), profile.get('style')) == ('legit', 'sword'), profile)
    spawn = [X + offset + 0.5, Y, Z + 0.5]
    selector = f'@e[type=minecraft:{mob},distance=..18]'
    server_check(f'execute unless entity {selector}', 'Test passed')
    before = {e['id'] for e in state()['entities']}
    cmd(f'summon minecraft:{mob} {spawn[0]} {spawn[1]} {spawn[2]} {{PersistenceRequired:1b}}')
    server_check(f'execute if entity {selector}', 'Test passed. Count: 1')

    def fresh():
        return [e for e in state()['entities'] if e['type'] == f'minecraft:{mob}'
                and e['id'] not in before and e.get('uuid') and not e.get('player')
                and (e.get('health') or 0) > 0 and math.dist(e['pos'], spawn) < 2.5]

    target, = until(f'one live {mob} near spawn', fresh, lambda rows: len(rows) == 1, 5)
    return target, call('mineagent.bridge_status')


def combat_events(start):
    from field import check
    reply = call('agent.wait', after=start['cursor'], all=True, limit=256)
    check(reply.get('epoch') == start['epoch'], 'Bridge restarted during combat')
    return [event for event in reply['events'] if event['id'] > start['cursor']]


def t_self_defense():
    from field import check
    target, start = combat_fixture('zombie', 4)
    enabled = call('combat.self_defense', enabled=True)
    check(enabled.get('selfDefense') is True, enabled)
    t0 = time.monotonic()
    try:
        gone = wait_until(lambda: not any(e['type'] == 'minecraft:zombie' and e.get('alive', True)
                                         and (e.get('health') or 1) > 0 for e in state()['entities']),
                          timeout=30, step=0.2)
        events = combat_events(start)
        attacks = sum(e['type'] == 'combat_technique' and e['data'].get('targetId') == target['id']
                      and e['data'].get('attack') is True for e in events)
        if gone:
            server_check('execute unless entity @e[type=minecraft:zombie,distance=..18]', 'Test passed')
        health = hp()
        ok = gone and attacks > 0 and health > 0
        report('self_defense', ok, f"zombieDead={gone} id={target['id']} attacks={attacks} "
               f"t={time.monotonic() - t0:.1f}s hp={health}")
    finally:
        call('combat.self_defense', enabled=False)


def t_creeper():
    from field import check
    target, start = combat_fixture('creeper', 5)
    started = call('combat.start_entity', uuid=target['uuid'], seconds=30)
    check(started.get('active') and started.get('epoch') == start['epoch'], started)
    t0 = time.monotonic()
    low = hp()
    while time.monotonic() - t0 < 30:
        time.sleep(0.12)
        low = min(low, hp())
        if not call('combat.get_status').get('active'):
            break
    holes = S('blocks', X - 8, Y - 1, Z - 8, X + 8, Y - 1, Z + 8)['blocks']
    events = combat_events(start)
    defeated = any(e['type'] == 'target_defeated' and e['data']['target']['id'] == target['id']
                   and e['data']['target']['uuid'] == target['uuid']
                   and e['data']['target'].get('health') == 0 for e in events)
    ok = defeated and low > 10 and len(holes) == 17 * 17 and all(b[3] == 'minecraft:stone' for b in holes)
    report('creeper', ok, f"id={target['id']} target_defeated={defeated} lowestHp={low} floor={len(holes)}/289")


ALL = {'clear_area': t_clear_area, 'pillar': t_pillar, 'bridge': t_bridge, 'fall_clutch': t_fall_clutch, 'fall_clutch_20': lambda: t_fall_clutch(20),
       'lava': t_lava, 'eat': t_eat, 'self_defense': t_self_defense, 'creeper': t_creeper}

if __name__ == '__main__':
    for n in sys.argv[1:] or list(ALL):
        try:
            ALL[n]()
        except Exception as e:  # keep going: one broken scenario should not hide the others
            report(n, False, f'exception {type(e).__name__}: {e}')
    print('summary', sum(ok for _, ok in RESULTS), '/', len(RESULTS))
    sys.exit(int(any(not ok for _, ok in RESULTS)))
