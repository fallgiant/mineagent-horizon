"""Supplied End encounter in disposable FleetLab. Never counts as a fresh-world run.

MQ_INSTANCE=mineagent-lab-3 python3 -B end_arena.py --epoch EPOCH --seconds 90
The End persists across runs. Loaded crystal IDs are sightings, not a kill count.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import threading
import json
import math
import time

from field import INSTANCE, X, Y, Z, call, check, cmd, counts, ctl, expect, guard, server_items, until

END = 'minecraft:the_end'
HOME = 'minecraft:overworld'
PORTAL = (X + 2, Y, Z)
KIT = [('diamond_sword', 1), ('bow', 1), ('diamond_pickaxe', 1), ('water_bucket', 1),
       ('cooked_beef', 48), ('cobblestone', 64), ('cobblestone', 64),
       ('cobblestone', 64), ('shield', 1)]
ARMOR = dict(head='diamond_helmet', chest='diamond_chestplate',
             legs='diamond_leggings', feet='diamond_boots')


def emit(event, **fields):
    print(json.dumps(dict(event=event, supplied=True, creditsEligible=False, **fields)), flush=True)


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


BEDS = 8
BED_KIT = [*KIT[:7], ('white_bed', 1), KIT[8]]
PERCH = (5, 6, 7)


def witness(stop):
    """Observe the game independently of campaign counters. No control writes."""
    trace = []
    while not stop.is_set():
        status = ctl('status', timeout=5)
        check(status['dimension'] == END and not status['creative'], 'Invalid cycle observer state')
        boss = status['fight'].get('dragon') or {}
        phase = boss.get('phase')
        x, y, z = map(math.floor, status['player']['position'])
        # Collect only in the podium area. An unloaded region cannot prove disappearance.
        beds = None
        if max(abs(x), abs(z)) <= 9 and (phase in (3, *PERCH, 9) or trace and trace[-1]['beds']):
            cells = ctl('blocks', -5, y-5, -5, 5, y+5, 5, timeout=5)['blocks']
            if any(b[3] == 'minecraft:bedrock' for b in cells):
                beds = sorted(b[:3] for b in cells if b[3].split('[')[0] == 'minecraft:white_bed')
        row = dict(tick=status['ticks'], phase=phase, boss=boss.get('id'), hp=boss.get('health'),
                   dying=boss.get('death_time', 0), beds=beds, y=y)
        if trace and row['tick'] < trace[-1]['tick']:
            raise RuntimeError('Clock reset during cycle')
        if not trace or row != trace[-1]:
            trace.append(row)
        check(len(trace) <= 50000, 'Oversized cycle trace')
        stop.wait(.025 if phase in (3, *PERCH) else .12)
    return trace


def classify(trace, campaign, remaining, cleared):
    """Only observed bed damage finishing the first window can earn a cycle."""
    if cleared:
        return 'crystal_clearance'
    report = campaign.get('dragonCycle') or {}
    if not report.get('confirmed'):
        return 'normal_fallback'
    alive = [r for r in trace if r['hp'] is not None]
    if not alive or alive[0]['hp'] != 200 or len({r['boss'] for r in alive}) != 1:
        return 'unverified_boss'
    hits = []
    perched = spent = False
    armed = None
    previous = alive[0]
    for row in alive:
        phase, beds = row['phase'], row['beds']
        if row['tick'] - previous['tick'] not in range(0, 9):
            return 'observation_gap'
        if phase == 4 or (perched and phase not in (*PERCH, 9) and row['hp'] > 0):
            spent = True
        if phase in PERCH:
            perched = True
        if beds and len(beds) == 2 and phase in (3, *PERCH):
            a, b = beds
            if a[1] == b[1] and abs(a[0]-b[0])+abs(a[2]-b[2]) == 1:
                armed = row
        if armed and beds == [] and abs(row['y']-armed['beds'][0][1]) <= 5:
            # Block and boss snapshots may differ by a tick. The health drop
            # must be inside this same observed, loaded disappearance window.
            if row['tick']-armed['tick'] > 8:
                return 'unverified_hit'
            if row['hp'] < armed['hp']:
                if spent or phase not in (3, *PERCH, 9) and row['hp'] > 0:
                    return 'normal_fallback'
                hits.append((armed, row))
                armed = None
        if row['hp'] <= 0 or phase == 9 or row['dying'] > 0:
            break
        previous = row
    if not hits:
        return 'unverified_hit'
    last = hits[-1][1]
    if not (last['hp'] == 0 or last['hp'] == 1 and last['phase'] == 9):
        return 'normal_fallback'
    pre = sum(a['phase'] == 3 for a, b in hits)
    damage = sum(a['hp'] - b['hp'] for a,b in hits)
    if pre == len(hits) and perched:
        return 'ambiguous_perch'
    if not (report['placed'] == report['uses'] == report['confirmed'] == BEDS-remaining == len(hits)
            and report['beforePerch'] == pre and report['firstPerch'] == len(hits)-pre
            and report['bossDamage'] > 0 and abs(report['bossDamage'] - damage) <= len(hits)
            and damage >= 199 and report['failures'] == 0):
        return 'conflicting_receipts'
    return 'zero_cycle' if pre == len(hits) and not perched else 'one_cycle'


def verify_crystals(epoch, remaining):
    """Read server facts only after cancelling the campaign and leaving Win."""
    def query(predicate):
        verify(epoch)
        return cmd('execute in minecraft:the_end positioned 0 70 0 ' + predicate).get('chat', [])[-1:]

    crystals = 'if entity @e[type=minecraft:end_crystal,distance=..160]'
    ten = ['Test passed. Count: 10']
    receipt = query(crystals)
    probe = receipt != ten
    if probe:
        # The server may have unloaded the End after leaving credits.
        # Reload its center without editing terrain, spawning, or combat.
        cmd('gamemode spectator @s')
        until('spectator', lambda: verify(epoch), lambda s: s['gamemode'] == 'spectator', 5)
        cmd('execute in minecraft:the_end run tp @s 0 100 0')
        until('probe', lambda: verify(epoch), lambda s: s['dimension'] == END, 20)
        deadline = time.monotonic()+10
        while receipt != ten and time.monotonic() < deadline:
            receipt = query(crystals)
            time.sleep(.25)
    absent = query('unless entity @e[type=minecraft:ender_dragon,distance=..256]')
    if probe:
        cmd(f'execute in {HOME} run tp @s {X+.5} {Y} {Z+.5}')
        until('return from probe', lambda: verify(epoch), lambda s: s['dimension'] == HOME, 20)
        cmd('gamemode survival @s')
        until('survival', lambda: verify(epoch), lambda s: s['gamemode'] == 'survival', 5)
    guard()
    server_items('white_bed', remaining)
    emit('server_check', crystals=receipt, absent=absent, spectatorProbe=probe, beds=remaining)


def setup(epoch, cycle=False):
    kit = BED_KIT if cycle else KIT
    def run(command):
        verify(epoch)
        result = cmd(command)
        check(result.get('ok'), result)
        return result

    run('difficulty normal')
    run('gamerule minecraft:spawn_mobs true')
    run('clear @s')
    for i, (item, n) in enumerate(kit):
        run(f'item replace entity @s hotbar.{i} with minecraft:{item} {n}')
    for slot, item in ARMOR.items():
        run(f'item replace entity @s armor.{slot} with minecraft:{item}')
    run('give @s minecraft:arrow 192')
    if cycle:
        run(f'give @s minecraft:white_bed {BEDS-1}')
        server_items('white_bed', BEDS)
    run('effect clear @s')
    run('effect give @s minecraft:instant_health 1 10 true')
    run('effect give @s minecraft:saturation 1 20 true')
    inventory = ctl('inventory')
    check(all(s['item'] == 'minecraft:' + ARMOR[s['part']] for s in inventory['armor'])
          and [(s['item'], s.get('count')) for s in inventory['hotbar']]
          == [('minecraft:' + item, n) for item, n in kit]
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
    emit('platform', epoch=epoch, bedCycle=cycle, player=p, inventory=counts(), difficulty='normal')


def score(epoch, seconds, cycle=False):
    verify(epoch)
    first_input = inputs = ctl('input-log')['last']
    events = ctl('events')['last']
    win_screen = False
    settling = None
    previous = counts()
    began = time.monotonic()
    start = call('agent.campaign_start', goal='credits', allowBreak=True,
                 allowPlace=True, seconds=seconds, autoRespawn=False, **(dict(suppliedBedCycle=True) if cycle else {}))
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
            check(event['seq'] == inputs and event['origin'] == 'game' and event['kind'] != 'command', 'External input')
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
             dragonCycle=c.get('dragonCycle'), beds=stock.get('white_bed', 0),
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
    parser.add_argument('--bed-cycle', action='store_true')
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
    won = False
    try:
        setup(epoch, args.bed_cycle)
        if not args.bed_cycle:
            return score(epoch, args.seconds)
        stop = threading.Event()
        with ThreadPoolExecutor(max_workers=1) as pool:
            observer = pool.submit(witness, stop)
            try:
                won = score(epoch, args.seconds, True)
            finally:
                stop.set()
            trace = observer.result()
            emit('cycle_trace', trace=trace)
        # Only the disposable wrapper can audit the saved game after shutdown.
        return won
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
        if won:
            verify_crystals(epoch, counts().get('white_bed', 0))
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
