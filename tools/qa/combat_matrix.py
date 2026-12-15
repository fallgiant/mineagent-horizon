"""Solo FleetLab only. Eg MQ_INSTANCE=mineagent-lab-2 python3 combat_matrix.py legit sword axe shield bow

Each duel starts from an empty inventory, a fresh cursor and one identified
mob. Victory, technique and remaining health are recorded separately.
"""
import argparse
import json
import math
import time
from lab import guard
from mq import INSTANCE, call, ctl, inv, state
from scenarios import X, Y, Z, arena, cmd, give

KITS = {
    'sword': [('diamond_sword', 1)],
    'axe': [('diamond_sword', 1), ('diamond_axe', 1)],
    'shield': [('diamond_sword', 1), ('shield', 1)],
    'mace': [('mace', 1)],
    'cobweb': [('diamond_sword', 1), ('cobweb', 3)],
    'fire': [('diamond_sword', 1), ('flint_and_steel', 1)],
    'bow': [('diamond_sword', 1), ('bow', 1), ('arrow', 24)],
    'crossbow': [('diamond_sword', 1), ('crossbow', 1), ('arrow', 24)],
    'trident': [('diamond_sword', 1), ('trident', 3)],
    'auto': [('diamond_sword', 1), ('diamond_axe', 1), ('shield', 1)],
}
RANGED = {'bow', 'crossbow', 'trident'}


def defeat_receipt(target, epoch, cursor):
    # agent.wait returns at most 128 entries, while verification scans the
    # whole retained ring. Fetch the matching event directly even in a busy fight.
    proof = call('agent.verify', conditions=[dict(kind='entity_defeated', uuid=target['uuid'],
                                                   epoch=epoch, afterEventId=cursor)])
    if proof.get('passed') is not True:
        return None
    observed = proof['evidence'][0]['observed']
    event_id = observed['id']
    if event_id <= cursor or observed.get('type') != 'target_defeated':
        return None
    page = call('agent.wait', after=event_id - 1, all=True, limit=1)
    if page.get('epoch') != epoch or page.get('events') != [observed]:
        return None
    dead = observed['data']['target']
    if (dead.get('id') == target['id'] and dead.get('uuid') == target['uuid']
            and dead.get('type') == target['type'] and dead.get('health') == 0):
        return event_id
    return None


