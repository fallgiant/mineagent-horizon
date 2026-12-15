"""Private 26.3 duels. See docs/duel.md. Only 'run' starts processes."""
import argparse
import concurrent.futures
from dataclasses import dataclass
from statistics import median
import hashlib
import json
import math
import os
from pathlib import Path
import queue
import re
import subprocess
import tempfile
import threading
import time
import uuid

import mq
from qa_display import private_display

ROOT = Path.home() / '.local/state/horizon-duels'
VERSIONS = Path.home() / '.local/share/horizon-launcher/versions'
BASE = VERSIONS / 'nightly-2026-12-13-7ec3f5b/.local'
RESOURCES = BASE / 'horizon-client/26.3'
JAR = BASE / 'minecraft/26.3/jars/server.jar'
JAVA = '/usr/lib/jvm/java-25-openjdk/bin/java'
PORT = 29563
ADDRESS = f'127.0.0.1:{PORT}'
NAMES = ('DuelQA_A', 'DuelQA_B')
LOW_MEMORY = dict(
    java=['-Xmx768M', '-XX:ActiveProcessorCount=2', '-XX:+UseSerialGC',
          '-Dio.netty.eventLoopThreads=2'],
    client_env=dict(RAYON_NUM_THREADS='2', LP_NUM_THREADS='2', MALLOC_ARENA_MAX='2'),
    min_tps=18, max_tps=22, max_gap_s=.5, max_probe_s=.25, max_start_skew_ms=50)
PROPERTIES = f"""server-ip=127.0.0.1
server-port={PORT}
online-mode=false
enforce-secure-profile=false
white-list=true
enforce-whitelist=true
max-players=2
enable-rcon=false
enable-query=false
management-server-enabled=false
enable-status=false
spawn-protection=0
gamemode=survival
force-gamemode=true
difficulty=normal
level-type=minecraft:flat
level-seed=76301
view-distance=5
simulation-distance=5
"""
ARMOR = {'armor.head': 'iron_helmet', 'armor.chest': 'iron_chestplate',
         'armor.legs': 'iron_leggings', 'armor.feet': 'iron_boots'}
KITS = {
    'sword': {**ARMOR, 'hotbar.0': 'diamond_sword'},
    'auto': {**ARMOR, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'diamond_axe',
             'weapon.offhand': 'shield'},
}
# The same fixed profiles drive both the setup and the pre-bout audit.
# Extra stack counts are separate so inventory verification includes ammo.
KITS.update({
    'axe': {**ARMOR, 'hotbar.0': 'diamond_axe'},
    'shield': {**ARMOR, 'hotbar.0': 'diamond_sword', 'weapon.offhand': 'shield'},
    'bow': {**ARMOR, 'hotbar.0': 'bow', 'hotbar.1': 'iron_sword', 'hotbar.2': 'arrow'},
    'crossbow': {**ARMOR, 'hotbar.0': 'crossbow', 'hotbar.1': 'iron_sword', 'hotbar.2': 'arrow'},
    'cobweb': {**ARMOR, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'cobweb'},
    'recovery': {**ARMOR, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'golden_apple'},
    'elytra': {**ARMOR, 'armor.chest': 'elytra', 'hotbar.0': 'diamond_sword'},
    'mace': {**ARMOR, 'hotbar.0': 'mace', 'hotbar.1': 'wind_charge'},
})
# Specialist kits need a matching arena and opponent. Keep --kits and
# historical schedules unchanged, and expose them via --scenarios only.
MIRRORS = tuple(KITS)
DIAMOND = {slot: item.replace('iron_', 'diamond_') for slot, item in ARMOR.items()}
KITS.update({
    'crystal': {**DIAMOND, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'end_crystal',
                'weapon.offhand': 'totem_of_undying'},
    'high-bow': {**DIAMOND, 'hotbar.0': 'bow', 'hotbar.1': 'diamond_sword',
                 'hotbar.2': 'arrow', 'weapon.offhand': 'totem_of_undying'},
    'fire': {**ARMOR, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'flint_and_steel'},
    'shield-meal': {**ARMOR, 'hotbar.0': 'diamond_sword', 'hotbar.1': 'golden_apple',
                    'weapon.offhand': 'shield'},
})
STYLES = {'recovery': 'sword', 'high-bow': 'bow', 'shield-meal': 'shield'}
STACKS = {'arrow': 24, 'cobweb': 4, 'wind_charge': 3, 'end_crystal': 2}
SLOTS = {'hotbar.0': 0, 'hotbar.1': 1, 'hotbar.2': 2, 'armor.head': 39, 'armor.chest': 38,
         'armor.legs': 37, 'armor.feet': 36, 'weapon.offhand': 40}


@dataclass(frozen=True)
class Trial:
    scenario: str
    kits: tuple[str, str]
    offsets: tuple[int, int]
    gap: int

    def yaws(self, sides):
        return tuple(((-90 if x < 0 else 90) + offset + 180) % 360 - 180
                     for x, offset in zip(sides, self.offsets))


# Profiles describe actual equipment and policy, not assumed human skill.
SCENARIOS = {t.scenario: t for t in (
    Trial('close-turn', ('sword', 'sword'), (135, 0), 4),
    Trial('shield-break', ('axe', 'shield'), (0, 0), 7),
    Trial('bow-rush', ('bow', 'auto'), (0, 30), 18),
    Trial('crossbow-flank', ('crossbow', 'sword'), (85, -35), 14),
    Trial('web-control', ('cobweb', 'axe'), (0, 0), 6),
    # Unshielded opening inside launch range, alongside the shield counter.
    Trial('wind-open', ('mace', 'sword'), (0, 0), 4),
    Trial('wind-mace', ('mace', 'auto'), (0, 0), 5),
    Trial('strafe-turn', ('sword', 'sword'), (90, -90), 7),
    Trial('web-rush', ('cobweb', 'sword'), (0, 0), 5),
    Trial('heal-turn', ('recovery', 'recovery'), (50, -50), 12),
    Trial('elytra-dive', ('elytra', 'bow'), (0, 0), 22),
    Trial('crystal-ledge', ('crystal', 'high-bow'), (0, 0), 4),
    Trial('fire-rush', ('fire', 'auto'), (0, 0), 4),
    Trial('guard-volley', ('crossbow', 'shield'), (0, 110), 16),
    Trial('guard-recovery', ('axe', 'shield-meal'), (0, -90), 5),
    Trial('adaptive', ('auto', 'sword'), (45, -45), 10),
)}


