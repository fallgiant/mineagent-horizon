"""Run one audited, zero-start single-player credits trial.

python3 -B tools/qa/credits_lab.py VERSION --instance mineagent-credits-1 --seconds 900 --seed 12345

Default headless. For a visible trial, run eval "$(agentdesk env)" in the
calling shell and add --agent-display. Watch only. Any manual input during
the campaign fails the same input audit as a headless run.

To continue a stopped trial, replace --seed with --resume /absolute/path/to/run-xxxxxxxx.
Use the original instance. The seed and policies are inherited. Resumed
credits are reported separately and never earn an uninterrupted completion.

The save, config, native log and audit.jsonl are retained under the printed
trial directory. A timeout or any failed audit is a nonzero exit, never a win.
"""
import argparse
from contextlib import redirect_stdout
import json
import os
from pathlib import Path
import re
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

import credits
import credits_resume
from credits import check, emit
from duel import RESOURCES, build, stop
import mq


class Tee:
    def __init__(self, *streams):
        self.streams = streams

    def write(self, text):
        for stream in self.streams:
            stream.write(text)
        return len(text)

    def flush(self):
        for stream in self.streams:
            stream.flush()


def trial_directory(name):
    check(name in credits.ISOLATED, "Invalid credits lab name")
    root = credits.LAB_ROOT
    check(root.resolve() == root, "Refusing redirected credits lab")
    for folder in (root, root/name):
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        check(folder.resolve() == folder and folder.stat().st_uid == os.getuid()
              and not folder.stat().st_mode & 0o077, "Expected a private credits lab directory")
    return Path(tempfile.mkdtemp(prefix="run-", dir=root/name))


USER_RUNTIME = Path("/run/user") / str(os.getuid())


def private_display():
    """Only accept the live, private Sway desk described by agentdesk env."""
    sway = Path(os.environ.get("SWAYSOCK", ""))
    desk = sway.parent
    check(desk.parent == USER_RUNTIME/"agentdesk" and desk.name.isdecimal()
          and int(desk.name) >= 2 and sway.name == "sway.sock" and desk.resolve() == desk
          and desk.stat().st_uid == os.getuid() and not desk.stat().st_mode & 0o077,
          "Expected private agentdesk environment")
    metadata = desk/"env.json"
    check(metadata.is_file() and not metadata.is_symlink() and metadata.stat().st_uid == os.getuid(),
          "Invalid agentdesk metadata")
    info = json.loads(metadata.read_text())
    display = os.environ.get("DISPLAY", "")
    wayland = os.environ.get("WAYLAND_DISPLAY", "")
    check(info.get("desk") == desk.name and info.get("SWAYSOCK") == str(sway)
          and re.fullmatch(r":[0-9]+", display) and display == info.get("DISPLAY")
          and re.fullmatch(r"wayland-[0-9]+", wayland) and wayland == info.get("WAYLAND_DISPLAY"),
          "Display does not match private agentdesk")
    for path in (sway, USER_RUNTIME/wayland):
        check(path.is_socket() and not path.is_symlink() and path.stat().st_uid == os.getuid(),
              "Missing private agentdesk socket")
    # An absolute Wayland socket preserves the client's isolated XDG_RUNTIME_DIR.
    return dict(WAYLAND_DISPLAY=str(USER_RUNTIME/wayland), DISPLAY=display,
                XDG_SESSION_TYPE="wayland", LP_NUM_THREADS="2", RAYON_NUM_THREADS="2",
                LIBGL_ALWAYS_SOFTWARE="1")


def launch(folder, game, name, runtime, evidence, resume, agent_display=False):
    check(name in credits.ISOLATED and game.parent == credits.LAB_ROOT/name
          and game.resolve() == game and game.name.startswith("run-"), "Invalid credits home")
    if resume is None:
        check(not (game/"saves").exists() and not (game/"saves").is_symlink(), "Existing saves")
    else:
        check(evidence == game/"resumes"/f'{resume["attempt"]:04}', "Wrong continuation folder")
        credits_resume.checkpoint(game, name, resume)
    control = runtime/"horizon-mineagent"/f"{name}.control.sock"
    check(not control.exists() and len(os.fsencode(control)) < 108, "Invalid control socket")
    # Inherit neither launcher sessions nor user config. Only the pinned
    # resources and the MineAgent-only native build are shared read inputs.
    env = dict(HOME=str(game), INST_DIR=str(game), HORIZON_HOME=str(game),
               XDG_RUNTIME_DIR=str(runtime), MINEAGENT_INSTANCE=name,
               LD_LIBRARY_PATH=str(folder), PATH="/usr/bin", LANG="C.UTF-8")
    graphics = ["--headless"]
    if agent_display:
        env.update(private_display())
        graphics = ["--width", "854", "--height", "480"]
    with (evidence/"client.log").open("x") as log:
        return subprocess.Popen(
            [folder/"horizon-client", "--developer-single-player", *graphics, "--no-pause",
             "--game-dir", game, "--resources", RESOURCES, "--name", f"CreditsQA{name[-1]}",
             "--render-distance", "5", "--control-socket", control],
            cwd=game, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)