def run(mode, style, mob, timeout):
    guard(INSTANCE)
    arena()
    cmd('difficulty normal')
    cmd('time set 18000')
    cmd('gamerule minecraft:spawn_mobs false')
    cmd('clear @s')
    ctl('wait', 5)
    for name, amount in KITS[style]:
        give(name, amount)
    ctl('wait', 6)
    before = inv()
    if any(before.get('minecraft:' + name, 0) < amount for name, amount in KITS[style]):
        raise RuntimeError('fixture inventory mismatch')
    call('combat.self_defense', enabled=False)
    current = call('combat.configure', mode=mode, style=style)
    if current.get('mode') != mode or current.get('style') != style:
        raise RuntimeError(f'profile unavailable {current}')
    dx = 6 if style in RANGED else 3 if style in ('fire', 'cobweb') else 5
    cmd(f'tp @s {X - (5 if style in RANGED else 0) + .5} {Y} {Z + .5} -90 0')
    ctl('wait', 4)
    before_ids = {e['id'] for e in state()['entities']}
    spawn = [X + dx + .5, Y, Z + .5]
    cmd(f'summon minecraft:{mob} {spawn[0]} {spawn[1]} {spawn[2]} {{PersistenceRequired:1b}}')
    ctl('wait', 3)
    candidates = [e for e in state()['entities'] if e['type'] == 'minecraft:' + mob
                  and e['id'] not in before_ids and math.dist(e['pos'], spawn) < 2.5]
    if len(candidates) != 1:
        raise RuntimeError(f'expected one fresh {mob}, got {len(candidates)}')
    target = candidates[0]
    uid = target['uuid']
    start_hp = target.get('health')
    if not start_hp or start_hp <= 0:
        raise RuntimeError('missing starting health on duel target')
    sampled = [start_hp]
    initial = call('mineagent.bridge_status')
    started = call('combat.start_entity', uuid=uid, seconds=timeout, mode=mode, style=style)
    if not started.get('active') or initial['epoch'] != started['epoch']:
        raise RuntimeError(f'order rejected {started}')
    cursor = max(initial['cursor'], started['afterEventId'])
    start = time.monotonic()
    low = state()['health']
    tactics, styles, held = set(), set(), set()
    end = started
    while time.monotonic() - start < timeout + 1:
        end = call('combat.get_status')
        s = state()
        low = min(low, s['health'])
        sampled.extend(e['health'] for e in s['entities'] if e['id'] == target['id']
                       and e['uuid'] == uid and e.get('health') is not None and sampled[-1] != e['health'])
        tactics.add(end['tactic'])
        styles.add(end['activeStyle'])
        for i in s['inventory']:
            if i['slot'] == s['selected']:
                held.add(i['item'])
        if not end['active'] or low <= 0:
            break
        time.sleep(.12)
    receipt = defeat_receipt(target, initial['epoch'], cursor)
    won = receipt is not None
    if won and sampled[-1] != 0:
        sampled.append(0)
    final_hp = state()['health']
    low = min(low, final_hp)
    after = inv()
    spent = {name: before['minecraft:' + name] - after.get('minecraft:' + name, 0)
             for name, _ in KITS[style]}
    attacks = end['attacks'] - current['attacks']
    releases = end['rangedReleases'] - current['rangedReleases']
    clicks = end['utilityClicks'] - current['utilityClicks']
    technique = style in styles and attacks > 0
    if style == 'auto':
        technique = attacks > 0
    elif style in RANGED:
        technique = releases > 0 and spent['trident' if style == 'trident' else 'arrow'] > 0
    elif style == 'fire':
        technique = clicks > 0 and any(b[3].startswith('minecraft:fire') for b in
            ctl('blocks', X-8, Y, Z-8, X+8, Y, Z+8)['blocks'])
    elif style == 'cobweb':
        technique = clicks > 0 and spent['cobweb'] > 0
    elif style == 'shield':
        technique = 'block' in tactics and attacks > 0
    return dict(mode=mode, style=style, mob=mob, id=target['id'], victory=won, defeatEvent=receipt,
                technique=technique, minimumHealth=low, finalHealth=final_hp, targetHealth=sampled,
                seconds=round(time.monotonic() - start, 2), attacks=attacks,
                crits=end['crits'] - current['crits'], releases=releases, clicks=clicks,
                held=sorted(held), tactics=sorted(tactics), spent=spent,
                passed=won and low > 0 and technique)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['legit', 'insane'])
    parser.add_argument('styles', nargs='*', default=[])
    parser.add_argument('--mob', default='zombie', choices=['zombie', 'husk', 'skeleton', 'spider', 'drowned'])
    parser.add_argument('--timeout', type=int, default=30)
    args = parser.parse_args()
    failed = False
    for style in args.styles or ['sword', 'axe', 'shield', 'mace', 'bow']:
        if style not in KITS:
            parser.error(f'Unknown style {style}')
        guard(INSTANCE)
        try:
            result = run(args.mode, style, args.mob, args.timeout)
        except Exception as err:
            result = dict(mode=args.mode, style=style, passed=False, error=str(err))
        finally:
            guard(INSTANCE)
            call('combat.stop', cancelContinuous=True)
            call('combat.self_defense', enabled=True)
            call('combat.configure', mode='legit', style='auto')
            cmd('difficulty peaceful')
            ctl('release')
        failed |= not result['passed']
        print('PASS' if result['passed'] else 'FAIL', json.dumps(result), flush=True)
    raise SystemExit(int(failed))