def mirror(kit):
    require(kit in MIRRORS, 'Invalid mirror kit')
    return Trial(kit, (kit, kit), (0, 0), 10)


def schedule(args):
    trials = ([SCENARIOS[k] for k in args.scenarios] if args.scenarios else
              [mirror(k) for k in args.kits or ('sword', 'auto')])
    for pair in range(args.pairs):
        for trial in trials:
            # Cross both role assignments with both physical sides. Builds
            # and modes remain attached to the client under evaluation.
            swap = Trial(trial.scenario, trial.kits[::-1], trial.offsets[::-1], trial.gap)
            for t in dict.fromkeys((trial, swap)):
                sides = (0.5 - t.gap / 2, 0.5 + t.gap / 2)
                for positions in (sides, sides[::-1]):
                    yield pair, t, positions


STATS = {'deaths': 'deathCount', 'kills': 'playerKillCount',
         'dealt': 'minecraft.custom:minecraft.damage_dealt',
         'wind_uses': 'minecraft.used:minecraft.wind_charge',
         'web_uses': 'minecraft.used:minecraft.cobweb',
         'apple_uses': 'minecraft.used:minecraft.golden_apple',
         'crystal_uses': 'minecraft.used:minecraft.end_crystal',
         'totem_uses': 'minecraft.used:minecraft.totem_of_undying',
         'fire_uses': 'minecraft.used:minecraft.flint_and_steel',
         'shield_blocked': 'minecraft.custom:minecraft.damage_blocked_by_shield',
         'flight_cm': 'minecraft.custom:minecraft.aviate_one_cm'}


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def prepare():
    ROOT.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(not ROOT.is_symlink() and ROOT.stat().st_uid == os.getuid()
            and not ROOT.stat().st_mode & 0o077, 'Need private lab directory')
    print(ROOT, flush=True)
    # Deliberately leave eula.txt to the operator.
    template = ROOT / 'server.properties.template'
    if not template.exists():
        with template.open('x') as file:
            file.write(PROPERTIES)
    require(template.read_text() == PROPERTIES, 'Stale lab template')
    with JAR.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    require(digest ==
            'd052f14d7a173734fba553711e5b570162e2f2a313267ee31a21b975a679be64',
            'Expected the pinned vanilla 26.3 server jar')
    require(os.access(JAVA, os.X_OK) and (RESOURCES / 'horizon-resources.json').is_file(),
            'Missing Java 25 or Horizon resources')


def build(version):
    require(re.fullmatch(r'native-7ec3f5b-[0-9a-f]+', version), 'Invalid build')
    folder = VERSIONS / version
    record = json.loads((folder / 'native-mods.json').read_text())
    require([m['id'] for m in record['mods']] == ['mineagent']
            and os.access(folder / 'horizon-client', os.X_OK), 'Need MineAgent only')
    return folder


def whitelist():
    return [dict(name=n, uuid=str(uuid.UUID(bytes=hashlib.md5(
        ('OfflinePlayer:' + n).encode()).digest(), version=3))) for n in NAMES]


