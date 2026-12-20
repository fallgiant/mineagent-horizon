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

import mq
from qa_speed import accelerate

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
IRON_BEDS = 6
IRON_KIT = [(item.replace('diamond_', 'iron_'), n) for item, n in BED_KIT]
IRON_ARMOR = {slot: item.replace('diamond_', 'iron_') for slot, item in ARMOR.items()}


# A supplied stress case. Progression accepts a stone axe, opportunistically
# crafts toward 24 arrows and targets 8–16 nutrition. It does not guarantee
# any particular haul at the portal. Two half stacks keep the hotbar full.
MINIMAL_ARROWS = 24
MINIMAL_KIT = [('stone_axe', 1), ('bow', 1), ('iron_pickaxe', 1), ('water_bucket', 1),
               ('cooked_beef', 2), ('cobblestone', 32), ('cobblestone', 32),
               ('crafting_table', 1), ('shield', 1)]


ARRIVAL_BEDS = (1, 3, 6)


def check_arrival(beds, minimal):
    check(type(beds) is int and (beds == 0 or minimal and beds in ARRIVAL_BEDS),
          '--arrival-beds requires --minimal-kit and 1, 3 or 6 beds')


def verify_minimal_stock(stock, arrival_beds=0):
    check_arrival(arrival_beds, True)
    expected = dict(arrow=MINIMAL_ARROWS)
    if arrival_beds:
        expected['white_bed'] = arrival_beds
    for item, n in MINIMAL_KIT:
        expected[item] = expected.get(item, 0) + n
    expected.update(dict.fromkeys(IRON_ARMOR.values(), 1))
    check(stock == expected and all(type(n) is int for n in stock.values()),
          'Unexpected minimal End inventory')


def verify_iron_stock(stock):
    # Horizon inventory counts include the four equipped pieces.
    expected = dict(arrow=192, white_bed=IRON_BEDS-1)
    for item, n in IRON_KIT:
        expected[item] = expected.get(item, 0) + n
    expected.update(dict.fromkeys(IRON_ARMOR.values(), 1))
    check(stock == expected and all(type(n) is int for n in stock.values()),
          'Incorrect iron cycle inventory')

PERCH = (5, 6, 7)


def observed_parts(response, root, *, contacts=False):
    # The adapter marks root+1 as the sole hostile dragon part and removes
    # the unpickable root. Never substitute the root or a nearby wing.
    # Keep contact diagnostics separate from the scoring head/neck pair.
    # Pinned Horizon part_box indices 2,6,7 start at network root + 1.
    names = ({root+3:'body', root+7:'wing1', root+8:'wing2'} if contacts
             else {root+1:'head', root+2:'neck'})
    parts = {}
    for item in response.get('entities', []):
        if item.get('type') != 'minecraft:ender_dragon' or item.get('player') is not False:
            continue
        part = names.get(item.get('id'))
        if not part:
            continue
        if part in parts:
            return {}
        pos, velocity = item['pos'], item['velocity']
        if len(pos) != 3 or len(velocity) != 3 or not all(math.isfinite(n) for n in [*pos,*velocity]):
            return {}
        parts[part] = dict(id=item['id'],pos=pos,velocity=velocity,alive=item['alive'],
                           hostile=item['hostile'],health=item.get('health'))
    if 'head' in parts and 'neck' in parts:
        parts['separation'] = math.dist(parts['head']['pos'],parts['neck']['pos'])
    return parts


