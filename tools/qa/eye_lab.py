"""Disposable 26.3 survival eye benchmark. No existing instance or save accepted.

python3 -B tools/qa/eye_lab.py VERSION --seed 12345 > trial.jsonl

For a watch-only private agentdesk, add --agent-display after agentdesk env.
Run once per seed. Set MINEAGENT_QA_INCIDENTS to an absolute private folder
to keep native incident reports alongside the usual JSONL evidence.
Scores the first native solution against
the stronghold structure start nearest the first throw, not the portal room.
Add --reach --seconds 1800 to require physical arrival within eight horizontal
blocks of the frozen prediction. The time limit includes triangulation and travel.
An unavailable reference or missing evidence fails the run.
Offline verification: python3 -B tools/qa/eye_lab.py --audit trial.jsonl
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time

from credits import OVERWORLD, read_dat
from credits_lab import interrupt, owns_control, shutdown, wait_title
from duel import RESOURCES, build
from field import check
import mq
from qa_display import private_display
from qa_incidents import retain

CACHE = Path.home()/".cache/horizon-mineagent/tmp"
NAME = "mineagent-eye-lab"
WORLD = "EyeLab"
KIT = {"ender_eye": 20, "cooked_beef": 32}
RADIUS = 8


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


def locate_command(origin):
    x, y, z = origin
    return (f"execute positioned {x:.6f} {y:.6f} {z:.6f} run "
            "locate structure minecraft:stronghold")


def reference(chat, origin):
    matches = [m for line in chat if (m := re.fullmatch(
        r"The nearest (?:minecraft:)?stronghold is at \[(-?\d+), (?:~|-?\d+), (-?\d+)\]"
        r" \((\d+) blocks? away\)", line))]
    check(len(matches) == 1, ("Expected one stronghold result", chat))
    x, z, reported = map(int, matches[0].groups())
    # Pinned cmd_locate floors the positioned source, then floors horizontal distance.
    ox, oz = [math.floor(float(f"{origin[i]:.6f}")) for i in (0, 2)]
    check(math.isqrt((x-ox)**2 + (z-oz)**2) == reported, "Incorrect server locate distance")
    return point([x, z], 2)


def flight(flights, moving, ident, player, pos):
    check(type(ident) is int and ident > 0, "Invalid eye network ID")
    _, first = flights.setdefault(ident, (player, pos))
    if math.hypot(pos[0]-first[0], pos[2]-first[2]) >= 1:
        moving.add(ident)


def progress(state, status, origin, prior):
    player = point(state["position"], 3)
    distance = math.hypot(player[0]-origin[0], player[2]-origin[2])
    moved = math.hypot(player[0]-prior[0], player[2]-prior[2])
    shots = status["stronghold"].get("shots", [])
    lateral = None
    if shots:
        x, z = point(shots[0]["origin"], 2)
        dx, dz = point(shots[0]["direction"], 2)
        check(abs(math.hypot(dx, dz)-1) < 1e-4, "Invalid bearing direction")
        lateral = round(abs((player[0]-x)*dz - (player[2]-z)*dx), 3)
    return dict(player=player, navigation=state.get("navigation"), health=state.get("health"),
                food=state.get("food"), phase=status.get("phase"), steps=status.get("steps"),
                failures=status.get("failureCount"), job=(state.get("job") or {}).get("tool"),
                displacement=round(distance, 3), sinceLast=round(moved, 3), lateralBaseline=lateral)


def remaining(player, target):
    return math.hypot(player[0]-target[0], player[2]-target[1])


def verified_player(state):
    player = state["player"]
    check(state["gamemode"] == "survival" and state["screen"] == "playing"
          and player["health"] > 0 and player["flying"] is False, "Invalid survival arrival")
    return point(player["position"], 3)


class Trial:
    kit = KIT
    policy = dict(goal="dragon", sightLimitedStronghold=True, allowBreak=False, allowPlace=False)
    header = {}

    def departure(self, start, seconds, cursors):
        """Optional guarded return to the Overworld before the first throw."""

    def before_reference(self):
        """Optional receipts only after confirmed cancellation."""

    def travel_sample(self, state, status, elapsed):
        """Optional read-only evidence from a dedicated travel benchmark."""

    def validate_stop(self, target, player):
        check(remaining(player, target) <= RADIUS, "Left radius before stop")

    def after_stop(self, target):
        """Optional server validation after cancellation and the final audit."""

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

    def setup(self, *, initial_kit=None):
        initial_kit = self.kit if initial_kit is None else initial_kit
        check(not self.control("worlds")["worlds"], "Existing world")
        self.control("open", WORLD, self.seed, "creative", timeout=180)
        self.control("wait-ready", 180, timeout=200)
        self.epoch = self.native("mineagent.bridge_status")["epoch"]
        self.guard()
        self.control("save", timeout=120)
        verify_save(self.game, self.seed)
        for command in ("gamemode survival @s", "difficulty normal",
                        *(f"give @s {item} {n}" for item, n in initial_kit.items())):
            self.guard()
            self.control("command", command)
        self.control("wait", 10)
        check(self.control("command", "difficulty")["chat"][-1] == "The difficulty is Normal",
              "Expected normal difficulty")
        check(self.guard()["gamemode"] == "survival", "Expected survival")
        inventory = self.control("inventory")
        check({k.removeprefix("minecraft:"): v for k, v in inventory["counts"].items()} == initial_kit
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
                          f"Interrupted trial by {event['event']} at sequence {cursor}")
            check(cursor == batch["last"], "Missing trace")
            cursors[stream] = cursor

    def executor(self):
        # Read only on trace samples. Preserve the action and reason even
        # when a leg ends between the state sample and this request.
        nav = self.native("baritone.get_status")
        return {key: nav[key] for key in (
            "state", "goal", "next", "pathLength", "index", "replans", "fruitlessReplans",
            "avoidedEdges", "lastReason", "segmentComplete", "nearbyThreats",
        ) if key in nav}

    def reach(self, target, start, seconds, cursors):
        # No travel command or target hint. The same campaign owns every input.
        check(all(v % 16 == 0 for v in target), "Expected predicted chunk corner")
        audit_at = trace_at = start
        while time.monotonic() - start < seconds:
            now = time.monotonic()
            if now >= audit_at:
                check(self.guard()["gamemode"] == "survival", "Left survival during travel")
                self.audit(cursors)
                audit_at = now + 1
            state = self.native("game.get_state", entities=False)
            check(state["instance"] == NAME and state["inWorld"] and not state["dead"]
                  and not state["creative"] and state["dimension"] == OVERWORLD, "Invalid traveler")
            player = point(state["position"], 3)
            distance = remaining(player, target)
            status = self.native("agent.campaign_status")
            check(status["active"] is True and not status.get("creativeSeen")
                  and not status.get("respawns"), "Campaign stopped or interrupted during travel")
            now = time.monotonic()
            self.travel_sample(state, status, now-start)
            if now >= trace_at:
                emit("travel", elapsed=now-start, player=player, remaining=distance, executor=self.executor(),
                     health=state["health"], food=state["food"], navigation=state["navigation"],
                     phase=status.get("phase"), steps=status.get("steps"), failures=status.get("failureCount"))
                trace_at = now + 5
            if distance <= RADIUS:
                observed = verified_player(self.guard())
                if remaining(observed, target) <= RADIUS:
                    elapsed = time.monotonic() - start
                    check(elapsed <= seconds, "Reached after trial deadline")
                    emit("arrived", elapsed=elapsed, player=player, observed=observed,
                         remaining=remaining(observed, target))
                    return
            time.sleep(.2)
        raise RuntimeError("Timed out traveling to frozen prediction")

    def measure(self, seconds, reach=False):
        check(self.native("agent.campaign_status")["active"] is False, "Existing campaign")
        cursors = {s: self.control(s)["last"] for s in ("input-log", "events")}
        start = audit_at = time.monotonic()
        flights = {}
        moving = set()
        previous = prior = None
        trace_at = start
        try:
            self.native("agent.campaign_start", **self.policy)
            self.departure(start, seconds, cursors)
            while time.monotonic() - start < seconds:
                now = time.monotonic()
                if now >= audit_at:
                    check(self.guard()["gamemode"] == "survival", "Left survival")
                    self.audit(cursors)
                    audit_at = now + 1
                state = self.native("game.get_state")
                check(state["instance"] == NAME and state["inWorld"] and not state["dead"]
                      and not state["creative"] and state["dimension"] == OVERWORLD, "Invalid player")
                player = point(state["position"], 3)
                for entity in state["entities"]:
                    if entity["type"].removeprefix("minecraft:") == "eye_of_ender":
                        pos = point(entity["pos"], 3)
                        flight(flights, moving, entity["id"], player, pos)
                        emit("eye", elapsed=time.monotonic()-start, id=entity["id"], player=player, pos=pos)
                status = self.native("agent.campaign_status")
                survey = status["stronghold"]
                now = time.monotonic()
                if now >= trace_at:
                    base = next(iter(flights.values()))[0] if flights else player
                    emit("progress", elapsed=now-start, executor=self.executor(), **progress(state, status, base, prior or player))
                    prior, trace_at = player, now + 5
                change = (survey.get("readings"), survey.get("inFlight"),
                          survey.get("target"), survey.get("rejected"))
                if previous != change:
                    emit("survey", elapsed=now-start, phase=status.get("phase"), stronghold=survey)
                    previous = change
                check(now-start <= seconds, "Timed out waiting for native triangulation")
                prediction = solution(status, moving)
                if prediction:
                    check(next(iter(flights)) in moving, "First eye has no flight evidence")
                    origin, _ = next(iter(flights.values()))
                    emit("frozen", elapsed=now-start, origin=origin, movingIds=sorted(moving), **prediction)
                    if reach:
                        self.reach(prediction["target"], start, seconds, cursors)
                    break
                time.sleep(.1)
            else:
                raise RuntimeError("Timed out waiting for native triangulation")
        finally:
            self.native("agent.campaign_cancel")
        self.audit(cursors)
        verify_save(self.game, self.seed)
        final = self.guard()
        check(final["gamemode"] == "survival" and
              self.native("agent.campaign_status")["active"] is False, "Campaign still running")
        stopped = {}
        if reach:
            player = verified_player(final)
            self.validate_stop(prediction["target"], player)
            self.audit(cursors)
            stopped = dict(player=player, remaining=remaining(player, prediction["target"]))
        self.before_reference()
        emit("stopped", trace=cursors, **stopped)
        if reach:
            self.after_stop(prediction["target"])
        command = locate_command(origin)
        reply = self.control("command", command, timeout=120)
        emit("reference", command=command, chat=reply["chat"])
        actual = reference(reply["chat"], origin)
        error = math.dist(prediction["target"], actual)
        emit("score", reference=actual, errorBlocks=error, provisional=True, **prediction)
        return error


def run(args, *, trial_type=Trial):
    check(0 < args.seed < 2**63 and args.seconds > 0 and math.isfinite(args.max_error)
          and args.max_error >= 0, "Invalid benchmark parameters")
    display = private_display() if args.agent_display else {}
    graphics = ["--width", "854", "--height", "480"] if display else ["--headless"]
    folder = build(args.version)
    check(json.loads((RESOURCES/"horizon-resources.json").read_text())["minecraft"] == "26.3",
          "Wrong resources")
    reach = getattr(args, "reach", False)
    emit("trial", version=args.version, seed=str(args.seed), seconds=args.seconds, reach=reach,
         maxError=args.max_error, kit=trial_type.kit, **trial_type.header)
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
            trial = trial_type(proc, game, args.seed)
            trial.setup()
            error = trial.measure(args.seconds, reach)
        finally:
            try:
                shutdown(proc, NAME)
            finally:
                mq.RUN = previous
                try:
                    if proc.returncode is not None:
                        retain(game)
                finally:
                    emit("shutdown", exitCode=proc.returncode)
        check(proc.returncode == 0, "Client shutdown failed")
        check(error <= args.max_error, "Prediction exceeded error budget")
    return error


def audit_result(rows, *, kit=KIT):
    """Replay scoring from one JSONL file. This checks consistency, not authenticity."""
    check(len(rows) >= 8 and rows[0]["event"] == "trial", "Missing trial header")
    trial = rows[0]
    check(trial["kit"] == kit and trial["seconds"] > 0 and math.isfinite(trial["maxError"]),
          "Invalid trial policy")
    reach = trial.get("reach", False)
    check(type(reach) is bool, "Invalid reach policy")
    stopped, ref, score, shutdown_row, passed = rows[-5:]
    check([r["event"] for r in rows[-5:]] == ["stopped", "reference", "score", "shutdown", "passed"],
          "Incomplete or unordered score evidence")
    freezes = [i for i, row in enumerate(rows[:-5]) if row["event"] == "frozen"]
    check(len(freezes) == 1, "Missing or repeated freeze")
    index = freezes[0]
    frozen = rows[index]
    travel = rows[index+1:-5]
    check(bool(travel) == reach, "Unexpected or missing travel evidence")
    check(type(shutdown_row["exitCode"]) is int and shutdown_row["exitCode"] == 0,
          "Client shutdown failed")
    check(all(type(stopped["trace"].get(k)) is int and stopped["trace"][k] >= 0
              for k in ("input-log", "events")), "Missing input audit cursors")
    flights, moving = {}, set()
    first = None
    elapsed = 0
    for row in rows[1:index]:
        check(first is None and elapsed <= row["elapsed"] <= trial["seconds"],
              "Late or reordered solution")
        elapsed = row["elapsed"]
        if row["event"] == "eye":
            flight(flights, moving, row["id"], point(row["player"], 3), point(row["pos"], 3))
        elif row["event"] == "survey":
            first = solution(dict(active=True, stronghold=row["stronghold"]), moving)
        else:
            check(row["event"] == "progress", "Unexpected trial event")
            point(row["player"], 3)
    check(first is not None and next(iter(flights)) in moving and frozen["movingIds"] == sorted(moving)
          and elapsed == frozen["elapsed"], "Missing frozen solution or moving eyes")
    extra = {}
    if reach:
        target = first["target"]
        check(all(v % 16 == 0 for v in target) and len(travel) >= 2
              and travel[-1]["event"] == "arrived", "Missing arrival at predicted chunk")
        last = elapsed
        for row in travel[:-1]:
            check(row["event"] == "travel" and last <= row["elapsed"] <= trial["seconds"]
                  and row["remaining"] == remaining(point(row["player"], 3), target),
                  "Invalid travel evidence")
            last = row["elapsed"]
        arrival = travel[-1]
        check(last <= arrival["elapsed"] <= trial["seconds"]
              and remaining(point(arrival["player"], 3), target) <= RADIUS
              and remaining(point(arrival["observed"], 3), target) == arrival["remaining"] <= RADIUS
              and remaining(point(stopped["player"], 3), target) == stopped["remaining"] <= RADIUS,
              "Invalid arrival or stop position")
        extra = dict(arrivalSeconds=arrival["elapsed"], finalDistance=stopped["remaining"])
    origin = next(iter(flights.values()))[0]
    check(point(frozen["origin"], 3) == origin and ref["command"] == locate_command(origin),
          "Reference command not at first throw")
    actual = reference(ref["chat"], origin)
    for row in (frozen, score):
        check(point(row["target"], 2) == first["target"] and row["readings"] == first["readings"]
              and row["uncertainty"] == first["uncertainty"], "Prediction changed after freeze")
    error = math.dist(first["target"], actual)
    check(point(score["reference"], 2) == actual and score["provisional"] is True
          and score["errorBlocks"] == passed["errorBlocks"] == error <= trial["maxError"],
          "Incorrect final score or exceeded budget")
    return dict(seed=trial["seed"], version=trial["version"], errorBlocks=error,
                target=first["target"], reference=actual, seconds=elapsed, **extra)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--audit":
        offline = argparse.ArgumentParser(description="Recompute a single finished EyeLab JSONL score")
        offline.add_argument("--audit", type=Path, required=True)
        try:
            with offline.parse_args().audit.open() as records:
                emit("verified", **audit_result([json.loads(line) for line in records]))
        except (OSError, KeyError, TypeError, ValueError, RuntimeError, OverflowError) as exc:
            emit("invalid", reason=str(exc))
            raise SystemExit(1)
        raise SystemExit(0)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seed", required=True, type=int)
    parser.add_argument("--reach", action="store_true", help="Require arrival within 8 horizontal blocks")
    parser.add_argument("--seconds", default=300, type=int, help="Total time for prediction and optional travel")
    parser.add_argument("--max-error", default=32, type=float, help="Horizontal blocks")
    signal.signal(signal.SIGTERM, interrupt)
    try:
        error = run(parser.parse_args())
    except (Exception, KeyboardInterrupt) as exc:
        emit("failed", reason=str(exc))
        raise SystemExit(1)
    emit("passed", errorBlocks=error)
