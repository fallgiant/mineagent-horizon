"""Supplied End encounter in disposable FleetLab. Never counts as a fresh-world run.

MQ_INSTANCE=mineagent-lab-3 python3 -B end_arena.py --epoch EPOCH --seconds 90
The End persists across runs. Loaded crystal IDs are sightings, not a kill count.
"""
import argparse
import json
import math
import time

from field import INSTANCE, X, Y, Z, call, check, cmd, counts, ctl, expect, guard, until

END = 'minecraft:the_end'
HOME = 'minecraft:overworld'
PORTAL = (X + 2, Y, Z)
KIT = [('diamond_sword', 1), ('bow', 1), ('diamond_pickaxe', 1), ('water_bucket', 1),
       ('cooked_beef', 48), ('cobblestone', 64), ('cobblestone', 64),
       ('cobblestone', 64), ('shield', 1)]
ARMOR = dict(head='diamond_helmet', chest='diamond_chestplate',
             legs='diamond_leggings', feet='diamond_boots')


def emit(event, **fields):
    print(json.dumps(dict(event=event, supplied=True, **fields)), flush=True)


def verify(epoch):
    check(INSTANCE == 'mineagent-lab-3', 'Only mineagent-lab-3 is permitted')
    st = ctl('state')
    server = ctl('status')['server']
    bridge = call('mineagent.bridge_status')
    check(st['world'] == 'FleetLab' and st['dimension'] in (HOME, END)
          and server['address'] == 'local' and server['players'] == [server['name']]
          and bridge['epoch'] == epoch and bridge['instance'] == INSTANCE and bridge['inWorld'],
          'Wrong world, server, player list, or bridge epoch')
    return st


def setup(epoch):
    def run(command):
        verify(epoch)
        result = cmd(command)
        check(result.get('ok'), result)
        return result

    run('difficulty normal')
    run('gamerule minecraft:spawn_mobs true')
    run('clear @s')
    for i, (item, n) in enumerate(KIT):
        run(f'item replace entity @s hotbar.{i} with minecraft:{item} {n}')
    for slot, item in ARMOR.items():
        run(f'item replace entity @s armor.{slot} with minecraft:{item}')
    run('give @s minecraft:arrow 192')
    run('effect clear @s')
    run('effect give @s minecraft:instant_health 1 10 true')
    run('effect give @s minecraft:saturation 1 20 true')
    inventory = ctl('inventory')
    check(all(s['item'] == 'minecraft:' + ARMOR[s['part']] for s in inventory['armor'])
          and [(s['item'], s.get('count')) for s in inventory['hotbar']]
          == [('minecraft:' + item, n) for item, n in KIT]
          and counts().get('arrow') == 192, inventory)
    check(run('difficulty')['chat'][-1] == 'The difficulty is Normal', 'difficulty')
    check(run('gamerule minecraft:spawn_mobs')['chat'][-1].endswith(' true'), 'mob spawning')
    expect(PORTAL, 'air')
    run(f'setblock {X+2} {Y} {Z} minecraft:end_portal')
    expect(PORTAL, 'end_portal')
    run(f'tp @s {X+2.5} {Y} {Z+.5}')
    until('End entry', lambda: ctl('state'),
          lambda s: s.get('dimension') == END and s.get('screen') == 'playing'
          and (s.get('player') or {}).get('on_ground'), 35)
    run(f'execute in {HOME} run setblock {X+2} {Y} {Z} air')
    st = verify(epoch)
    p = st['player']
    check(st['gamemode'] == 'survival' and not p['effects'] and p['health'] == 20
          and p['food'] == 20 and p['block_pos'] in ([100, 49, 0], [100, 50, 0]), p)
    expect((100, p['block_pos'][1]-1, 0), 'obsidian')
    emit('platform', epoch=epoch, player=p, inventory=counts(), difficulty='normal')


