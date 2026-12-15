"""Private 26.3 duels. See docs/duel.md. Only 'run' starts processes."""
import argparse
import concurrent.futures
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

ROOT = Path.home() / '.local/state/horizon-duels'
VERSIONS = Path.home() / '.local/share/horizon-launcher/versions'
BASE = VERSIONS / 'nightly-2026-12-13-7ec3f5b/.local'
RESOURCES = BASE / 'horizon-client/26.3'
JAR = BASE / 'minecraft/26.3/jars/server.jar'
JAVA = '/usr/lib/jvm/java-25-openjdk/bin/java'
PORT = 29563
ADDRESS = f'127.0.0.1:{PORT}'
NAMES = ('DuelQA_A', 'DuelQA_B')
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
STATS = {'deaths': 'deathCount', 'kills': 'playerKillCount',
         'dealt': 'minecraft.custom:minecraft.damage_dealt'}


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
    def __init__(self, path):
        self.lines = queue.Queue()
        self.path = path
        (path / 'server.properties').write_text(PROPERTIES)
        (path / 'whitelist.json').write_text(json.dumps(whitelist()))
        self.proc = subprocess.Popen(
            [JAVA, '-Djava.net.preferIPv4Stack=true', '-Xmx2G', '-jar', JAR, 'nogui'],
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
            'fill -15 99 -15 15 104 15 stone hollow',
            'fill -14 104 -14 14 104 14 air',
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


def launch(path, name, folder):
    home = path / name
    home.mkdir()
    env = dict(HOME=str(home), INST_DIR=str(home), MINEAGENT_INSTANCE=name,
               HORIZON_HOME=str(home), XDG_RUNTIME_DIR=str(mq.RUN.parent),
               LD_LIBRARY_PATH=str(folder), PATH='/usr/bin', LANG='C.UTF-8')
    with (home / 'client.log').open('w') as log:
        return subprocess.Popen(
            [folder / 'horizon-client', '--headless', '--no-pause', '--game-dir', home,
             '--resources', RESOURCES, '--render-distance', '5', '--name', name,
             '--control-socket', mq.RUN / f'{name}.control.sock', '--server', ADDRESS],
            cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)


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


def fixture(server, kit, sides):
    for n in NAMES:
        call(n, 'agent.stop')
        call(n, 'combat.self_defense', enabled=False)
        if state(n)['dead']:
            call(n, 'player.respawn')
    time.sleep(1)
    commands = []
    for n, x in zip(NAMES, sides):
        commands += [f'clear {n}', f'tp {n} {x} 100 0.5 {-90 if x < 0 else 90} 0',
                     f'effect give {n} minecraft:instant_health 1 5 true',
                     f'effect give {n} minecraft:saturation 1 5 true']
        commands.extend(f'item replace entity {n} {slot} with minecraft:{item}'
                        for slot, item in KITS[kit].items())
        commands.extend(f'scoreboard players set {n} {k} 0' for k in STATS)
    server.batch(commands)
    for n in NAMES:
        mq.ctl('hotbar', 1, instance=n)
    time.sleep(2)
    server.batch([f'effect clear {n}' for n in NAMES])
    require(all(not any(row.values()) for row in server.scores().values()), 'Dirty scores')
    for n, x, target in zip(NAMES, sides, reversed(NAMES)):
        s = state(n)
        items = sorted(i['item'] for i in s['inventory'])
        require(s['health'] == 20 and s['food'] == 20 and s['onGround'] and s['selected'] == 0
                and math.dist(s['position'], [x, 100, .5]) < .2
                and items == sorted('minecraft:' + i for i in KITS[kit].values())
                and any(e['player'] and e.get('name') == target for e in s['entities']),
                f'Invalid starting state for {n}: {s}')
        require(call(n, 'combat.get_consent', player=target)['permittedByTrust'],
                f'Target unavailable for {n}')


def outcome(scores):
    a, b = (scores[n] for n in NAMES)
    require(a['kills'] == b['deaths'] and b['kills'] == a['deaths']
            and max(a['kills'], b['kills']) <= 1, 'Unattributed death or extra kill')
    if a['kills'] == b['kills']:
        return 'double_ko' if a['kills'] else 'timeout'
    return NAMES[int(b['kills'] > 0)]


def bout(server, kit, sides, seconds):
    fixture(server, kit, sides)
    barrier = threading.Barrier(2, timeout=5)

    def engage(n, target):
        barrier.wait()
        sent = time.monotonic()
        r = call(n, 'combat.start', player=target, mode='legit', style=kit,
                 continuous=False, seconds=seconds)
        require(r['active'], f'Rejected order {r}')
        return sent, r['attacks']

    low = [20, 20]
    travel = [0., 0.]
    try:
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            starts = list(pool.map(engage, NAMES, reversed(NAMES)))
            start = min(t for t, _ in starts)
            while time.monotonic() - start < seconds:
                states = list(pool.map(state, NAMES))
                for i, s in enumerate(states):
                    low[i] = min(low[i], s['health'])
                    travel[i] = max(travel[i], math.dist(s['position'], [sides[i], 100, .5]))
                if min(low) <= 0 or any(s['dead'] for s in states):
                    break
                time.sleep(.05)
            duration = time.monotonic() - start
    finally:
        for n in NAMES:
            call(n, 'agent.stop')
    time.sleep(.4)
    scores = server.scores()
    result = outcome(scores)
    for i, n in enumerate(NAMES):
        row = scores[n]
        row.update(damage_hp=row.pop('dealt') / 10, min_hp=low[i],
                   max_displacement=round(travel[i], 3), spawn_x=sides[i],
                   attacks=call(n, 'combat.get_status')['attacks'] - starts[i][1])
    return dict(kit=kit, outcome=result, seconds=round(duration, 3), players=scores,
                start_skew_ms=round(abs(starts[0][0] - starts[1][0]) * 1000, 2))


def run(args):
    folders = [build(v) for v in (args.a, args.b)]
    eula = ROOT / 'eula.txt'
    require(eula.is_file() and not eula.is_symlink() and eula.read_text().strip() == 'eula=true',
            f'Manual EULA decision required, see docs/duel.md and {eula}')
    path = Path(tempfile.mkdtemp(dir=ROOT, prefix='run-'))
    print(path, flush=True)
    (path / 'eula.txt').symlink_to(eula)
    (path / 'config.json').write_text(json.dumps(vars(args), indent=2))
    with tempfile.TemporaryDirectory(prefix='duel-', dir='/tmp') as runtime:
        mq.RUN = Path(runtime) / 'horizon-mineagent'
        mq.RUN.mkdir()
        server = Server(path)
        clients = []
        try:
            server.ready()
            for name, folder in zip(NAMES, folders):
                clients.append(launch(path, name, folder))
            joined(clients)
            with (path / 'results.jsonl').open('x', buffering=1) as out:
                for pair in range(args.pairs):
                    for kit in KITS:
                        for sides in ((-4.5, 5.5), (5.5, -4.5)):
                            row = bout(server, kit, sides, args.seconds)
                            line = json.dumps(dict(pair=pair, **row))
                            print(line, flush=True)
                            print(line, file=out)
        finally:
            for p in clients:
                stop(p)
            server.close()


if __name__ == '__main__':
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(required=True, dest='command')
    sub.add_parser('prepare')
    play = sub.add_parser('run')
    play.add_argument('a')
    play.add_argument('b')
    play.add_argument('--pairs', type=int, default=1)
    play.add_argument('--seconds', type=int, default=45)
    args = parser.parse_args()
    prepare()
    if args.command == 'run':
        require(1 <= args.pairs <= 100 and 5 <= args.seconds <= 180, 'Invalid run limits')
        run(args)