class OpportunityRecorder:
    """Diagnostic reads only. The scoring witness never waits for the native socket.

    Inputs are sampled by different client APIs. requestTick is the Horizon
    status just before dispatch; observedByTick is a later status after both
    native replies. Neither promises exact tick alignment.
    """
    def __init__(self, pool, scale=1):
        self.scale = scale
        self.pool = pool
        self.samples = []
        self.pending = None
        # A long landing can last the full 400 ticks. Previously all 120
        # reads ran out before the last blast. Share the original 360-read
        # ceiling, reserving at least 80 readings for the first perch.
        self.remaining = {'approach':80,'landing':200,'perch':160}
        self.remaining_total = 360
        self.next_read = 0.
        self.perched = self.closed = False
        self.failures = 0

    def ready(self):
        return self.pending is not None and all(f.done() for f in self.pending[1:])

    def collect(self, tick=None):
        if not self.pending:
            return
        row, parts, inventory = self.pending
        if tick is not None and not (parts.done() and inventory.done()):
            return
        self.pending = None
        try:
            row['observedByTick'] = tick
            response = parts.result()
            if 'entities' not in response:
                raise ValueError('No entity observation')
            row['parts'] = observed_parts(response, row['boss'])
            row['contactParts'] = observed_parts(response, row['boss'], contacts=True)
            stock = inventory.result()
            row['bedCount'] = stock['count']
            row['hotbarBeds'] = [s['inventorySlot'] for s in stock['slots'] if 0<=s['inventorySlot']<9]
            json.dumps(row, allow_nan=False)
            self.samples.append(row)
        except Exception:
            self.failures += 1

    def observe(self, status, beds, precompleted=False):
        try:
            tick = status['ticks']
            if precompleted:
                self.collect(tick)
            boss = status['fight'].get('dragon') or {}
            phase = boss.get('phase')
            if phase in PERCH:
                self.perched = True
            elif phase in (4,9) or self.perched and phase is not None:
                self.closed = True
            if self.closed or self.pending or self.failures >= 3 or phase not in (2,3,*PERCH):
                return
            group = {2:'approach',3:'landing'}.get(phase,'perch')
            now = time.monotonic()
            if not self.remaining_total or not self.remaining[group] or now < self.next_read or not boss.get('id'):
                return
            player = status['player']
            row = dict(requestTick=tick,phase=phase,boss=boss['id'],bossHP=boss.get('health'),
                       pos=player['position'],velocity=player.get('velocity'),grounded=player.get('on_ground'),
                       hp=player.get('health'),food=player.get('food'),yaw=status.get('yaw'),pitch=status.get('pitch'),
                       selectedSlot=status['selected']-1,heldBed=(status.get('held') or {}).get('item')=='minecraft:white_bed',
                       aimedBlock=(status.get('target') or {}).get('pos'),observedBeds=beds)
            self.remaining[group] -= 1
            self.remaining_total -= 1
            self.next_read = now + (.24 if phase==2 else .1) / self.scale
            self.pending = (row,
                self.pool.submit(call,'world.get_nearby_entities',radius=128,typeContains='ender_dragon',
                                 maxResults=8,timeout=.35),
                self.pool.submit(call,'inventory.find',item='minecraft:white_bed',timeout=.35))
        except Exception:
            self.failures += 1

    def report(self):
        self.collect()
        return dict(samples=self.samples,readFailures=self.failures,firstWindowClosed=self.closed)


def podium_fire(cells):
    # Preserve the distinction between an observed empty footprint and a
    # missing scan. No extra block or entity polls during a short landing.
    return sorted(b[:3] for b in cells if b[3].split('[')[0] == 'minecraft:fire')


def witness(stop, recorder=None):
    """Observe the game independently of campaign counters. No control writes."""
    trace = []
    last_tracked = None
    previous = None
    scale = recorder.scale if recorder is not None else 1
    while not stop.is_set():
        started = time.monotonic()
        precompleted = recorder is not None and recorder.ready()
        status = ctl('status', timeout=5)
        check(status['dimension'] == END and not status['creative'], 'Invalid cycle observer state')
        boss = status['fight'].get('dragon') or {}
        phase = boss.get('phase')
        x, y, z = map(math.floor, status['player']['position'])
        # Collect only in the podium area. An unloaded region cannot prove disappearance.
        beds = fire = None
        if max(abs(x), abs(z)) <= 9 and (phase in (3, *PERCH, 9) or trace and trace[-1]['beds']):
            cells = ctl('blocks', -5, y-5, -5, 5, y+5, 5, timeout=5)['blocks']
            if any(b[3] == 'minecraft:bedrock' for b in cells):
                fire = podium_fire(cells)
                beds = sorted(b[:3] for b in cells if b[3].split('[')[0] == 'minecraft:white_bed')
        row = dict(tick=status['ticks'], phase=phase, boss=boss.get('id'), hp=boss.get('health'),
                   dying=boss.get('death_time', 0), beds=beds, fire=fire, y=y)
        if trace and row['tick'] < trace[-1]['tick']:
            raise RuntimeError('Clock reset during cycle')
        if row != previous:
            previous = row
            # Preserve the original scoring sample cadence even if the
            # chunk queue changes during the same tick. These use only the
            # status read above. Never estimate an absent dragon position.
            if math.hypot(x, z) >= 40:
                at = boss.get('position')
                distance = None
                if at is not None:
                    p = status['player']['position']
                    distance = round(math.hypot(p[0]-at[0], p[2]-at[2]), 3)
                row = dict(row, approachView=dict(
                    horizontal=distance, renderDistance=status.get('render_distance'),
                    chunks=status.get('chunks'), pending=status.get('pending_chunks')))
            trace.append(row)
        check(len(trace) <= 50000, 'Oversized cycle trace')
        if recorder is not None:
            recorder.observe(status,beds,precompleted)
        # On approach the dragon can briefly leave the tracking radius.
        # Resolve the two edges of that gap at tick cadence, keeping every
        # missing observation and the same eight-tick evidence requirement.
        if row['hp'] is not None:
            last_tracked = row['tick']
        tracking_edge = (last_tracked is not None and row['tick'] - last_tracked <= 8
                         and (row['hp'] is None or math.hypot(x, z) >= 40))
        delay = .025 if phase in (3, *PERCH) or tracking_edge else .12
        # Include status IPC in accelerated sample budgets. Do not interpolate missing ticks.
        stop.wait(max(0, delay / scale - (time.monotonic() - started)) if scale > 1 else delay)
    return trace


