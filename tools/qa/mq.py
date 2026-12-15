"""Tiny client for live QA of the native MineAgent mod and the Horizon control socket.

call(tool, **args)  -> MineAgent tool result (per-instance socket)
ctl(*words)          -> horizon-ctl over the instance's Horizon control socket
"""
import json, os, socket, subprocess, time
from pathlib import Path

INSTANCE = os.environ.get('MQ_INSTANCE', 'mineagent-qa')
RUN = Path(os.environ.get('XDG_RUNTIME_DIR', '/tmp')) / 'horizon-mineagent'
CTL = str(Path.home() / '.local/bin/horizon-ctl')
_id = 0


def call(tool, timeout=20, instance=None, **args):
    global _id
    _id += 1
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(timeout)
    s.connect(str(RUN / f'{instance or INSTANCE}.sock'))
    s.sendall((json.dumps({'id': _id, 'tool': tool, 'arguments': args}) + '\n').encode())
    line = s.makefile().readline()
    s.close()
    obj = json.loads(line)
    if 'error' in obj and 'result' not in obj:
        return {'ok': False, 'error': obj['error']}
    return obj.get('result', obj)


def ctl(*words, instance=None, timeout=30):
    sock = RUN / f'{instance or INSTANCE}.control.sock'
    out = subprocess.run([CTL, '--socket', str(sock), '--timeout', str(timeout), *map(str, words)],
                         capture_output=True, text=True, timeout=timeout + 5)
    txt = (out.stdout or out.stderr).strip()
    try:
        return json.loads(txt)
    except ValueError:
        return txt


def state(instance=None):
    return call('game.get_state', instance=instance)


def player(instance=None):
    return state(instance)['player']


def inv(instance=None):
    r = call('inventory.summary', instance=instance)
    return {i['item']: i['count'] for i in r.get('items', [])} if isinstance(r, dict) else r


def wait_until(pred, timeout=30, step=0.5):
    end = time.time() + timeout
    last = None
    while time.time() < end:
        last = pred()
        if last:
            return last
        time.sleep(step)
    return last


def short(x, n=600):
    return json.dumps(x)[:n]
