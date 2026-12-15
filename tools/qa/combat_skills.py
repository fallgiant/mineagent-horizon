"""Precision trials in private FleetLab. Requires combat_technique events.

A trial must show both the technique and a fresh defeat of the exact spawned
mob. A late melee fallback alone cannot pass the technique check. No players
are involved. These trials do not measure PvP ability.
"""
import argparse
import json
import math
import time

from lab import check as check_lab
from mq import INSTANCE, call, ctl, inv, state
from scenarios import X, Y, Z, arena, cmd, give


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def setup(test, mode):
    check_lab(INSTANCE)
    arena()
    cmd('difficulty normal')
    cmd('time set 18000')
    cmd('clear @s')
    ctl('wait', 5)
    call('combat.self_defense', enabled=False)
    style = 'mace' if test in ('wind', 'drop') else test
    profile = call('combat.configure', mode=mode, style=style)
    require((profile.get('mode'), profile.get('style')) == (mode, style), profile)
    # The target starts still to make a clean comparison between runs.
    x, y, z = X + .5, Y, Z + .5
    if test == 'crystal':
        give('diamond_sword')
        give('end_crystal')
        for slot, item in [('armor.head', 'diamond_helmet'), ('armor.chest', 'diamond_chestplate'),
                           ('armor.legs', 'diamond_leggings'), ('armor.feet', 'diamond_boots'),
                           ('weapon.offhand', 'totem_of_undying')]:
            cmd(f'item replace entity @s {slot} with minecraft:{item}')
        # Low player's feet behind an obsidian lip, separate spot for the mob.
        cmd(f'fill {X+3} {Y} {Z-1} {X+5} {Y} {Z+1} minecraft:obsidian')
        spawn = [x + 4, y + 1, z]
    elif test == 'elytra':
        give('diamond_sword')
        cmd('item replace entity @s armor.chest with minecraft:elytra')
        spawn = [x + 6, y, z]
    else:
        give('mace')
        if test == 'wind':
            give('wind_charge', 2)
        spawn = [x + 2, y, z]
    ctl('select', 1)
    ctl('wait', 6)
    kit = state()['inventory']
    if test == 'crystal':
        require({v['slot'] for v in kit}.issuperset(range(36, 41)), kit)
    if test == 'elytra':
        require(any(v['slot'] == 38 and v['item'] == 'minecraft:elytra' for v in kit), kit)
    start_items = inv()
    old = {e['id'] for e in state()['entities']}
    cmd(f'summon minecraft:husk {spawn[0]} {spawn[1]} {spawn[2]} {{PersistenceRequired:1b,NoAI:1b}}')
    ctl('wait', 4)
    mobs = [e for e in state()['entities'] if e['type'] == 'minecraft:husk'
            and e['id'] not in old and math.dist(e['pos'], spawn) <= 1.5]
    require(len(mobs) == 1, ('expected one fresh husk', mobs))
    pos = (x - 6, y + 7, z) if test == 'elytra' else (x, y + (5 if test == 'drop' else 0), z)
    cursor = call('mineagent.bridge_status')
    cmd('tp @s ' + ' '.join(map(str, pos)) + ' -90 0')
    r = call('combat.start_entity', uuid=mobs[0]['uuid'], mode=mode, style=style, seconds=20, allowAerial=True)
    require(r.get('active') and r.get('epoch') == cursor['epoch'], r)
    return mobs[0], cursor, start_items


def trial(test, mode):
    target, cursor, initial = setup(test, mode)
    uid, tid = target['uuid'], target['id']
    require((target.get('health') or 0) > 0, 'missing initial health for skill trial')
    sampled = [target['health']]
    started = time.monotonic()
    low, top, min_dist = 20, Y, 999
    observed = set()
    hud = set()
    while time.monotonic() - started < 21:
        s = state()
        status = call('combat.get_status')
        low, top = min(low, s['health']), max(top, s['position'][1])
        hud.add(status['tactic'])
        for e in s.get('entities', []):
            if e['id'] == tid:
                min_dist = min(min_dist, e['distance'])
                if e.get('health') is not None and e['health'] != sampled[-1]:
                    sampled.append(e['health'])
            if e['type'] == 'minecraft:end_crystal':
                observed.add(e['id'])
        if not status['active'] or s['dead']:
            break
        time.sleep(.04)
    history = call('agent.wait', after=cursor['cursor'], all=True, limit=128)
    require(cursor['epoch'] == history['epoch'] and not history['truncated'], 'invalid event epoch or cursor')
    events = [e for e in history['events'] if e['id'] > cursor['cursor']]
    acts = [e['data'] for e in events if e['type'] == 'combat_technique' and e['data']['targetId'] == tid]
    won = any(e['type'] == 'target_defeated' and e['data']['target']['uuid'] == uid
              and e['data']['target']['id'] == tid and e['data']['target'].get('health') == 0 for e in events)
    if won and sampled[-1] != 0:
        sampled.append(0)
    low = min(low, state()['health'])
    end = inv()
    spent = {k: n - end.get(k, 0) for k, n in initial.items() if end.get(k, 0) != n}
    smash = any(e['attack'] and e['action'] == 'smash' and e['held'] == 'minecraft:mace'
                and e['fallDistance'] > 1.5 for e in acts)
    if test == 'drop':
        technique = smash
    elif test == 'wind':
        technique = (smash and top > Y + 1.5 and spent.get('minecraft:wind_charge', 0) > 0
                     and any(e['action'] == 'wind_launch' and e['use'] for e in acts))
    elif test == 'elytra':
        technique = any(e['gliding'] and e['action'] == 'glide_intercept' for e in acts) and min_dist < 3.5
    else:
        # The controller can only emit followup after seeing a newly placed
        # crystal in the reserved cell. It can disappear between samples.
        technique = (spent.get('minecraft:end_crystal') == 1
                     and any(e['action'] == 'crystal_followup' and e['attack'] for e in acts)
                     and not any(e['type'] == 'minecraft:end_crystal' for e in state()['entities']))
    return dict(mode=mode, test=test, target=tid, victory=won, technique=technique,
                passed=bool(won and technique and low > 0 and state()['health'] > 0),
                lowHealth=low, targetHealth=sampled, height=round(top-Y, 2), minDistance=min_dist,
                spent=spent, observedCrystals=sorted(observed), hud=sorted(hud),
                actions=[e['action'] for e in acts], seconds=round(time.monotonic() - started, 2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['legit', 'insane'])
    parser.add_argument('tests', nargs='+', choices=['drop', 'wind', 'elytra', 'crystal'])
    args = parser.parse_args()
    failed = False
    for name in args.tests:
        check_lab(INSTANCE)
        try:
            row = trial(name, args.mode)
        except Exception as exc:
            row = dict(mode=args.mode, test=name, passed=False, error=str(exc))
        finally:
            check_lab(INSTANCE)
            call('combat.stop', cancelContinuous=True)
            call('combat.self_defense', enabled=True)
            call('combat.configure', mode='legit', style='auto')
            ctl('release')
            cmd('difficulty peaceful')
        failed |= not row['passed']
        print('PASS' if row['passed'] else 'FAIL', json.dumps(row), flush=True)
    raise SystemExit(int(failed))