def stop(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(8)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()


class Server:
    def __init__(self, path, low_memory=False):
        self.lag_warnings = 0
        flags = LOW_MEMORY["java"] if low_memory else ["-Xmx2G"]
        self.lines = queue.Queue()
        self.path = path
        self.needs_rinse = False
        (path / 'server.properties').write_text(PROPERTIES)
        (path / 'whitelist.json').write_text(json.dumps(whitelist()))
        self.proc = subprocess.Popen(
            [JAVA, '-Djava.net.preferIPv4Stack=true', *flags, '-jar', JAR, 'nogui'],
            cwd=path, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT, text=True, errors='replace',
            env={'HOME': str(path), 'PATH': '/usr/bin', 'LANG': 'C.UTF-8'})
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        with (self.path / 'console.log').open('w', buffering=1) as log:
            for line in self.proc.stdout:
                log.write(line)
                self.lines.put(line.rstrip())
            self.lines.put(None)

    def until(self, pattern, timeout=10):
        lines = []
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                line = self.lines.get(timeout=max(0, end - time.monotonic()))
            except queue.Empty:
                break
            require(line is not None, f'Server exited, see {self.path}/console.log')
            if "Can't keep up!" in line:
                self.lag_warnings += 1
            lines.append(line)
            if re.search(pattern, line):
                return lines
        raise RuntimeError(f'Server timeout waiting for {pattern}: {lines[-3:]}')

    def batch(self, commands, roster=NAMES):
        self.proc.stdin.write('\n'.join([*commands, 'list', '']))
        self.proc.stdin.flush()
        lines = self.until(r'There are \d+ of a max of 2 players online:')
        names = lines[-1].split('players online:')[-1].strip()
        require(sorted(names.split(', ') if names else []) == sorted(roster), lines[-1])
        return '\n'.join(lines)

    def ready(self):
        self.until(r'Done \(', 180)
        # Check the actual listener inode belongs to this JVM before connecting.
        sockets = set()
        for fd in Path(f'/proc/{self.proc.pid}/fd').iterdir():
            try:
                sockets.add(os.readlink(fd))
            except FileNotFoundError:
                continue
        listeners = [row[1] for table in ('tcp', 'tcp6')
                     for line in Path('/proc/net', table).read_text().splitlines()[1:]
                     if (row := line.split())[3] == '0A' and f'socket:[{row[9]}]' in sockets]
        require(listeners == [f'0100007F:{PORT:04X}'], f'Unexpected listeners {listeners}')
        self.batch(['forceload add -16 -16 15 15'], ())
        time.sleep(2)
        rules = {'spawn_mobs': 'false', 'natural_health_regeneration': 'false',
                 'keep_inventory': 'true', 'pvp': 'true', 'immediate_respawn': 'false'}
        out = self.batch([
            *(f'gamerule minecraft:{k} {v}' for k, v in rules.items()),
            *(f'gamerule minecraft:{k}' for k in rules),
            'fill -15 99 -15 15 116 15 stone hollow',
            'fill -14 116 -14 14 116 14 air',
            'setworldspawn 0 100 0', 'kill @e[type=!minecraft:player]',
            *(f'scoreboard objectives add {key} {value}' for key, value in STATS.items())
        ], ())
        for k, v in rules.items():
            require(f'{k} is currently set to {v}' in out, f'Unverified rule {k}')
        require('Successfully filled' in out, 'Arena creation failed')

    def scores(self):
        out = self.batch([f'scoreboard players get {n} {k}' for n in NAMES for k in STATS])
        return parse_scores(out)

    def close(self):
        try:
            if self.proc.poll() is None:
                self.proc.stdin.write('stop\n')
                self.proc.stdin.flush()
                self.proc.wait(30)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            pass
        finally:
            stop(self.proc)


def parse_scores(out):
    scores = {}
    for name in NAMES:
        scores[name] = {}
        for key in STATS:
            matches = re.findall(rf'\b{name} has (\d+) \[?{key}\]?\s*$', out, re.M)
            require(len(matches) == 1, f'Missing or ambiguous score {name} {key}')
            scores[name][key] = int(matches[0])
    return scores


def launch(path, name, folder, agent_display=False, low_memory=False):
    home = path / name
    home.mkdir()
    env = dict(HOME=str(home), INST_DIR=str(home), MINEAGENT_INSTANCE=name,
               HORIZON_HOME=str(home), XDG_RUNTIME_DIR=str(mq.RUN.parent),
               LD_LIBRARY_PATH=str(folder), PATH='/usr/bin', LANG='C.UTF-8')
    if low_memory:
        env.update(LOW_MEMORY['client_env'])
    graphics = ['--headless']
    if agent_display and name == NAMES[1]:
        env.update(private_display())
        graphics = ['--width', '854', '--height', '480']
    with (home / 'client.log').open('w') as log:
        return subprocess.Popen(
            [folder / 'horizon-client', *graphics, '--no-pause', '--game-dir', home,
             '--resources', RESOURCES, '--render-distance', '5', '--name', name,
             '--control-socket', mq.RUN / f'{name}.control.sock', '--server', ADDRESS],
            cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)


def watch_events(previous=None):
    """Reject manual intervention on the visible client, including between bouts."""
    args = () if previous is None else ('--since', previous)
    reply = mq.ctl('events', *args, instance=NAMES[1], timeout=5)
    require(isinstance(reply, dict) and reply.get('ok', True) and not reply.get('error')
            and type(reply.get('last')) is int and reply['last'] >= 0, 'Missing display events')
    if previous is not None:
        for event in reply['events']:
            previous += 1
            require(event['seq'] == previous, 'Display event gap')
            require(event['event'] != 'user-input', 'Manual intervention during visible duel')
        require(previous == reply['last'], 'Missing display event evidence')
    return reply['last']


def call(name, tool, **args):
    r = mq.call(tool, instance=name, timeout=4, **args)
    require(isinstance(r, dict) and 'error' not in r, f'{name} {tool}: {r}')
    return r


def state(name):
    s = call(name, 'game.get_state')
    require(s['instance'] == name and s['player'] == name and s['inWorld']
            and not s['creative'], f'Wrong client or world for {name}')
    return s


def joined(clients):
    for _ in range(180):
        require(all(p.poll() is None for p in clients), 'Client exited, see client.log')
        try:
            for name in NAMES:
                info = mq.ctl('status', instance=name, timeout=3)['server']
                if not info or not info['loaded'] or len(info['players']) < 2:
                    break
                require(info['address'] == ADDRESS and info['name'] == name
                        and sorted(info['players']) == list(NAMES),
                        f'Unexpected connection {info}')
                state(name)
            else:
                return
        except (OSError, KeyError, TypeError):
            pass
        time.sleep(.5)
    raise RuntimeError('Join timeout, see client.log')


def spawn_height(kit):
    return {'elytra': 103, 'high-bow': 101}.get(kit, 100)


def crystal_ledge(trial, sides):
    # The high ground and lip follow the defender through every role and
    # side swap. The low player's eye sees the top of the lip at range 3.
    high = sides[trial.kits.index('high-bow')]
    sign = 1 if high > 0 else -1
    lo, hi = sorted((sign, 6*sign))
    return (f'fill {lo} 100 -2 {hi} 100 2 obsidian',
            [f'execute if block {x} 100 0 minecraft:obsidian' for x in (sign, sign*2)])


def fixture(server, trial, sides):
    for n in NAMES:
        call(n, 'agent.stop')
        call(n, 'combat.self_defense', enabled=False)
        if state(n)['dead']:
            call(n, 'player.respawn')
    time.sleep(1)
    # Before each start clear the previous bout's projectiles, webs and
    # lingering effects. Keep the containment wall above wind-charge height.
    commands = ['kill @e[type=!minecraft:player]', 'fill -14 100 -14 14 104 14 air']
    # A surviving player can still be burning. Extinguish both before
    # the next reset, never grant resistance or change a running bout.
    if server.needs_rinse is True:
        server.batch([*commands, 'fill -14 99 -14 14 99 14 stone',
                      'fill -14 100 -14 14 100 14 water',
                      *(f'tp {n} {x} 100 0.5' for n, x in zip(NAMES, (-2.5, 3.5)))])
        time.sleep(1)
    server.needs_rinse = trial.scenario in ('fire-rush', 'crystal-ledge')
    if trial.scenario == 'crystal-ledge':
        ledge, checks = crystal_ledge(trial, sides)
        commands.extend(['fill -14 99 -14 14 99 14 obsidian', ledge])
    for n, x, yaw, kit in zip(NAMES, sides, trial.yaws(sides), trial.kits):
        if kit == 'elytra':
            # A three-block drop allows ordinary descent or a glide. No launch
            # command, velocity effect, mid-bout blocks or forced engagement.
            commands.append(f'fill {math.floor(x)} 100 0 {math.floor(x)} 102 0 stone')
        commands += [f'effect clear {n}', f'clear {n}', f'tp {n} {x} {spawn_height(kit)} 0.5 {yaw} 0',
                     f'effect give {n} minecraft:instant_health 1 5 true',
                     f'effect give {n} minecraft:saturation 1 5 true']
        commands.extend(f'item replace entity {n} {slot} with minecraft:{item} {STACKS.get(item, 1)}'
                        for slot, item in KITS[kit].items())
        commands.extend(f'scoreboard players set {n} {k} 0' for k in STATS)
    server.batch(commands)
    for n in NAMES:
        mq.ctl('hotbar', 1, instance=n)
    time.sleep(1.5)
    # After a role reversal the previous pilot can still be falling as the
    # ledge disappears. Recenter both after the arena and loadouts settle.
    # The same position and orientation checks remain mandatory.
    server.batch([f'tp {n} {x} {spawn_height(kit)} 0.5 {yaw} 0'
                  for n, x, yaw, kit in zip(NAMES, sides, trial.yaws(sides), trial.kits)])
    time.sleep(.6)
    server.batch([f'effect clear {n}' for n in NAMES])
    if trial.scenario == 'crystal-ledge':
        out = server.batch(checks)
        require(len(re.findall(r'Test passed\s*$', out, re.M)) == len(checks),
                'Missing server confirmation of raised crystal fixture')
    require(all(not any(row.values()) for row in server.scores().values()), 'Dirty scores')
    for n, x, target, yaw, kit in zip(NAMES, sides, reversed(NAMES), trial.yaws(sides), trial.kits):
        s = state(n)
        items = sorted((i['slot'], i['item'], i['count']) for i in s['inventory'])
        expected = sorted((SLOTS[slot], 'minecraft:' + item, STACKS.get(item, 1))
                          for slot, item in KITS[kit].items())
        require(s['health'] == 20 and s['food'] == 20 and s['onGround'] and s['selected'] == 0
                and math.dist(s['position'], [x, spawn_height(kit), .5]) < .2
                and abs((s['yaw'] - yaw + 180) % 360 - 180) < 2 and abs(s['pitch']) < 2
                and items == expected
                and any(e['player'] and e.get('name') == target for e in s['entities']),
                f'Invalid starting state for {n}: {s}')
        require(call(n, 'combat.get_consent', player=target)['permittedByTrust'],
                f'Target unavailable for {n}')


def outcome(scores, scenario=None):
    a, b = (scores[n] for n in NAMES)
    if scenario in ('crystal-ledge', 'fire-rush'):
        # Burning or an explosion can kill without player attribution.
        # Preserve the death but never infer a winner from the survivor.
        require(all(type(p[k]) is int and p[k] in (0, 1) for p in (a, b) for k in ('kills', 'deaths'))
                and a['kills'] <= b['deaths'] and b['kills'] <= a['deaths'], 'Invalid hazard scores')
        if a['kills'] != b['deaths'] or b['kills'] != a['deaths']:
            return 'unattributed_death'
    require(a['kills'] == b['deaths'] and b['kills'] == a['deaths']
            and max(a['kills'], b['kills']) <= 1, 'Unattributed death or extra kill')
    if a['kills'] == b['kills']:
        return 'double_ko' if a['kills'] else 'timeout'
    return NAMES[int(b['kills'] > 0)]


def opening_sample(elapsed, states):
    a, b = states
    x, _, z = a['position']
    u, _, v = b['position']
    return dict(seconds=round(elapsed, 3), horizontal_gap=round(math.hypot(x-u, z-v), 3),
                players={name: dict(height=round(s['position'][1]-100, 3),
                                    grounded=s['onGround'], hp=round(s['health'], 2))
                         for name, s in zip(NAMES, states)})


class Motion:
    """Resolve each fighter's own displacement along and across the prior
    opponent bearing. Positional estimates, never hit or keypress evidence.
    Skip air, damage knockback, missing frames and nearly coincident players.
    """

    def __init__(self):
        self.previous = None
        self.hurt_until = [0., 0.]
        self.side = [0, 0]
        self.until = [0., 0.]
        self.metrics = [dict(tracked_s=0., closing_s=0., approach_blocks=0.,
                             close_s=0., strafe_s=0., lateral_blocks=0., cuts=0,
                             pressure_s=0., strafe_pressure_s=0.,
                             strafe_damage_taken_hp=0., strafe_damage_dealt_hp=0.)
                        for _ in NAMES]
        self.strafing = [False, False]

    def record(self, now, states):
        # Snapshots only, so in-place changes to a feed cannot alter history.
        frame = [(tuple(s['position']), s.get('onGround', False), s['health'],
                  s.get('yaw')) for s in states]
        prev, self.previous = self.previous, (now, frame)
        if prev is None:
            return
        then, old = prev
        dt = now - then
        damage = [max(0., a[2]-b[2]) for a, b in zip(old, frame)]
        for i, m in enumerate(self.metrics):
            # Measure observed HP loss just after a strafe, without counting
            # the knockback itself as a successful evasive maneuver.
            if self.strafing[i] and 0 < dt <= .25:
                m['strafe_damage_taken_hp'] += damage[i]
                m['strafe_damage_dealt_hp'] += damage[1-i]
            self.strafing[i] = False
            if damage[i]:
                self.hurt_until[i] = now + .35
            (x, y, z), ground, _, yaw = old[i]
            (u, _, v), grounded, _, _ = frame[i]
            tx, ty, tz = old[1-i][0]
            gap = math.hypot(tx-x, tz-z)
            if not (0 < dt <= .25 and ground and grounded and now >= self.hurt_until[i]
                    and gap >= .75 and abs(y-ty) <= 1.5 and math.hypot(u-x, v-z) <= 8*dt):
                continue
            m['tracked_s'] += dt
            nx, nz = (tx-x)/gap, (tz-z)/gap
            advance = (u-x)*nx + (v-z)*nz
            across = (u-x)*nz - (v-z)*nx
            if gap > 3.3:
                if advance > dt:
                    m['closing_s'] += dt
                    m['approach_blocks'] += advance
                continue
            m['close_s'] += dt
            # Facing within 35 degrees at melee distance is a pressure
            # proxy only. Terrain and the hitbox can still prevent a hit.
            facing = yaw is not None and (
                nz*math.cos(math.radians(yaw)) - nx*math.sin(math.radians(yaw))
                >= math.cos(math.radians(35)))
            if facing:
                m['pressure_s'] += dt
            if abs(across) < 1.5*dt:
                continue
            self.strafing[i] = True
            m['strafe_s'] += dt
            m['lateral_blocks'] += abs(across)
            if facing:
                m['strafe_pressure_s'] += dt
            sign = 1 if across > 0 else -1
            if self.side[i] == -sign and now < self.until[i]:
                m['cuts'] += 1
            self.side[i], self.until[i] = sign, now + .35

    def report(self, index):
        return {k: round(v, 4) for k, v in self.metrics[index].items()}


def tick_snapshot(server):
    """Read each clock at the bout boundary only, timestamping replies individually."""
    start = time.monotonic()
    out = server.batch(['time query gametime'])
    matches = re.findall(r'\[Server thread/INFO\]: (?:System chat: )?The game time is '
                         r'(\d+) tick\(s\)\s*$', out, re.M)
    require(len(matches) == 1, 'Missing or ambiguous server game time')
    clocks = {'server': (int(matches[0]), time.monotonic())}
    for name in NAMES:
        ticks = mq.ctl('state', instance=name, timeout=3)['ticks']
        require(type(ticks) is int and ticks >= 0, f'Invalid tick count for {name}')
        clocks[name] = (ticks, time.monotonic())
    return clocks, time.monotonic() - start, server.lag_warnings


def performance(before, after, gap):
    rates = {}
    for name, (ticks, then) in before[0].items():
        end, now = after[0][name]
        elapsed = now - then
        require(elapsed > 0, 'Invalid tick window')
        rates[name] = dict(ticks=end-ticks, seconds=elapsed, tps=(end-ticks)/elapsed)
    return dict(clocks=rates, max_sample_gap_s=gap, max_probe_s=max(before[1], after[1]),
                lag_warnings=after[2]-before[2])


def check_performance(row):
    perf = row.get('performance', {})
    policy = LOW_MEMORY
    require(set(perf.get('clocks', {})) == {'server', *NAMES}
            and perf.get('lag_warnings') == 0
            and 0 <= perf.get('max_probe_s', math.inf) <= policy['max_probe_s']
            and 0 < perf.get('max_sample_gap_s', math.inf) <= policy['max_gap_s']
            and 0 <= row['start_skew_ms'] <= policy['max_start_skew_ms'],
            f'Missing timing evidence or lag during duel: {perf}')
    for name, clock in perf['clocks'].items():
        dt, ticks = clock['seconds'], clock['ticks']
        # Allow a single tick of endpoint quantization on short bouts.
        require(type(ticks) is int and ticks > 0 and dt > 0
                and row['seconds'] - .001 <= dt <= row['seconds'] + 1
                and clock['tps'] == ticks / dt
                and policy['min_tps'] * dt - 1 <= ticks <= policy['max_tps'] * dt + 1,
                f'Invalid or lagged {name} tick window: {clock}')


def peak_rss_kib(proc):
    status = Path(f'/proc/{proc.pid}/status').read_text()
    return int(re.search(r'^VmHWM:\s+(\d+) kB$', status, re.M)[1])


def bout(server, kit, sides, seconds, modes=('legit', 'legit'), low_memory=False):
    trial = mirror(kit) if isinstance(kit, str) else kit
    fixture(server, trial, sides)
    barrier = threading.Barrier(2, timeout=5)

    def engage(n, target):
        barrier.wait()
        sent = time.monotonic()
        kit = trial.kits[NAMES.index(n)]
        r = call(n, 'combat.start', player=target, mode=modes[NAMES.index(n)],
                 style=STYLES.get(kit, kit),
                 continuous=False, seconds=seconds)
        require(r['active'], f'Rejected order {r}')
        return sent, r

    low = [20, 20]
    transitions = [[], []]
    opening = []
    motion = Motion()
    distance = [0., 0.]
    previous = [None, None]
    travel = [0., 0.]
    try:
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            if low_memory:
                before = tick_snapshot(server)
            starts = list(pool.map(engage, NAMES, reversed(NAMES)))
            start = min(t for t, _ in starts)
            last_sample = max_gap = 0.
            while time.monotonic() - start < seconds:
                states = list(pool.map(state, NAMES))
                elapsed = time.monotonic() - start
                max_gap = max(max_gap, elapsed - last_sample)
                last_sample = elapsed
                motion.record(elapsed, states)
                if elapsed <= 3 and 'mace' in trial.kits:
                    # Diagnostic samples only. Keep hit attribution on the server.
                    opening.append(opening_sample(elapsed, states))
                for i, s in enumerate(states):
                    if previous[i] is not None:
                        distance[i] += math.dist(previous[i], s['position'])
                    previous[i] = s['position']
                    elapsed = time.monotonic() - start
                    if not transitions[i] or elapsed - transitions[i][-1][0] >= 1.0:
                        status = call(NAMES[i], 'combat.get_status')
                        transitions[i].append([
                            round(elapsed, 2), status.get('attackState') or s.get('combat'),
                            status.get('attacks'),
                            round(math.dist(states[0]['position'], states[1]['position']), 2)])
                    low[i] = min(low[i], s['health'])
                    travel[i] = max(travel[i], math.dist(s['position'], [sides[i], spawn_height(trial.kits[i]), .5]))
                if min(low) <= 0 or any(s['dead'] for s in states):
                    break
                time.sleep(.05)
            duration = time.monotonic() - start
    finally:
        for n in NAMES:
            call(n, 'agent.stop')
    timing = {}
    if low_memory:
        timing['performance'] = performance(before, tick_snapshot(server),
                                            max(max_gap, duration - last_sample))
    time.sleep(.4)
    scores = server.scores()
    check_metrics(trial, scores)
    result = outcome(scores, trial.scenario)
    for i, n in enumerate(NAMES):
        row = scores[n]
        initial = starts[i][1]
        final = call(n, 'combat.get_status')
        # Input counters are diagnostic only. Never turn a client click into a win.
        attempts = {k: final[k] - initial[k] for k in (
            'crits', 'utilityClicks', 'rangedReleases', 'projectileResponses', 'foodConsumed')
            if k in initial and k in final}
        row.update(mode=modes[i], kit=trial.kits[i], motion=motion.report(i), spawn_yaw=trial.yaws(sides)[i],
                   yaw_offset=trial.offsets[i], path_length=round(distance[i], 2),
                   samples=transitions[i], damage_hp=row.pop('dealt') / 10, min_hp=low[i],
                   max_displacement=round(travel[i], 3), spawn_x=sides[i],
                   attacks=final['attacks'] - initial['attacks'], technique_counts=attempts)
    return dict(**timing, kit=trial.scenario, scenario=trial.scenario, gap=trial.gap,
                outcome=result, seconds=round(duration, 3), players=scores, opening=opening,
                start_skew_ms=round(abs(starts[0][0] - starts[1][0]) * 1000, 2))


def movement_stats(players):
    # Report unavailable metrics as null for historical runs. Total times
    # provide the denominators, including fights with no melee engagement.
    frames = [p['motion'] for p in players if 'motion' in p]
    if not frames:
        return None
    total = {k: round(sum(f[k] for f in frames), 4) for k in Motion().metrics[0]}
    def ratio(k, d):
        return round(total[k]/total[d], 4) if total[d] else None
    return dict(bouts=len(frames), **total,
                close_strafe_fraction=ratio('strafe_s', 'close_s'),
                pressure_while_strafing=ratio('strafe_pressure_s', 'strafe_s'),
                pressure_fraction=ratio('pressure_s', 'tracked_s'))


def technique_usage(players):
    result = {}
    for score, kits in {
            'wind_uses': ('mace',), 'web_uses': ('cobweb',),
            'apple_uses': ('recovery', 'shield-meal'), 'flight_cm': ('elytra',),
            'crystal_uses': ('crystal',), 'fire_uses': ('fire',),
            'totem_uses': ('crystal', 'high-bow'),
            'shield_blocked': ('shield', 'shield-meal', 'auto')}.items():
        counts = [p[score] for p in players if p['kit'] in kits and score in p]
        if counts:
            result[score] = dict(eligible=len(counts), observed=sum(c > 0 for c in counts),
                                 total=sum(counts))
    return result


def summarize(rows, planned):
    """Keep timeouts in the denominator, with double KOs counted separately."""
    def stats(group):
        count = len(group)
        return dict(
            bouts=count,
            wind_open_bouts=sum(r['scenario'] == 'wind-open' for r in group),
            wind_open_with_use=sum(
                r['scenario'] == 'wind-open' and any(
                    p['kit'] == 'mace' and p['wind_uses'] > 0 for p in r['players'].values())
                for r in group),
            timeouts=sum(r['outcome'] == 'timeout' for r in group),
            unattributed_deaths=sum(r['outcome'] == 'unattributed_death' for r in group),
            double_ko=sum(r['outcome'] == 'double_ko' for r in group),
            median_seconds=round(median(r['seconds'] for r in group), 3),
            max_start_skew_ms=max(r['start_skew_ms'] for r in group),
            clients={n: dict(
                motion=movement_stats([r['players'][n] for r in group]),
                usage=technique_usage([r['players'][n] for r in group]),
                wins=sum(r['outcome'] == n for r in group),
                win_fraction=round(sum(r['outcome'] == n for r in group) / count, 4),
                mean_damage_hp=round(sum(r['players'][n]['damage_hp'] for r in group) / count, 2),
                zero_melee_attempts=sum(r['players'][n]['attacks'] == 0 for r in group)
            ) for n in NAMES})
    groups = {}
    for r in rows:
        label = r['scenario'] + ' / ' + ' vs '.join(
            p['mode'] + '-' + p['kit'] + '@' + str(p['yaw_offset'])
            for p in (r['players'][n] for n in NAMES))
        groups.setdefault(label, []).append(r)
    return dict(planned=planned, complete=len(rows) == planned,
                overall=stats(rows) if rows else None,
                matchups={name: stats(group) for name, group in groups.items()})


SCENARIO_METRICS = {'crystal-ledge': ('crystal_uses', 'totem_uses'),
               'fire-rush': ('fire_uses', 'shield_blocked'),
               'guard-volley': ('shield_blocked',),
               'guard-recovery': ('shield_blocked', 'apple_uses')}


def check_metrics(trial, players):
    require(set(players) == set(NAMES), 'Unexpected players')
    for n, kit in zip(NAMES, trial.kits):
        p = players[n]
        for key in SCENARIO_METRICS.get(trial.scenario, ()):
            require(type(p.get(key)) is int and p[key] >= 0, f'Missing or invalid {n} {key}')
            item = {'crystal_uses': 'end_crystal', 'fire_uses': 'flint_and_steel',
                    'totem_uses': 'totem_of_undying', 'apple_uses': 'golden_apple',
                    'shield_blocked': 'shield'}[key]
            require(not p[key] or item in KITS[kit].values(), f'Unexpected {n} {key}')
            if key in ('crystal_uses', 'totem_uses', 'apple_uses'):
                require(p[key] <= STACKS.get(item, 1), f'Impossible {n} {key}')


def check_coverage(rows):
    for scenario, score in [('crystal-ledge', 'crystal_uses'), ('fire-rush', 'fire_uses')]:
        subset = [r for r in rows if r['scenario'] == scenario]
        require(not subset or any(p[score] > 0 for r in subset for p in r['players'].values()),
                f'No server-recorded {score} in {scenario}')


def arena(trial):
    if trial.scenario == 'crystal-ledge':
        return 'obsidian-ledge'
    return 'stone-drop' if 'elytra' in trial.kits else 'stone-flat'


def benchmark_plan(cfg, schedule_rows):
    """Commit both mode assignments before the first bout, in canonical order."""
    modes = sorted({tuple(cfg.modes), tuple(reversed(cfg.modes))})
    fixtures = []
    for pair, trial, sides in schedule_rows:
        fixtures.append(dict(pair=pair, scenario=trial.scenario, arena=arena(trial), gap=trial.gap,
            players={name: dict(kit=kit, spawn=[sides[i], spawn_height(kit), .5],
                                yaw=trial.yaws(sides)[i], yaw_offset=trial.offsets[i])
                     for i, (name, kit) in enumerate(zip(NAMES, trial.kits))}))
    data = dict(schema=1, builds=dict(zip(NAMES, (cfg.a, cfg.b))), seconds=cfg.seconds,
                mode_assignments=[dict(zip(NAMES, m)) for m in modes], fixtures=fixtures,
                server_properties_sha256=hashlib.sha256(PROPERTIES.encode()).hexdigest(),
                loadouts={k: {slot: [item, STACKS.get(item, 1)] for slot, item in KITS[k].items()}
                          for k in sorted({k for _, trial, _ in schedule_rows for k in trial.kits})})
    if getattr(cfg, 'agent_display', False):
        data['rendered_client'] = NAMES[1]
    if getattr(cfg, 'low_memory', False):
        data['low_memory'] = LOW_MEMORY
    payload = (json.dumps(data, sort_keys=True, allow_nan=False, indent=2) + '\n').encode()
    return payload, hashlib.sha256(payload).hexdigest()


def lock_plan(path, cfg, schedule_rows):
    payload, digest = benchmark_plan(cfg, schedule_rows)
    require(getattr(cfg, 'expect_plan', None) in (None, digest), 'Unexpected benchmark plan digest')
    for name, contents in [('plan.json', payload), ('config.json', json.dumps(
            dict(vars(cfg), plan_sha256=digest), indent=2).encode())]:
        with (path / name).open('xb') as f:
            f.write(contents)
            f.flush()
            os.fchmod(f.fileno(), 0o400)
            os.fsync(f.fileno())
    print(json.dumps(dict(plan_sha256=digest, modes=cfg.modes)), flush=True)
    return digest


def verify_plan(folder, cfg, rows, expected):
    path = folder / 'plan.json'
    if not (path.exists() or hasattr(cfg, 'plan_sha256') or any('plan_sha256' in r for r in rows)):
        return None  # Legacy run. Its schedule can be checked but has no pre-run evidence.
    payload, digest = benchmark_plan(cfg, expected)
    require(path.is_file() and not path.is_symlink() and path.read_bytes() == payload
            and getattr(cfg, 'plan_sha256', None) == digest
            and getattr(cfg, 'expect_plan', None) in (None, digest)
            and all(row.get('plan_sha256') == digest and row.get('arena') == arena(trial)
                    for row, (_, trial, _) in zip(rows, expected)), 'Benchmark plan mismatch')
    return digest


def read_run(path):
    """Validate every fixture of a finished local results file without launching a game."""
    folder = Path(path)
    cfg = argparse.Namespace(**json.loads((folder / 'config.json').read_text()))
    require(cfg.command == 'run' and 1 <= cfg.pairs <= 100 and 5 <= cfg.seconds <= 180
            and not (cfg.scenarios and cfg.kits)
            and all(k in SCENARIOS for k in cfg.scenarios or ())
            and all(k in MIRRORS for k in cfg.kits or ()), 'Invalid duel configuration')
    rows = [json.loads(l) for l in (folder / 'results.jsonl').read_text().splitlines()]
    expected = list(schedule(cfg))
    require(len(rows) == len(expected) and rows, 'Incomplete or extra bouts')
    digest = verify_plan(folder, cfg, rows, expected)
    if getattr(cfg, 'low_memory', False):
        require(digest, 'Missing low-memory plan')
        for row in rows:
            check_performance(row)
    if getattr(cfg, 'agent_display', False):
        require(digest, 'Missing visible duel plan')
        previous = None
        for row in rows:
            start, end = row['display_events']
            require(type(start) is int and type(end) is int and 0 <= start <= end
                    and (previous is None or previous == start), 'Broken display event audit')
            previous = end
    for index, ((pair, trial, sides), row) in enumerate(zip(expected, rows)):
        players = row['players']
        check_metrics(trial, players)
        require(set(players) == set(NAMES) and row['outcome'] == outcome(players, trial.scenario)
                and row['pair'] == pair and row['scenario'] == trial.scenario
                and row['gap'] == trial.gap and 0 < row['seconds'] < cfg.seconds + 5,
                f'Invalid outcome or scenario in bout {index}')
        for i, name in enumerate(NAMES):
            p = players[name]
            require(p['mode'] == cfg.modes[i] and p['spawn_x'] == sides[i]
                    and p['kit'] == trial.kits[i] and p['yaw_offset'] == trial.offsets[i]
                    and p['spawn_yaw'] == trial.yaws(sides)[i]
                    and p['kills'] in (0, 1) and p['deaths'] in (0, 1)
                    and math.isfinite(p['damage_hp']) and p['damage_hp'] >= 0,
                    f'Invalid side, loadout, score or mode in bout {index}')
    check_coverage(rows)
    return cfg, rows


def compare(first, second):
    """Compare builds on the same roles and sides under opposite mode assignments.
    This design does not remove a persistent client-identity or order effect.
    """
    a, left = read_run(first)
    b, right = read_run(second)
    require(a.modes in (['legit', 'insane'], ['insane', 'legit'])
            and b.modes == a.modes[::-1], 'Swap the two distinct mode assignments')
    require((a.a, a.b, a.seconds) == (b.a, b.b, b.seconds)
            and list(schedule(a)) == list(schedule(b)), 'Builds, time limit or schedule differ')
    digest = getattr(a, 'plan_sha256', None)
    require(digest == getattr(b, 'plan_sha256', None), 'Cannot mix different or missing plans')
    all_rows = left + right
    def mode_stats(rows):
        # For each client the opposing mode is reversed, one bout per pair.
        def client_stats(name, mode):
            selected = [r for r in rows if r['players'][name]['mode'] == mode]
            stats = summarize(selected, len(rows)//2)['overall']
            return dict(stats['clients'][name], bouts=stats['bouts'], timeouts=stats['timeouts'],
                        double_ko=stats['double_ko'], unattributed_deaths=stats['unattributed_deaths'])
        return {mode: {n: client_stats(n, mode) for n in NAMES} for mode in a.modes}

    def results(rows):
        # A build must win both assignments to sweep a matched pair.
        return dict(summary=summarize([r for pair in rows for r in pair], 2*len(rows))['overall'],
                    paired_sweeps={n: sum(r['outcome'] == s['outcome'] == n for r, s in rows)
                                   for n in NAMES},
                    split=sum({r['outcome'], s['outcome']} == set(NAMES) for r, s in rows),
                    with_draw=sum(any(x['outcome'] not in NAMES for x in pair) for pair in rows))
    pairs = list(zip(left, right))
    return dict(builds=dict(zip(NAMES, (a.a, a.b))), paired_bouts=len(pairs),
                overall=results(pairs),
                by_scenario={label: results([p for p in pairs if p[0]['scenario'] == label])
                             for label in sorted({r['scenario'] for r in left})},
                by_mode=mode_stats(all_rows),
                by_scenario_mode={label: mode_stats([r for r in all_rows if r['scenario'] == label])
                                  for label in sorted({r['scenario'] for r in left})},
                plan_sha256=digest,
                scenario_arenas={r['scenario']: r['arena'] for r in left} if digest else None,
                rendered_client=NAMES[1] if getattr(a, 'agent_display', False) else None,
                verified_holdout=False,
                caveat='Builds stay on fixed clients. Position and HP samples cannot attribute hits or input.')


def run(args):
    folders = [build(v) for v in (args.a, args.b)]
    eula = ROOT / 'eula.txt'
    require(eula.is_file() and not eula.is_symlink() and eula.read_text().strip() == 'eula=true',
            f'Manual EULA decision required, see docs/duel.md and {eula}')
    visible = getattr(args, 'agent_display', False)
    if visible:
        private_display()
    plan = list(schedule(args))
    if args.expect_plan is not None:
        require(benchmark_plan(args, plan)[1] == args.expect_plan, 'Unexpected benchmark plan digest')
    path = Path(tempfile.mkdtemp(dir=ROOT, prefix='run-'))
    print(path, flush=True)
    (path / 'eula.txt').symlink_to(eula)
    digest = lock_plan(path, args, plan)
    with tempfile.TemporaryDirectory(prefix='duel-', dir='/tmp') as runtime:
        mq.RUN = Path(runtime) / 'horizon-mineagent'
        mq.RUN.mkdir()
        low_memory = getattr(args, 'low_memory', False)
        server = Server(path, low_memory=low_memory)
        clients = []
        try:
            server.ready()
            for name, folder in zip(NAMES, folders):
                clients.append(launch(path, name, folder, visible, low_memory))
            joined(clients)
            event_seq = watch_events() if visible else None
            rows = []
            with (path / 'results.jsonl').open('x', buffering=1) as out:
                for pair, trial, sides in plan:
                    row = dict(pair=pair, plan_sha256=digest, arena=arena(trial),
                               **bout(server, trial, sides, args.seconds, args.modes, low_memory))
                    if low_memory:
                        row['peak_rss_kib'] = {n: peak_rss_kib(p) for n, p in
                                               zip(('server', *NAMES), (server.proc, *clients))}
                        try:
                            check_performance(row)
                        except RuntimeError:
                            (path / 'rejected.json').write_text(json.dumps(row, indent=2))
                            raise
                    if visible:
                        end_seq = watch_events(event_seq)
                        row['display_events'] = [event_seq, end_seq]
                        event_seq = end_seq
                    line = json.dumps(row)
                    print(line, file=out)
                    print(line, flush=True)
                    rows.append(row)
                    report = dict(plan_sha256=digest, **summarize(rows, len(plan)))
                    tmp = path / 'summary.tmp'
                    tmp.write_text(json.dumps(report, indent=2))
                    tmp.replace(path / 'summary.json')
            stats = report['overall']
            print(json.dumps({'summary': stats}), flush=True)
            check_coverage(rows)
            require(not stats['wind_open_bouts'] or stats['wind_open_with_use'],
                    'No server-recorded wind charge use in wind-open bouts')
        finally:
            for p in clients:
                stop(p)
            server.close()


if __name__ == '__main__':
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(required=True, dest='command')
    sub.add_parser('prepare')
    offline = sub.add_parser('compare', help='Read two complete run folders with reversed modes, offline')
    offline.add_argument('first')
    offline.add_argument('second')
    play = sub.add_parser('run')
    play.add_argument('a')
    play.add_argument('b')
    play.add_argument('--low-memory', action='store_true',
                      help='Bound Java and client workers, enforce tick and lag checks. '
                      'Use with bounded.py --mib 2560 for a headless pair.')
    play.add_argument('--agent-display', action='store_true',
                      help='Watch only candidate B on the private agentdesk. Use for both runs.')
    play.add_argument('--modes', nargs=2, choices=['legit', 'insane'], default=['legit', 'legit'])
    suite = play.add_mutually_exclusive_group()
    suite.add_argument('--kits', nargs='+', choices=MIRRORS, help='Mirrors, default sword auto')
    suite.add_argument('--scenarios', nargs='+', choices=list(SCENARIOS),
                       help='Counterbalanced role and side swaps, four bouts per scenario')
    play.add_argument('--expect-plan', help='Require the SHA-256 printed before the first run, '
                      'including for the reversed mode assignment')
    play.add_argument('--pairs', type=int, default=1)
    play.add_argument('--seconds', type=int, default=45)
    args = parser.parse_args()
    if args.command == 'compare':
        print(json.dumps(compare(args.first, args.second), allow_nan=False, indent=2))
        raise SystemExit(0)
    prepare()
    if args.command == 'run':
        require(1 <= args.pairs <= 100 and 5 <= args.seconds <= 180, 'Invalid run limits')
        run(args)
