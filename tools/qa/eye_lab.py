"""Disposable 26.3 survival eye benchmark. No existing instance or save accepted.

python3 -B tools/qa/eye_lab.py VERSION --seed 12345 > trial.jsonl

For a watch-only private agentdesk, add --agent-display after agentdesk env.
Run once per seed. Keeps JSONL only. Scores the first native solution against
the stronghold structure start nearest the first throw, not the portal room.
An unavailable reference or missing evidence fails the run.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time

from credits import OVERWORLD, read_dat
from credits_lab import interrupt, owns_control, shutdown, wait_title
from duel import RESOURCES, build
from field import check
import mq
from qa_display import private_display

CACHE = Path.home()/".cache/horizon-mineagent/tmp"
NAME = "mineagent-eye-lab"
WORLD = "EyeLab"
KIT = {"ender_eye": 20, "cooked_beef": 32}


def emit(event, **fields):
    print(json.dumps(dict(event=event, **fields), allow_nan=False), flush=True)


def verify_save(game, seed):
    saves = game/"saves"
    root = saves/WORLD
    check(game.resolve() == game and list(saves.iterdir()) == [root]
          and root.resolve() == root, "Expected only the generated EyeLab save")
    level = read_dat(root/"level.dat")["Data"]
    settings = read_dat(root/"data/minecraft/world_gen_settings.dat")["data"]
    generator = settings["dimensions"][OVERWORLD]["generator"]
    check(level["LevelName"] == WORLD and level["Version"]["Name"] == "26.3"
          and level["allowCommands"] == 1 and settings["seed"] == seed
          and settings["generate_structures"] == 1 and settings["bonus_chest"] == 0
          and generator["type"] == "minecraft:noise" and generator["settings"] == OVERWORLD,
          "Expected command-enabled 26.3 normal terrain with structures and requested seed")


def point(values, size):
    check(isinstance(values, list) and len(values) == size
          and all(type(n) in (float, int) and math.isfinite(n) and abs(n) <= 30_000_000
                  for n in values), "Invalid coordinates")
    return tuple(values)


def solution(status, flights):
    check(status["active"] is True, "Campaign ended before a solution")
    data = status["stronghold"]
    if data["target"] is None:
        return None
    count, uncertainty = data["readings"], data["uncertainty"]
    check(type(count) is int and 2 <= count <= len(flights), "Missing flight evidence")
    check(uncertainty is None or (type(uncertainty) in (int, float)
          and math.isfinite(uncertainty) and uncertainty >= 0), "Invalid uncertainty")
    return dict(target=point(data["target"], 2), readings=count, uncertainty=uncertainty)


def reference(chat):
    matches = [m for line in chat if (m := re.fullmatch(
        r"The nearest (?:minecraft:)?stronghold is at \[(-?\d+), (?:~|-?\d+), (-?\d+)\]"
        r" \(\d+ blocks? away\)", line))]
    check(len(matches) == 1, ("Expected one stronghold result", chat))
    return point(list(map(int, matches[0].groups())), 2)


class Trial:
    def __init__(self, proc, game, seed):
        self.proc, self.game, self.seed = proc, game, seed
        self.epoch = None

    def control(self, *args, timeout=30):
        check(owns_control(self.proc, NAME), "Lost private client")
        reply = mq.ctl(*args, instance=NAME, timeout=timeout)
        check(isinstance(reply, dict) and not reply.get("error") and reply.get("ok", True),
              (args[0], reply))
        return reply

    def native(self, tool, **args):
        check(self.proc.poll() is None, "Client exited")
        reply = mq.call(tool, instance=NAME, **args)
        check(isinstance(reply, dict) and not reply.get("error") and reply.get("ok", True),
              (tool, reply))
        return reply

    def guard(self):
        state = self.control("state")
        server = self.control("status")["server"]
        bridge = self.native("mineagent.bridge_status")
        check(bridge["instance"] == NAME and bridge["inWorld"] and bridge["epoch"] == self.epoch
              and state["world"] == WORLD and state["dimension"] == server["dimension"] == OVERWORLD
              and server["address"] == "local" and server["players"] == [bridge["player"]]
              and server["name"] == bridge["player"], "Wrong session, player or world")
        return state

    def setup(self):
        check(not self.control("worlds")["worlds"], "Existing world")
        self.control("open", WORLD, self.seed, "creative", timeout=180)
        self.control("wait-ready", 180, timeout=200)
        self.epoch = self.native("mineagent.bridge_status")["epoch"]
        self.guard()
        self.control("save", timeout=120)
        verify_save(self.game, self.seed)
        for command in ("gamemode survival @s", "difficulty normal",
                        *(f"give @s {item} {n}" for item, n in KIT.items())):
            self.guard()
            self.control("command", command)
        self.control("wait", 10)
        check(self.control("command", "difficulty")["chat"][-1] == "The difficulty is Normal",
              "Expected normal difficulty")
        check(self.guard()["gamemode"] == "survival", "Expected survival")
        inventory = self.control("inventory")
        check({k.removeprefix("minecraft:"): v for k, v in inventory["counts"].items()} == KIT
              and inventory["carried"] is None, "Wrong starting inventory")

    def audit(self, cursors):
        for stream, cursor in cursors.items():
            batch = self.control(stream, "--since", cursor)
            for event in batch["events"]:
                cursor += 1
                check(event["seq"] == cursor, "Trace gap")
                if stream == "input-log":
                    check(event["origin"] == "game" and event["kind"] != "command", "External input")
                else:
                    check(event["event"] not in ("user-input", "world", "dimension", "teleport", "death"),
                          "Interrupted trial")
            check(cursor == batch["last"], "Missing trace")
            cursors[stream] = cursor

    def measure(self, seconds):
        check(self.native("agent.campaign_status")["active"] is False, "Existing campaign")
        cursors = {s: self.control(s)["last"] for s in ("input-log", "events")}
        start = audit_at = time.monotonic()
        flights = {}
        moving = set()
        previous = None
        try:
            self.native("agent.campaign_start", goal="dragon", sightLimitedStronghold=True,
                        allowBreak=False, allowPlace=False)
            while time.monotonic() - start < seconds:
                now = time.monotonic()
                if now >= audit_at:
                    self.guard()
                    self.audit(cursors)
                    audit_at = now + 1
                state = self.native("game.get_state")
                check(state["instance"] == NAME and state["inWorld"] and not state["dead"]
                      and not state["creative"] and state["dimension"] == OVERWORLD, "Invalid player")
                for entity in state["entities"]:
                    if entity["type"].removeprefix("minecraft:") == "eye_of_ender":
                        player = point(state["position"], 3)
                        pos = point(entity["pos"], 3)
                        _, first = flights.setdefault(entity["id"], (player, pos))
                        if math.hypot(pos[0]-first[0], pos[2]-first[2]) >= 1:
                            moving.add(entity["id"])
                        emit("eye", elapsed=now-start, id=entity["id"], player=player, pos=pos)
                status = self.native("agent.campaign_status")
                survey = status["stronghold"]
                progress = (status.get("phase"), survey.get("readings"), survey.get("inFlight"))
                if previous != progress:
                    emit("survey", elapsed=time.monotonic()-start, phase=progress[0], stronghold=survey)
                    previous = progress
                prediction = solution(status, moving)
                if prediction:
                    origin, _ = next(iter(flights.values()))
                    emit("frozen", elapsed=time.monotonic()-start, origin=origin, **prediction)
                    break
                time.sleep(.1)
            else:
                raise RuntimeError("Timed out waiting for native triangulation")
        finally:
            self.native("agent.campaign_cancel")
        self.audit(cursors)
        verify_save(self.game, self.seed)
        check(self.guard()["gamemode"] == "survival" and
              self.native("agent.campaign_status")["active"] is False, "Campaign still running")
        emit("stopped")
        x, y, z = origin
        reply = self.control("command", f"execute positioned {x:.6f} {y:.6f} {z:.6f} run "
                             "locate structure minecraft:stronghold", timeout=120)
        actual = reference(reply["chat"])
        error = math.dist(prediction["target"], actual)
        emit("score", reference=actual, errorBlocks=error, **prediction)
        return error


def run(args):
    check(0 < args.seed < 2**63 and args.seconds > 0 and math.isfinite(args.max_error)
          and args.max_error >= 0, "Invalid benchmark parameters")
    display = private_display() if args.agent_display else {}
    graphics = ["--width", "854", "--height", "480"] if display else ["--headless"]
    folder = build(args.version)
    check(json.loads((RESOURCES/"horizon-resources.json").read_text())["minecraft"] == "26.3",
          "Wrong resources")
    emit("trial", version=args.version, seed=str(args.seed), seconds=args.seconds,
         maxError=args.max_error, kit=KIT)
    previous = mq.RUN
    CACHE.mkdir(mode=0o700, parents=True, exist_ok=True)
    check(CACHE.resolve() == CACHE and CACHE.stat().st_uid == os.getuid()
          and not CACHE.stat().st_mode & 0o022, "Unsafe eye workspace")
    with tempfile.TemporaryDirectory(dir=CACHE, prefix="eye-") as home, \
            tempfile.TemporaryDirectory(dir="/tmp", prefix="eye-") as tmp:
        game, runtime = Path(home), Path(tmp)
        sockets = runtime/"horizon-mineagent"
        sockets.mkdir(mode=0o700)
        env = dict(HOME=str(game), INST_DIR=str(game), HORIZON_HOME=str(game), TMPDIR=str(game),
                   XDG_RUNTIME_DIR=tmp, MINEAGENT_INSTANCE=NAME, LD_LIBRARY_PATH=str(folder),
                   PATH="/usr/bin", LANG="C.UTF-8", **display)
        with (game/"client.log").open("x") as log:
            proc = subprocess.Popen(
                [folder/"horizon-client", "--developer-single-player", *graphics, "--no-pause",
                 "--game-dir", game, "--resources", RESOURCES, "--name", "EyeQA",
                 "--render-distance", "5", "--control-socket", sockets/f"{NAME}.control.sock"],
                cwd=game, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        mq.RUN = sockets
        try:
            wait_title(proc, NAME)
            trial = Trial(proc, game, args.seed)
            trial.setup()
            error = trial.measure(args.seconds)
        finally:
            try:
                shutdown(proc, NAME)
            finally:
                mq.RUN = previous
        check(proc.returncode == 0, "Client shutdown failed")
        check(error <= args.max_error, "Prediction exceeded error budget")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seed", required=True, type=int)
    parser.add_argument("--seconds", default=300, type=int)
    parser.add_argument("--max-error", default=32, type=float, help="Horizontal blocks")
    signal.signal(signal.SIGTERM, interrupt)
    try:
        run(parser.parse_args())
    except (Exception, KeyboardInterrupt) as exc:
        emit("failed", reason=str(exc))
        raise SystemExit(1)
    emit("passed")