def score(epoch, seconds):
    verify(epoch)
    first_input = inputs = ctl('input-log')['last']
    events = ctl('events')['last']
    win_screen = False
    settling = None
    previous = counts()
    began = time.monotonic()
    start = call('agent.campaign_start', goal='credits', allowBreak=True,
                 allowPlace=True, seconds=seconds, autoRespawn=False)
    check(start.get('active'), start)
    seen, burning, cleared = {}, set(), set()
    hp, island, exit_seen = [], False, False
    while True:
        st = verify(epoch)
        c = call('agent.campaign_status')
        elapsed = round(time.monotonic() - began, 2)
        p = st['player']
        x, y, z = p['block_pos']
        check(st['gamemode'] == 'survival' and not c.get('creativeSeen'), 'invalid mode')
        floor = ctl('blocks', x, y-1, z, x, y-1, z)['blocks']
        island |= bool(st['dimension'] == END and p['on_ground'] and floor
                       and floor[0][3] == 'minecraft:end_stone')
        # Horizon tracks the multipart boss separately from ordinary mobs.
        # The SDK entity list can contain several entries for its parts.
        fight = ctl('status')['fight']
        boss = fight.get('dragon') or {}
        crystals = {e['id']: e['position'] for e in fight['crystal_list']}
        seen.update(crystals)
        # Crystals can leave the tracking radius. Require a separate change
        # from fire to air on the same loaded bedrock cap while still close.
        for identifier, pos in seen.items():
            cx, cy, cz = map(math.floor, pos)
            visible = identifier in crystals
            if visible:
                cleared.discard(identifier)
            if visible == (identifier in burning) or identifier in cleared:
                continue
            if st['dimension'] != END or (cx-x)**2 + (cz-z)**2 > 46**2:
                continue
            cells = ctl('blocks', cx, cy-1, cz, cx, cy, cz)['counts']
            if cells.get('minecraft:bedrock') != 1:
                continue
            if visible and cells.get('minecraft:fire') == 1:
                burning.add(identifier)
            if not visible and sum(cells.values()) == 1:
                cleared.add(identifier)
                emit('cleared_cap', seconds=elapsed, crystal=identifier, pos=pos)
        if boss.get('health') is not None:
            hp.append(boss['health'])
        if st['dimension'] == END and abs(x) < 20 and abs(z) < 20:
            exit_seen |= 'minecraft:end_portal' in ctl('blocks', -4, y-12, -4, 4, y+12, 4)['counts']
        combat = call('combat.get_status')
        changes = ctl('events', '--since', events)
        for event in changes['events']:
            events += 1
            check(event['seq'] == events and event['event'] not in ('world', 'user-input', 'dimension'),
                  'World changed or manual input during attempt')
            if event['event'] == 'screen':
                check(event['to'] not in ('creative', 'gamemode-switcher'), 'Mode change')
                win_screen |= event['to'] == 'win'
        check(events == changes['last'], 'Event log gap')
        log = ctl('input-log', '--since', inputs)
        for event in log['events']:
            inputs += 1
            check(event['seq'] == inputs and event['origin'] == 'game', 'External input')
        check(inputs == log['last'], 'Input log gap')
        stock = counts()
        gained = {k: n - previous.get(k, 0) for k, n in stock.items() if n > previous.get(k, 0)}
        if gained:
            emit('inventory_gain', seconds=elapsed, items=gained)
        previous = stock
        emit('sample', seconds=elapsed, pos=[x,y,z], hp=p['health'], screen=st['screen'],
             dimension=st['dimension'], floor=floor, island=island, arrows=stock.get('arrow', 0),
             phase=c.get('phase'), steps=c.get('steps'), last=c.get('lastResult'),
             crystals=crystals, dragon=boss, exitSeen=exit_seen,
             target=(combat.get('order') or {}).get('target'), attacks=combat.get('attacks'),
             targetId=combat.get('targetId'), selfDefense=combat.get('selfDefense'),
             attackState=combat.get('attackState'))
        # Screen and campaign replies are sampled from different ticks.
        # Keep auditing during a bounded handoff between the two.
        if (win_screen or c.get('complete') or st['screen'] == 'win') and not (
                win_screen and st['screen'] == 'win' and c.get('complete')):
            if settling is None:
                settling = elapsed + 1.5
            if elapsed < settling:
                time.sleep(.1)
                continue
        if not c['active'] or st['screen'] in ('win', 'dead') or elapsed >= seconds:
            success = bool(st['screen'] == 'win' and st['dimension'] == END and c.get('complete')
                           and c.get('creditsSeen') and c.get('visitedEnd') and win_screen)
            emit('result', ok=success, initialInputSeq=first_input, inputSeq=inputs, eventSeq=events, seconds=elapsed, campaign=c, island=island,
                 crystalSightings=seen, clearedCaps=sorted(cleared), dragonHpRange=[min(hp),max(hp)] if hp else None,
                 exitSeen=exit_seen, nav=call('baritone.get_status'))
            return success
        time.sleep(.65)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--epoch', required=True)
    parser.add_argument('--seconds', type=int, default=90)
    args = parser.parse_args()
    epoch = args.epoch
    check(10 <= args.seconds <= 1800, 'Expected 10..1800 seconds')
    st = verify(epoch)
    check(guard()['screen'] == 'playing' and st['gamemode'] == 'survival'
          and call('agent.campaign_status').get('active') is False, 'Expected idle survival lab')
    expect((X,Y-1,Z), 'smooth_stone')
    expect(PORTAL, 'air')
    difficulty = cmd('difficulty')['chat'][-1].split()[-1].lower()
    spawning = cmd('gamerule minecraft:spawn_mobs')['chat'][-1].split()[-1]
    check(difficulty in ('easy','normal','hard','peaceful') and spawning in ('true','false'),
          'Unknown initial game settings')
    try:
        setup(epoch)
        return score(epoch, args.seconds)
    except Exception as error:
        emit('failure', ok=False, error=str(error))
        raise
    finally:
        st = verify(epoch)
        call('agent.campaign_cancel')
        check(call('agent.campaign_status').get('active') is False, 'campaign still running')
        if st['screen'] == 'dead':
            ctl('respawn')
        elif st['screen'] == 'win':
            # An ordinary close bypasses WinScreen.onFinished and thus the
            # integrated server's return to the overworld.
            ctl('key', 'esc', 'tap')
        until('playing', lambda: ctl('state'), lambda s: s.get('screen') == 'playing', 30)
        verify(epoch)
        cmd(f'execute in {HOME} run tp @s {X+.5} {Y} {Z+.5}')
        until('return', lambda: ctl('state'), lambda s: s.get('dimension') == HOME
              and (s.get('player') or {}).get('block_pos') == [X,Y,Z], 20)
        verify(epoch)
        guard()
        cmd(f'setblock {X+2} {Y} {Z} air replace')
        cmd(f'difficulty {difficulty}')
        cmd(f'gamerule minecraft:spawn_mobs {spawning}')
        expect(PORTAL, 'air')
        check(cmd('difficulty')['chat'][-1].lower().endswith(' ' + difficulty)
              and cmd('gamerule minecraft:spawn_mobs')['chat'][-1].endswith(' ' + spawning),
              'Failed to restore game settings')
        emit('restored', dimension=guard()['dimension'], difficulty=difficulty, spawning=spawning)


if __name__ == '__main__':
    raise SystemExit(0 if main() else 1)