def owns_control(proc, name):
    if proc.poll() is not None:
        return False
    path = mq.RUN/f"{name}.control.sock"
    if not path.is_socket() or path.is_symlink():
        return False
    try:
        # Horizon binds a private temporary socket, then renames it. Linux
        # retains the pre-rename name in /proc/net/unix. Verify the real peer.
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(2)
            conn.connect(str(path))
            cred = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
            pid, uid, _ = struct.unpack("3i", cred)
            return pid == proc.pid and uid == os.getuid() and proc.poll() is None
    except OSError:
        return False


def wait_title(proc, name):
    end = time.monotonic()+120
    while time.monotonic() < end:
        check(proc.poll() is None, "Client exited during startup, see client.log")
        if owns_control(proc, name):
            state = mq.ctl("state", instance=name, timeout=3)
            if isinstance(state, dict) and "screen" in state:
                check(state.get("world") is None, "Expected an empty title screen")
                if state["screen"] == "title":
                    return
        time.sleep(.25)
    raise RuntimeError("Title screen timeout, see client.log")


def shutdown(proc, name):
    # Only quit our own verified, isolated process. Horizon flushes its
    # integrated save on quit, including after a campaign timeout.
    try:
        if owns_control(proc, name):
            mq.ctl("quit", instance=name, timeout=15)
            proc.wait(timeout=45)
    except (OSError, subprocess.TimeoutExpired):
        pass
    finally:
        stop(proc)


def run(args):
    check(args.instance in credits.ISOLATED, "Invalid lab")
    check(args.seconds > 0 and (args.seed is None or 0 < args.seed < 1 << 63),
          "Use positive seconds and an optional positive signed 64-bit seed")
    if getattr(args, "agent_display", False):
        private_display()  # Refuse before creating or resuming a trial.
    folder = build(args.version)
    check((RESOURCES/"horizon-resources.json").is_file(), "Missing pinned 26.3 resources")
    if args.resume is not None:
        check(args.seed is None and not args.recovery and not args.fast_start,
              "Do not override the seed, recovery or fast-start policy on resume")
        game = Path(args.resume)
    else:
        game = trial_directory(args.instance)
    with credits_resume.exclusive(game, args.instance):
        evidence, resume = credits_resume.prepare(game, args.instance) if args.resume is not None else (game, None)
        with (evidence/"config.json").open("x") as stream:
            json.dump(dict(vars(args), inherited=resume), stream, indent=2)
        return attempt(args, folder, game, evidence, resume)


def attempt(args, folder, game, evidence, resume):
    previous = mq.RUN, credits.INSTANCE
    with (evidence/"audit.jsonl").open("x", buffering=1) as audit, \
            redirect_stdout(Tee(sys.stdout, audit)), \
            tempfile.TemporaryDirectory(prefix="credits-", dir="/tmp") as tmp:
        runtime = Path(tmp)
        mq.RUN = runtime/"horizon-mineagent"
        credits.INSTANCE = args.instance
        try:
            mq.RUN.mkdir(mode=0o700)
            if resume is None:
                emit("launch", directory=str(game), version=args.version)
            else:
                emit("resume_launch", directory=str(game), version=args.version,
                     evidence=str(evidence), attempt=resume["attempt"], previous=resume["previous"])
            proc = launch(folder, game, args.instance, runtime, evidence, resume,
                          agent_display=getattr(args, "agent_display", False))
            try:
                wait_title(proc, args.instance)
                credits.run(args.seconds, args.seed, lab_game_dir=game, recovery=args.recovery,
                            fast_start=args.fast_start, resume=resume)
            finally:
                shutdown(proc, args.instance)
                emit("shutdown", exitCode=proc.returncode)
            check(proc.returncode == 0, "Client failed to shut down cleanly")
        except (Exception, KeyboardInterrupt) as exc:
            emit("failed", ok=False, reason=f"{type(exc).__name__}: {exc}")
            return 1
        finally:
            mq.RUN, credits.INSTANCE = previous
    return 0


def interrupt(signum, frame):
    raise KeyboardInterrupt(signal.Signals(signum).name)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="Installed native-7ec3f5b-... build with MineAgent only")
    parser.add_argument("--instance", choices=credits.ISOLATED, required=True)
    parser.add_argument("--agent-display", action="store_true",
                        help="Show a watch-only client on the caller's private agentdesk")
    parser.add_argument("--seconds", type=int, default=14400)
    parser.add_argument("--fast-start", action="store_true", help="Try first Nether trip with chestplate, shield and melee weapon")
    parser.add_argument("--recovery", action="store_true", help="Permit up to three native survival respawns")
    parser.add_argument("--resume", help="Absolute managed trial directory, inherits original policy")
    parser.add_argument("--seed", type=int, help="Positive signed 64-bit seed, default random")
    signal.signal(signal.SIGTERM, interrupt)
    try:
        raise SystemExit(run(parser.parse_args()))
    except (Exception, KeyboardInterrupt) as exc:
        print(f"Credits lab failed: {exc}", file=sys.stderr)
        raise SystemExit(1)