def bow_used(report):
    """A requested release or a measured stock loss precludes a pure bed cycle."""
    return bool((report.get('hybrid') or {}).get('releaseRequests') or report.get('arrowsSpent'))


def classify(trace, campaign, remaining, cleared, *, iron_kit=False):
    """Only observed bed damage finishing the first window can earn a cycle."""
    if cleared:
        return 'crystal_clearance'
    report = campaign.get('dragonCycle') or {}
    if bow_used(report):
        return 'bow_fallback'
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
    initial = IRON_BEDS if iron_kit else BEDS
    if not (type(remaining) is int and 0 <= remaining <= initial
            and report['placed'] == report['uses'] == report['confirmed'] == initial-remaining == len(hits)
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


# Distinct supplied checkpoint. The cold-start trial still hands over as
# soon as the platform is confirmed. Never wait for a favorable fight phase.
WARM_CHUNKS = 360


def warm_platform(epoch, scale=1):
    start = time.monotonic()
    seq = ctl('input-log')['last']
    samples = []
    while time.monotonic() - start <= 45 / scale:
        st = ctl('status')
        check(st['dimension'] == END and not st['creative'] and st['render_distance'] == 10
              and st['server']['address'] == 'local'
              and st['server']['players'] == [st['server']['name']], 'Invalid warm checkpoint')
        boss = st['fight'].get('dragon') or {}
        samples.append(dict(tick=st['ticks'], chunks=st['chunks'], boss=boss.get('id'),
                            hp=boss.get('health'), phase=boss.get('phase')))
        if st['chunks'] >= WARM_CHUNKS:
            # No retries for an unseen dragon or a disturbed platform.
            player = verify(epoch)
            check(player['gamemode'] == 'survival' and player['dimension'] == END
                  and player['screen'] == 'playing' and not player['player']['effects']
                  and player['player']['block_pos'] in ([100,49,0], [100,50,0])
                  and player['player']['health'] == player['player']['food'] == 20
                  and ctl('input-log')['last'] == seq, 'Disturbed warm checkpoint')
            data = dict(inputSeq=seq, seconds=round(time.monotonic()-start, 3), samples=samples)
            verify_warm(data)
            return data
        time.sleep(.15 / scale)
    raise RuntimeError('Timed out warming the End platform')


def verify_warm(data):
    check(isinstance(data, dict) and type(data.get('inputSeq')) is int
          and type(data.get('seconds')) in (int,float) and 0 <= data['seconds'] <= 46,
          'Invalid warm receipt')
    samples = data.get('samples')
    check(isinstance(samples, list) and 1 <= len(samples) <= 310, 'Missing warm samples')
    last = samples[-1]
    check(type(last['boss']) is int and last['hp'] == 200 and last['chunks'] >= WARM_CHUNKS
          and all(r['chunks'] < WARM_CHUNKS for r in samples[:-1])
          and all(a['tick'] <= b['tick'] for a,b in zip(samples, samples[1:]))
          and all((r['boss'] is None and r['hp'] is None and r['phase'] is None)
                  or (r['boss'] == last['boss'] and r['hp'] == 200 and r['phase'] in (0,1))
                  for r in samples), 'Invalid warm dragon or terrain')
    return last


def setup(epoch, cycle=False, iron_kit=False, elevated=False, minimal_kit=False, arrival_beds=0, warm_start=False, mixed=False, clock=None):
    check(not mixed or cycle and iron_kit and not warm_start and not elevated, 'Wrong mixed kit')
    check(not warm_start or cycle, '--warm-start requires --bed-cycle')
    check_arrival(arrival_beds, minimal_kit)
    check(not minimal_kit or not cycle, '--minimal-kit requires ordinary End')
    check(not elevated or cycle, '--elevated-cycle requires --bed-cycle')
    check(not iron_kit or cycle, '--iron-kit requires --bed-cycle')
    kit = MINIMAL_KIT if minimal_kit else IRON_KIT if iron_kit else BED_KIT if cycle else KIT
    armor = IRON_ARMOR if iron_kit or minimal_kit else ARMOR
    arrows = MINIMAL_ARROWS if minimal_kit else 192
    beds = IRON_BEDS if iron_kit else BEDS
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
    for slot, item in armor.items():
        run(f'item replace entity @s armor.{slot} with minecraft:{item}')
    run(f'give @s minecraft:arrow {arrows}')
    if minimal_kit:
        server_items('arrow', arrows)
        server_items('cooked_beef', 2)
        server_items('cobblestone', 64)
        if arrival_beds:
            # Beds arrive in storage, exercising hotbar allocation.
            run(f'give @s minecraft:white_bed {arrival_beds}')
            server_items('white_bed', arrival_beds)
    if cycle:
        run(f'give @s minecraft:white_bed {beds-1}')
        server_items('white_bed', beds)
    run('effect clear @s')
    run('effect give @s minecraft:instant_health 1 10 true')
    run('effect give @s minecraft:saturation 1 20 true')
    inventory = ctl('inventory')
    check(len(inventory['armor']) == len(armor)
          and {s['part']:s['item'] for s in inventory['armor']}
          == {slot:'minecraft:' + item for slot, item in armor.items()}
          and [(s['item'], s.get('count')) for s in inventory['hotbar']]
          == [('minecraft:' + item, n) for item, n in kit]
          and counts().get('arrow') == arrows, inventory)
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
    speed = accelerate(mq.call)
    if speed and clock is not None:
        clock.update(speed)
    # Both simulation and hurtlog are commands in Horizon's input trace.
    # Drain once before the first audited input sequence, including the
    # stationary warm-up in the damage interval.
    baseline = damage_baseline(epoch) if warm_start else None
    warm = warm_platform(epoch, **(dict(scale=speed["multiplier"]) if speed else {})) if warm_start else None
    stock = counts()
    if iron_kit:
        verify_iron_stock(stock)
    if minimal_kit:
        verify_minimal_stock(stock, arrival_beds)
    emit('platform', **(dict(speed=speed) if speed else {}), epoch=epoch, bedCycle=cycle, player=p, inventory=stock, difficulty='normal',
         **({'mixedFight': True} if mixed else {}),
         **({'warmStart': warm} if warm_start else {}),
         **({'arrivalBeds': arrival_beds} if arrival_beds else {}),
         **({'minimalKit': True} if minimal_kit else {}),
         **({'ironKit': True} if iron_kit else {}), **({'elevatedRequested': True} if elevated else {}))
    return warm, baseline


def server_tick():
    # World age only. HurtRecord.t instead uses Health::advance_clock,
    # which starts with the player's body and need not match world age.
    try:
        tick = ctl('simulation', timeout=2)['game_time']
        return tick if type(tick) is int else None
    except Exception:
        return None


def damage_baseline(epoch):
    """Drain setup hits before handoff. Keep the clock only for diagnostics."""
    return dict(epoch=epoch, worldTick=server_tick(), setup=_drain_hurts(epoch))


def stopped_hurts(baseline, epoch):
    """Drain once after cancellation. Keep every hit, regardless of body age."""
    end = server_tick()
    data = _drain_hurts(epoch)
    start = baseline.get('worldTick')
    bounded = (epoch and baseline.get('epoch') == epoch
               and baseline.get('setup', {}).get('available') is True
               and type(start) is int and type(end) is int and start <= end)
    return dict(data, afterSetupTick=start, stoppedTick=end, method='paired_drains',
                scope='setup_to_stop' if bounded else 'unbounded_host_buffer')


def _drain_hurts(epoch):
    info = dict(available=False)
    try:
        # This command drains the server's hurt and melee history. Never
        # call it from the active loop or for an attached remote client.
        data = ctl('hurtlog', timeout=2)
        if data.get('ok') is not True:
            return dict(info, reason='unavailable_log')
        players = data['players']
        if not isinstance(players, list) or len(players) != 1:
            return dict(info, reason='not_one_body')
        # Integrated stores the owner as a LAN guest whose log is labelled
        # with the profile name. Only a direct server body uses literal host.
        # Match a named row to our already-guarded solo instance and epoch,
        # never assume that an arbitrary singleton belongs to the lab.
        owner = players[0].get('name')
        if owner != 'host':
            if not isinstance(owner, str) or not owner.strip() or not epoch:
                return dict(info, reason='unidentified_owner')
            server = ctl('status', timeout=2)['server']
            bridge = call('mineagent.bridge_status', timeout=2)
            if not (server['address'] == 'local' and server['players'] == [owner]
                    and server['name'] == bridge['player'] == owner
                    and bridge['instance'] == INSTANCE and bridge['epoch'] == epoch
                    and bridge['inWorld'] is True):
                return dict(info, reason='owner_mismatch')
        hurts = players[0]['hurts']
        if not isinstance(hurts, list) or len(hurts) > 64:
            return dict(info, reason='invalid_history')
        totals = {}
        records = []
        for hit in hurts:
            t, source, taken = hit['t'], hit['source'], hit['taken']
            if (type(t) is not int or not isinstance(source, str) or type(taken) not in (int, float)
                    or not math.isfinite(taken) or taken < 0):
                return dict(info, reason='invalid_hit')
            # 'taken' includes absorption. 'source' is a damage type, not
            # the identity of the attacker. Armor values can be cached.
            records.append({k:hit[k] for k in ('t','source','amount','taken','blocked','health','hurt',
                                               'fire_ticks','knockback') if k in hit})
            totals[source] = totals.get(source,0) + taken
        json.dumps(records, allow_nan=False)
        return dict(info, available=True, possiblyTruncated=len(hurts)==64,
                    takenByType=totals, records=records)
    except Exception:
        # Diagnostics must not prevent restoration or create win evidence.
        return dict(info, reason='read_or_schema_error')


def podium_sites(cells, pos, pick):
    """Geometric observations only. No path, safety or visibility claim."""
    world = {tuple(b[:3]):b[3].split('[')[0] for b in cells}
    rock = 'minecraft:bedrock'
    column = [y for (x,y,z),v in world.items() if x==z==0 and v==rock]
    if not column or not all(world.get((0,max(column)-i,0))==rock for i in range(4)):
        return None
    y = max(column)-3
    sites = {}
    for dx,dz,name in ((1,0,'east'),(-1,0,'west'),(0,1,'south'),(0,-1,'north')):
        stand = (2*dx,y,2*dz)
        support = (3*dx,y,3*dz)
        foot, head = (3*dx,y+1,3*dz), (4*dx,y+1,4*dz)
        blocked = [world.get(p) for p in (stand,(stand[0],y+1,stand[2]),foot,head)]
        if world.get((stand[0],y-1,stand[2])) != rock or world.get(support) != rock:
            sites[name] = 'missing_support'
        elif any(blocked[:2]):
            sites[name] = 'stance_obstructed'
        elif all(cell == 'minecraft:white_bed' for cell in blocked[2:]):
            sites[name] = 'bed_observed'
        elif any(blocked[2:]):
            sites[name] = 'footprint_obstructed'
        else:
            sites[name] = 'clear'
        # Lower bound from horizontal distance to the nearest block face.
        # Being inside it does not prove a clear ray or a reachable route.
        x,z = support[0],support[2]
        if sites[name] == 'clear':
            if math.hypot(max(x-pos[0],pos[0]-x-1,0), max(z-pos[2],pos[2]-z-1,0)) > 4.5:
                sites[name] = 'clear_out_of_reach'
            elif pick == list(support):
                sites[name] = 'clear_aimed_at_support'
    return dict(standY=y, orientations=sites, fire=podium_fire(cells))


def diagnostics(status, player, last, cells):
    """Use only responses already collected by the scorer. No extra polls."""
    try:
        p = status['player']
        pos = p['position']
        pick = (status.get('target') or {}).get('pos')
        fireballs = []
        for shot in status.get('projectiles', []):
            if shot.get('kind') not in ('DragonFireball','minecraft:dragon_fireball'):
                continue
            fireballs.append(dict(id=shot.get('id'), pos=shot['position'], velocity=shot.get('velocity'),
                                  distance=round(math.dist(pos,shot['position']),2)))
        # status.projectiles excludes lingering clouds. A cached plan snapshot
        # can supply extra sightings, but never proves their current locations.
        cached = None
        reply = (last or {}).get('reply') or {}
        if isinstance(reply,dict) and isinstance(reply.get('entities'),list):
            sightings = [{k:e.get(k) for k in ('type','id','distance','pos','hostile')}
                         for e in reply['entities'] if e.get('type') in
                         ('minecraft:enderman','minecraft:dragon_fireball','minecraft:area_effect_cloud')]
            cached = dict(planTick=(last.get('lastPlanSnapshot') or {}).get('tick'), pos=reply.get('block'),
                          sightings=sightings[:8])
        values = dict(clientTick=status.get('ticks'), pos=pos, velocity=p.get('velocity'), grounded=p.get('on_ground'),
                      hurtTime=player.get('hurt_time'), food=p.get('food'), saturation=player.get('saturation'),
                      shieldCooldown=player.get('shield_cooldown'), aimedBlock=pick,
                      dragonFireballs=sorted(fireballs,key=lambda f:f['distance'])[:4],
                      cachedPlan=cached, podium=podium_sites(cells,pos,pick) if cells else None)
        json.dumps(values, allow_nan=False)
        return values
    except Exception:
        return None


class DragonContact:
    """Passive samples, not a hit ledger. Campaign, combat and boss clocks differ."""
    def __init__(self):
        self.previous = None

    def sample(self, boss, last, combat):
        try:
            root = boss.get('id')
            if type(root) is not int or root <= 0:
                self.previous = None
                return None
            order = ((combat.get('order') or {}).get('target') or {}).get('entity')
            # Do not serialize arbitrary UUIDs or names from non-dragon orders.
            def part(value):
                return {str(root+i): name for i,name in enumerate(('root','head','neck'))}.get(str(value))
            current = part(order)
            last = last or {}
            plan = (last.get('lastPlanSnapshot') or {}).get('tick')
            reference = part((last.get('next') or {}).get('uuid'))
            contact = combat.get('dragonContact') or {}
            previous = self.previous if self.previous and self.previous[0] == root else None
            old = previous[1] if previous else None
            self.previous = (root, current)
            if not (current or old or reference or boss.get('phase') in (2,3,*PERCH)):
                return None
            # Never project the boss center onto a missing part. Only accept
            # the matching network ID from the current native snapshot.
            boxes = {}
            for key, identifier in [('head',root+1),('neck',root+2)]:
                rows = [p for p in contact.get('parts',[]) if p.get('id') == identifier]
                if len(rows) != 1:
                    continue
                row = rows[0]
                distance = row['distance']
                if len(row['pos']) == 3 and distance >= 0 and row['width'] > 0 and row['height'] > 0:
                    boxes[key] = dict(id=identifier, pos=[round(x,3) for x in row['pos']],
                                      size=[row['width'],row['height']], distance=round(distance,4),
                                      withinReach=distance <= contact['reach'])
            sample = dict(tick=contact.get('tick'), phase=contact.get('phase'),
                          planTick=plan, reference=reference, order=current, target=part(combat.get('targetId')),
                          sampledOrderChange=[old,current] if old != current else None,
                          movement=combat.get('movementState'), releases=combat.get('rangedReleases'),
                          picked=part(contact.get('crosshairId')), **boxes)
            sample.update({k:contact[k] for k in ('eye','reach','crosshairId','held','strength','usingItem')
                           if k in contact})
            json.dumps(sample, allow_nan=False)
            return sample
        except (TypeError, AttributeError, KeyError, ValueError, OverflowError):
            self.previous = None
            return None


def cycle_parts(boss, combat):
    """Reuse this sample's combat receipt. Only the two matched dragon parts."""
    root = boss.get("id")
    if (type(root) is not int or root <= 0 or type(boss.get("phase")) is not int
            or boss["phase"] not in (2, 3, *PERCH)):
        return {}
    contact = combat.get("dragonContact")
    if not isinstance(contact, dict) or type(contact.get("tick")) is not int or contact["tick"] < 0:
        return {}
    parts = contact.get("parts")
    if not isinstance(parts, list) or len(parts) > 9:
        return {}
    data = dict(tick=contact["tick"])
    if type(contact.get("phase")) is int and 0 <= contact["phase"] <= 10:
        data["phase"] = contact["phase"]
    for offset, name in enumerate(("head", "neck"), 1):
        hits = [p for p in parts if isinstance(p, dict)
                and type(p.get("id")) is int and p["id"] == root+offset]
        if len(hits) != 1:
            continue
        pos = hits[0].get("pos")
        if (isinstance(pos, list) and len(pos) == 3
                and all(type(x) in (int,float) and abs(x) <= 3e7 for x in pos)):
            data[name] = [round(x,4) for x in pos]
    return {"_cycleParts": data}


class CycleStop:
    """Latch a disqualification, never a provisional success or transient hazard."""
    def __init__(self, recorder):
        self.recorder = recorder
        self.reason = self.terminal_at = None

    def update(self, elapsed, cleared, report):
        report = report or {}
        # Native stop() increments failures irreversibly. The other terminal
        # states can ALSO follow a killing blow. Never treat phase 9, a missing
        # boss observation or the last spent bed alone as a failed cycle.
        failures = report.get('failures')
        terminal = type(failures) is int and failures > 0
        if report.get('status') in ('window_closed', 'exhausted'):
            hits, damage = report.get('confirmed'), report.get('bossDamage')
            # Even allowing classify() its full one-point tolerance per
            # confirmed blast, a terminal report must support >=199 damage.
            terminal |= (type(hits) is int and (hits == 0 or
                         hits > 0 and type(damage) in (int, float) and damage + hits < 199))
        if cleared:
            self.reason = self.reason or 'crystal_clearance'
        if bow_used(report):
            self.reason = self.reason or 'bow_fallback'
        if terminal and self.terminal_at is None:
            self.terminal_at = elapsed
            self.reason = self.reason or report.get('status') or 'terminal_failure'
        # A cleared cap alone must not truncate an upcoming landing. A
        # terminal report can also occur before the dragon ever approaches.
        return bool(self.reason and (self.recorder.closed or
                    self.terminal_at is not None and elapsed - self.terminal_at >= 10))


def arrival_sample(metrics, elapsed, island, hp, stock, report):
    """Times are first observations. Arrow net loss is not a release counter."""
    if island:
        metrics.setdefault('islandSeconds', elapsed)
    metrics['minimumHealth'] = min(metrics.get('minimumHealth', hp), hp)
    metrics['bedsRemaining'] = stock.get('white_bed', 0)
    metrics['arrowsRemaining'] = stock.get('arrow', 0)
    if metrics['arrowsRemaining'] < MINIMAL_ARROWS:
        metrics.setdefault('firstArrowLossSeconds', elapsed)
    if not report:
        return
    if report.get('confirmed', 0) > 0:
        metrics.setdefault('firstBedHitSeconds', elapsed)
    if report.get('terminal'):
        metrics.setdefault('firstTerminalSeconds', elapsed)
        metrics.setdefault('terminalStatus', report.get('status'))
    for key in ('placed', 'confirmed', 'bossDamage', 'beforePerch', 'firstPerch'):
        if key in report:
            metrics[key] = report[key]


def timing(first, last):
    ticks = last['gameTick'] - first['gameTick']
    elapsed = last['seconds'] - first['seconds']
    check(ticks > 0 and elapsed > 0, 'Missing measured End interval')
    return dict(gameTicks=ticks, gameSeconds=ticks/20, effectiveTPS=round(ticks/elapsed, 2))


def score(epoch, seconds, cycle=False, stop_failed=None, elevated=False, arrival_beds=0, warm_seq=None, scale=1):
    check_arrival(arrival_beds, not cycle)
    check(not elevated or cycle, '--elevated-cycle requires --bed-cycle')
    check(stop_failed is None or cycle, '--stop-failed-cycle requires --bed-cycle')
    verify(epoch)
    first_input = inputs = ctl('input-log')['last']
    check(warm_seq is None or first_input == warm_seq, 'Input during warm handoff')
    events = ctl('events')['last']
    win_screen = False
    settling = None
    previous = counts()
    spent = 0
    first_sample = None
    began = time.monotonic()
    start = call('agent.campaign_start', goal='credits', allowBreak=True,
                 allowPlace=True, seconds=seconds, autoRespawn=False, **(dict(suppliedBedCycle=True) if cycle or arrival_beds else {}),
                 **(dict(suppliedElevatedCycle=True) if elevated else {}))
    check(start.get('active'), start)
    seen, burning, cleared = {}, set(), set()
    hp, island, exit_seen = [], False, False
    arrival = {}
    contact = None if cycle else DragonContact()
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
        status = ctl('status')
        fight = status['fight']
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
        podium = None
        if st['dimension'] == END and abs(x) < 20 and abs(z) < 20:
            scan = ctl('blocks', -4, y-12, -4, 4, y+12, 4)
            exit_seen |= 'minecraft:end_portal' in scan['counts']
            podium = scan.get('blocks')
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
        if arrival_beds:
            arrival_sample(arrival, elapsed, island, p['health'], stock, c.get('dragonCycle'))
        if cycle:
            # Keep the observer independent from native release requests.
            # An arrow can miss, be spent during fallback or later be recovered.
            loss = previous.get('arrow', 0) - stock.get('arrow', 0)
            if loss > 0:
                spent += loss
                emit('cycle_ammo_loss', seconds=elapsed, lost=loss, arrowsSpent=spent)
            if spent:
                c['dragonCycle'] = dict(c.get('dragonCycle') or {}, arrowsSpent=spent)
        gained = {k: n - previous.get(k, 0) for k, n in stock.items() if n > previous.get(k, 0)}
        if gained:
            emit('inventory_gain', seconds=elapsed, items=gained)
        previous = stock
        sample = dict(seconds=elapsed)
        if scale > 1:
            sample['gameTick'] = status['ticks']
            if first_sample is None:
                first_sample = sample
        emit('sample', **sample, pos=[x,y,z], hp=p['health'], screen=st['screen'],
             dimension=st['dimension'], floor=floor, island=island, arrows=stock.get('arrow', 0),
             phase=c.get('phase'), steps=c.get('steps'), last=c.get('lastResult'),
             crystals=crystals, dragon=boss, exitSeen=exit_seen,
             dragonCycle=c.get('dragonCycle'), beds=stock.get('white_bed', 0),
             target=(combat.get('order') or {}).get('target'), attacks=combat.get('attacks'),
             targetId=combat.get('targetId'), selfDefense=combat.get('selfDefense'),
             attackState=combat.get('attackState'),
             observations=diagnostics(status, p, c.get('lastResult'), podium),
             **(dict(dragonContact=contact.sample(boss, c.get('lastResult'), combat)) if contact else cycle_parts(boss, combat)))
        early = stop_failed is not None and stop_failed.update(elapsed, cleared, c.get('dragonCycle'))
        # Screen and campaign replies are sampled from different ticks.
        # Keep auditing during a bounded handoff between the two.
        if not early and (win_screen or c.get('complete') or st['screen'] == 'win') and not (
                win_screen and st['screen'] == 'win' and c.get('complete')):
            if settling is None:
                settling = elapsed + 1.5
            if elapsed < settling:
                time.sleep(.1 / scale)
                continue
        if early or not c['active'] or st['screen'] in ('win', 'dead') or elapsed >= seconds:
            success = bool(st['screen'] == 'win' and st['dimension'] == END and c.get('complete')
                           and c.get('creditsSeen') and c.get('visitedEnd') and win_screen)
            failure = {}
            if stop_failed is not None and stop_failed.reason:
                success = False
                failure = dict(cycleFailure=stop_failed.reason, stoppedEarly=early,
                               terminalAt=stop_failed.terminal_at)
            if scale > 1 and first_sample is not sample:
                failure['timing'] = timing(first_sample, sample)
            emit('result', ok=success, **failure, **(dict(arrival=arrival) if arrival_beds else {}),
                 initialInputSeq=first_input, inputSeq=inputs, eventSeq=events, seconds=elapsed, campaign=c, island=island,
                 crystalSightings=seen, clearedCaps=sorted(cleared), dragonHpRange=[min(hp),max(hp)] if hp else None,
                 exitSeen=exit_seen, nav=call('baritone.get_status'))
            return success
        time.sleep(.65 / scale)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--arrival-beds', type=int, choices=ARRIVAL_BEDS, default=0,
                        help='Add stored beds to a minimal End kit and allow normal combat fallback.')
    parser.add_argument('--warm-start', action='store_true', help='Supplied cycle from a stationary loaded platform.')
    parser.add_argument('--mixed-fight', action='store_true')
    parser.add_argument('--bed-cycle', action='store_true')
    parser.add_argument('--elevated-cycle', action='store_true')
    parser.add_argument('--minimal-kit', action='store_true',
                        help='Ordinary End only. Supply iron armor, stone axe, 24 arrows and two steaks.')
    parser.add_argument('--iron-kit', action='store_true',
                        help='Only for --bed-cycle. Supply full iron armor, iron sword and pickaxe, and six beds.')
    parser.add_argument('--stop-failed-cycle', action='store_true',
                        help='Only for --bed-cycle. Collect first-window evidence before stopping a failed attempt.')
    parser.add_argument('--epoch', required=True)
    parser.add_argument('--seconds', type=int, default=90)
    args = parser.parse_args()
    check_arrival(args.arrival_beds, args.minimal_kit)
    if args.warm_start and not args.bed_cycle:
        parser.error('--warm-start requires --bed-cycle')
    if args.minimal_kit and args.bed_cycle:
        parser.error('--minimal-kit requires ordinary End')
    if args.elevated_cycle and not args.bed_cycle:
        parser.error('--elevated-cycle requires --bed-cycle')
    if args.iron_kit and not args.bed_cycle:
        parser.error('--iron-kit requires --bed-cycle')
    if args.stop_failed_cycle and not args.bed_cycle:
        parser.error('--stop-failed-cycle requires --bed-cycle')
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
    started = False
    try:
        clock = {}
        prepared = setup(epoch, args.bed_cycle, args.iron_kit, args.elevated_cycle, args.minimal_kit, args.arrival_beds, args.warm_start, clock=clock, **(dict(mixed=True) if args.mixed_fight else {}))
        if args.warm_start:
            warm, baseline = prepared
            handoff = dict(warm_seq=warm['inputSeq'])
        else:
            baseline = damage_baseline(epoch)
            handoff = {}
        if clock:
            handoff['scale'] = clock['multiplier']
        started = True
        if not args.bed_cycle:
            return score(epoch, args.seconds, **handoff, **(dict(arrival_beds=args.arrival_beds) if args.arrival_beds else {}))
        stop = threading.Event()
        with ThreadPoolExecutor(max_workers=3) as pool:
            recorder = OpportunityRecorder(pool, clock.get("multiplier", 1))
            observer = pool.submit(witness, stop, recorder)
            try:
                if args.stop_failed_cycle:
                    won = score(epoch, args.seconds, True, CycleStop(recorder), elevated=args.elevated_cycle, **handoff)
                else:
                    won = score(epoch, args.seconds, True, elevated=args.elevated_cycle, **handoff)
            finally:
                stop.set()
            trace = observer.result()
            emit('cycle_trace', trace=trace, opportunities=recorder.report())
        # Only the disposable wrapper can audit the saved game after shutdown.
        return won
    except Exception as error:
        emit('failure', ok=False, error=str(error))
        raise
    finally:
        st = verify(epoch)
        call('agent.campaign_cancel')
        check(call('agent.campaign_status').get('active') is False, 'campaign still running')
        damage = stopped_hurts(baseline, epoch) if started else None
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
        emit('restored', dimension=guard()['dimension'], difficulty=difficulty, spawning=spawning, serverDamage=damage)


if __name__ == '__main__':
    raise SystemExit(0 if main() else 1)
