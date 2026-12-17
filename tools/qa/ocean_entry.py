"""Optional supplied ocean entry trial on a disposable natural world.

python3 -B -u tools/qa/ocean_entry.py VERSION --agent-display > ocean.jsonl
python3 -B -u tools/qa/ocean_entry.py VERSION --agent-display --armored > armored.jsonl
python3 -B tools/qa/ocean_entry.py --audit ocean.jsonl
python3 -B tools/qa/ocean_entry.py VERSION --agent-display --probe-membership

The probe uses a separate disposable fixed-seed fixture, never the travel trial.

A dry approach below the seabed is valid. Surface arrival at the predicted
column is diagnostic only. A successful stop requires an actual stronghold
piece below ocean water within the existing 128-block entry limit.
The first sustained dry surface within the planner's 160 cardinal steps
is diagnostic only. Neither a bank nor a surface arrival proves entry.
Live rows include stronghold.ocean and optional bankWarnings. These never
change scores, issue commands, add events or shorten the trial.
"""
import argparse
import math
import os
from pathlib import Path
import signal
import sys
import time

import boat_lab as boat
import eye_lab as eye
from field import check

# Vanilla 26.3 uses "type" for inline loot predicates. LocationPredicate's
# structures field checks getStructureWithPieceAt, not the enclosing start box.
PIECE = '{"type":"minecraft:location_check","predicate":{"structures":"minecraft:stronghold"}}'
CHECKS = [
    # A failing nonterminal condition drops the command source silently in
    # Horizon. Give each condition its own terminal receipt.
    f"execute if predicate {PIECE}",
    f"execute positioned ~ ~1 ~ if predicate {PIECE}",
    "execute if biome ~ 62 ~ #minecraft:is_ocean",
    "execute if block ~ 62 ~ water",
    "execute if block ~ 61 ~ water",
]
MENU_LIMIT = 20
MENU_SECONDS = 8
MENU_SCREENS = ("inventory", "container")
BANK_STEPS = 160  # endgame/ocean.rs horizontal_work, integer X/Z cells
ENTRY_RADIUS = 128  # Existing Euclidean bound on sampled room and final stop
BRICKS = {"stone_bricks", "mossy_stone_bricks", "cracked_stone_bricks",
          "infested_stone_bricks", "infested_mossy_stone_bricks", "infested_cracked_stone_bricks",
          "stone_brick_stairs", "stone_brick_slab", "end_portal_frame"}


def bank_steps(player, target):
    return sum(abs(math.floor(x) - math.floor(t)) for x, t in zip(player[::2], target))


def dry(row):
    return (row["vehicleObserved"] is True and row["vehicle"] is None and row["vehicleId"] is None
            and row["vehicleYaw"] is None
            and (row.get("boat") is None or row["boat"].get("active") is False)
            and row["onGround"] is True and row["inWater"] is False and row["hazard"] is False
            and type(row["air"]) is int and row["air"] >= 270
            and type(row["health"]) in (float, int) and 10 <= row["health"] <= 20)


def room(row):
    """Conservative stop trigger. Nearby bricks alone cannot certify entry."""
    p = eye.point(row["player"], 3)
    if not dry(row) or p[1] > 54 or not row.get("masonry"):
        return False
    feet = tuple(map(math.floor, p))
    x, y, z = feet
    marks = set()
    for block in row["masonry"]:
        a, b, c = eye.point(block["pos"], 3)
        check(block["block"] in BRICKS and all(type(n) is int for n in (a, b, c))
              and max(abs(a-x), abs(c-z)) <= 2 and -2 <= b-y <= 3, "Invalid masonry sample")
        check((a, b, c) not in marks, "Repeated masonry cell")
        marks.add((a, b, c))
    # A mined stair can stop on a masonry roof with solid blocks on
    # every side. Require a walkable three-tile line through our feet
    # before cancelling. Only the server can certify piece membership.
    if "occupied" not in row:
        return False
    occupied = set()
    for cell in row["occupied"]:
        a, b, c = eye.point(cell, 3)
        check(all(type(n) is int for n in (a, b, c)) and abs(a-x) <= 2 and abs(c-z) <= 2
              and b in (y, y+1) and (a, b, c) not in occupied, "Invalid room obstruction")
        occupied.add((a, b, c))

    def open_floor(a, c):
        return ((a, y-1, c) in marks and (a, y, c) not in occupied and (a, y+1, c) not in occupied
                and (a, y, c) not in marks and (a, y+1, c) not in marks)

    return any(all(open_floor(x+dx*i, z+dz*i) for i in range(first, first+3))
               for dx, dz in ((1, 0), (0, 1)) for first in (-2, -1, 0))


class Journey:
    def __init__(self, target):
        self.target = target
        self.ride = boat.Evidence("supplied")
        self.last = self.dry_since = None
        self.milestones = {}
        self.bank_since = self.bank = None

    def observe(self, row):
        t = row["elapsed"]
        check(self.last is None or self.last < t, "Reordered ocean observations")
        check(type(row["health"]) in (float, int) and 0 < row["health"] <= 20, "Invalid health")
        if "supplyMenus" in row:
            menus = row["supplyMenus"]
            check(isinstance(menus, list) and 0 < len(menus) <= MENU_LIMIT
                  and all(screen in MENU_SCREENS for screen in menus), "Invalid supply interruption")
            # No continuity credit through a menu, even for a single short
            # transition between otherwise matching observations.
            self.dry_since = self.bank_since = self.ride.last = None
        self.ride.observe(row)
        pos = eye.point(row["player"], 3)
        d = eye.remaining(pos, self.target)
        if d <= eye.RADIUS and pos[1] >= 60:
            self.milestones.setdefault("surfaceArrival", t)
        # Preserve the original milestone schema for trials in progress.
        # This replayable diagnostic does not certify footing or tool wear.
        steps = bank_steps(pos, self.target)
        if self.ride.best and pos[1] >= 60 and steps <= BANK_STEPS and dry(row):
            if self.bank_since is None or t - self.last > 1.5:
                self.bank_since = t
            if self.bank is None and t - self.bank_since >= 1:
                self.bank = dict(elapsed=t, player=list(pos), cardinalSteps=steps)
        else:
            self.bank_since = None
        if self.ride.best and d <= ENTRY_RADIUS and dry(row):
            if self.dry_since is None or t - self.last > 1.5:
                self.dry_since = t
            if t - self.dry_since >= 1:
                self.milestones.setdefault("dismounted", t)
        else:
            self.dry_since = None
        self.last = t
        if self.dry_since is not None and t - self.dry_since >= 1 and pos[1] <= 54:
            self.milestones.setdefault("belowSea", t)
            return room(row)
        return False


class BankWatch:
    """Advisory only, independent of Journey and the evidence validator."""
    def __init__(self):
        self.since = None
        self.best = self.returns = 0
        self.previous = None
        self.warned = set()

    def observe(self, row, bank):
        if bank is None:
            return []
        t = row["elapsed"]
        data = (row.get("stronghold") or {}).get("ocean")
        data = data if isinstance(data, dict) else {}
        def count(key):
            n = data.get(key)
            return n if type(n) is int and n >= 0 else 0

        if count("roomSearch") or row.get("vehicle") is not None:
            return []
        if self.since is None:
            self.since = t
        # A dispatched cut does not mean we reached its tread. Count the
        # pending one only when the player's dry feet match that exact cell.
        pending = data.get("pending")
        arrived = dry(row) and pending == list(map(math.floor, row["player"]))
        progress = max(0, count("cuts") - int(pending is not None and not arrived))
        if progress > self.best:
            self.best, self.since, self.returns = progress, t, 0
            self.warned.clear()
        phase = row.get("phase")
        if phase != self.previous and phase in ("exploring", "swimming_ashore"):
            self.returns += 1
        self.previous = phase
        elapsed = t - self.since
        warnings = []
        for reason, stalled in (
            ("repeated_bank_approach", self.best == 0 and (
                self.returns >= 3 or count("setbacks") >= 2 or count("interruptions") >= 2)),
            ("no_cut_progress", elapsed >= 15),
        ):
            if stalled and reason not in self.warned:
                self.warned.add(reason)
                warnings.append(dict(reason=reason, seconds=round(elapsed, 2),
                                     completedTreads=self.best, returns=self.returns))
        return warnings


class Ocean(boat.trial_type("supplied")):
    kit = dict(eye.KIT, oak_boat=1, diamond_pickaxe=1)
    policy = dict(eye.Trial.policy, freshWorld=True, allowBreak=True, allowPlace=True)
    header = dict(case="ocean_entry", campaign=policy, supplied=True, creditsEligible=False)

    def sample(self, active):
        state = self.native("game.get_state", entities=True)
        status = self.native("agent.campaign_status")
        bridge = self.native("mineagent.bridge_status")
        check(state["instance"] == bridge["instance"] == eye.NAME and bridge["epoch"] == self.epoch
              and state["inWorld"] and bridge["inWorld"] and state["dimension"] == eye.OVERWORLD
              and not state["dead"] and not state["creative"] and state["health"] > 0
              and status["active"] is active and not status.get("creativeSeen")
              and not status.get("respawns"), "Lost survival session")
        adapter = bridge["adapter"]
        motion = adapter["motion"].split()
        row = dict(player=state["position"], onGround=state["onGround"], air=state["air"],
                   health=state["health"], phase=status.get("phase"), navigation=state["navigation"],
                   inWater="water=false" not in motion, boat=status.get("boat"),
                   hazard="lava=false" not in motion or "fire=false" not in motion,
                   **{k: adapter[k] for k in ("vehicleObserved", "vehicleId", "vehicle", "vehicleYaw")})
        # Keep the native nearest-24 sample separate from scoring. No names
        # or UUIDs, and no additional calls while a campaign is running.
        entities = state.get("entities", [])
        retreat = status.get("retreat") or {}
        row["defense"] = dict(
            tick=state.get("tick"), food=state.get("food"), combat=state.get("combat"),
            blocking=state.get("blocking"), survival=state.get("survival"),
            held=next((i["item"] for i in state.get("inventory", [])
                       if i["slot"] == state.get("selected")), None),
            retreat={k: retreat[k] for k in ("state", "next", "goal", "lastReason", "replans")
                     if k in retreat},
            sampleSize=len(entities),
            mobs=[{k: e[k] for k in ("id", "type", "pos", "distance", "health") if k in e}
                  for e in entities if e.get("hostile") and not e.get("player")],
        )
        stronghold = status.get("stronghold")
        if isinstance(stronghold, dict) and isinstance(stronghold.get("ocean"), dict):
            row["stronghold"] = dict(ocean=stronghold["ocean"])
        if dry(row) and row["player"][1] <= 54 and eye.remaining(row["player"], self.target) <= ENTRY_RADIUS:
            nearby = self.native("world.inspect_movement", radius=2)
            if nearby["feet"] == list(map(math.floor, row["player"])):
                row["masonry"] = [dict(pos=b["pos"], block=b["block"])
                                  for b in nearby["blocks"] if b["block"] in BRICKS]
                if row["masonry"]:
                    y = nearby["feet"][1]
                    row["occupied"] = [b["pos"] for b in nearby["blocks"] if b["pos"][1] in (y,y+1)]
        return row

    def wait_playing(self, deadline, cursors):
        """Never count a crafting menu as a travel or arrival observation."""
        menus = []
        while True:
            state = self.guard()
            screen, player = state["screen"], state["player"]
            status = self.native("agent.campaign_status") if screen in MENU_SCREENS else None
            self.audit(cursors)
            check(time.monotonic() < deadline, f"Travel observation expired on {screen}")
            check(state["gamemode"] == "survival" and state["paused"] is False
                  and type(player["health"]) in (int, float) and 0 < player["health"] <= 20
                  and player["flying"] is False,
                  f"Invalid travel state: screen={screen}, mode={state['gamemode']}, "
                  f"health={player.get('health')}, flying={player.get('flying')}, paused={state['paused']}")
            if screen == "playing":
                eye.verified_player(state)
                return menus
            eye.point(player["position"], 3)
            check(screen in MENU_SCREENS and len(menus) < MENU_LIMIT,
                  f"Unexpected or persistent travel screen: {screen}")
            if not menus:
                deadline = min(deadline, time.monotonic() + MENU_SECONDS)
            action = (status.get("lastResult") or {}).get("action")
            check(status["active"] is True and status["creativeSeen"] is False
                  and status["respawns"] == 0 and status["phase"] == "boat_supply"
                  and action == "crafting.craft",
                  f"Unverified travel menu: {screen}, phase={status.get('phase')}, action={action}")
            menus.append(screen)
            time.sleep(.15)

    def reach(self, target, start, seconds, cursors):
        self.target = target
        self.journey = Journey(target)
        watch = BankWatch()
        self.start, self.seconds, self.cursors = start, seconds, cursors
        while time.monotonic() - start < seconds:
            menus = self.wait_playing(start + seconds, cursors)
            row = self.sample(True)
            if menus:
                row["supplyMenus"] = menus
            row["elapsed"] = time.monotonic()-start
            check(row["elapsed"] <= seconds, "Ocean observation exceeded trial limit")
            hit = self.journey.observe(row)
            if not hit and (warnings := watch.observe(row, self.journey.bank)):
                row["bankWarnings"] = warnings
            eye.emit("ocean", **row, milestones=self.journey.milestones,
                     dryBank=self.journey.bank)
            if hit:
                self.entry = row["player"]
                return
            time.sleep(.3)
        raise RuntimeError(f"Entry timed out after {self.journey.milestones}")

    def validate_stop(self, target, player):
        # EyeLab cancelled the campaign. Continue the input audit through
        # five unassisted seconds before asking any server-side questions.
        check(same_cell(player, self.entry) and eye.remaining(player, target) <= ENTRY_RADIUS,
              "Moved away from the observed room during cancellation")
        self.stop = player
        first = previous = None
        # The control socket records "wait" as external input. Poll only
        # read-only state and require actual unpaused simulation progress.
        for _ in range(6):
            while True:
                state = self.guard()
                observed = eye.verified_player(state)
                tick = state["ticks"]
                check(type(tick) is int and tick >= 0 and state["paused"] is False
                      and same_cell(observed, player) and time.monotonic()-self.start <= self.seconds,
                      "Interrupted ocean hold")
                if previous is None or tick - previous >= 20:
                    break
                check(tick >= previous, "Rewound ocean clock")
                time.sleep(.1)
            previous = tick
            self.audit(self.cursors)
            row = self.sample(False)
            row.update(elapsed=time.monotonic()-self.start, observed=list(observed), tick=tick)
            eye.emit("hold", **row)
            validate_hold(row, self.seconds, player)
            if first is None:
                first = row["elapsed"]
        check(row["elapsed"] - first >= 4, "Survival interval too short")

    def after_stop(self, target):
        self.journey.ride.result()
        for text in CHECKS:
            check(self.native("agent.campaign_status")["active"] is False, "Campaign resumed")
            chat = self.control("command", text)["chat"]
            player = eye.verified_player(self.guard())
            eye.emit("membership", command=text, chat=chat, player=player)
            verify_membership(text, chat, player, self.stop)


def same_cell(player, stop):
    return tuple(map(math.floor, player)) == tuple(map(math.floor, stop))


def verify_membership(text, chat, player, stop):
    check(chat[-1:] == ["Test passed"] and same_cell(player, stop), f"Server rejected {text}")


def validate_hold(row, seconds, stop):
    check(room(row) and type(row["elapsed"]) in (int, float)
          and math.isfinite(row["elapsed"]) and row["elapsed"] <= seconds
          and same_cell(eye.point(row["observed"], 3), stop)
          and same_cell(row["player"], stop), "Lost safe room after cancellation")


class ArmoredOcean(Ocean):
    """A separately scored post-Nether loadout. Same survival and entry checks."""
    gear = {
        "armor.feet": (36, "iron_boots"), "armor.legs": (37, "iron_leggings"),
        "armor.chest": (38, "iron_chestplate"), "armor.head": (39, "iron_helmet"),
        "weapon.offhand": (40, "shield"), "hotbar.4": (4, "iron_sword"),
    }
    base_kit = Ocean.kit
    kit = dict(Ocean.kit, **{item: 1 for _, item in gear.values()})
    header = dict(Ocean.header, case="ocean_entry_armored")

    def setup(self):
        super().setup(initial_kit=self.base_kit)
        for slot, (_, item) in self.gear.items():
            self.guard()
            self.control("command", f"item replace entity @s {slot} with minecraft:{item}")
        self.control("wait", 10)
        receipt = {}
        for slot, (_, item) in self.gear.items():
            self.guard()
            text = f"execute if items entity @s {slot} minecraft:{item}"
            check(self.control("command", text)["chat"][-1:] == ["Test passed. Count: 1"],
                  f"Missing server equipment at {slot}")
            receipt[slot] = item
        observed = self.native("game.get_state", entities=False)["inventory"]
        items = {i["slot"]: (i["item"].removeprefix("minecraft:"), i["count"]) for i in observed}
        check(len(items) == len(observed) == len(self.kit)
              and dict(items.values()) == self.kit
              and all(items.get(slot) == (item, 1) for slot, item in self.gear.values()),
              "Wrong equipped starting inventory")
        eye.emit("equipped", slots=receipt)


def audit_result(rows):
    check(rows, "Missing ocean trial")
    trial = rows[0]
    variant = ArmoredOcean if trial.get("case") == "ocean_entry_armored" else Ocean
    if variant is ArmoredOcean:
        check(len(rows) > 1 and rows[1] == dict(event="equipped", slots={
            slot: item for slot, (_, item) in variant.gear.items()}), "Missing equipment receipt")
        rows = [trial, *rows[2:]]
    check(trial["event"] == "trial" and trial["reach"] is True and trial["kit"] == variant.kit
          and all(type(v) is int for v in trial["kit"].values())
          and trial["supplied"] is True and trial["creditsEligible"] is False
          and type(trial["seconds"]) is int and trial["seconds"] > 0
          and type(trial["maxError"]) in (int,float) and trial["maxError"] >= 0
          and isinstance(trial["version"], str) and trial["version"].strip()
          and isinstance(trial["seed"], str) and trial["seed"].isascii() and trial["seed"].isdecimal()
          and 0 < int(trial["seed"]) < 2**63
          and all(trial[k] == v for k,v in variant.header.items())
          and all(type(trial["campaign"][k]) is type(v) for k,v in Ocean.policy.items()),
          "Wrong ocean policy")
    freeze = next((i for i, row in enumerate(rows) if row["event"] == "frozen"), None)
    stop_index = len(rows) - len(CHECKS) - 5
    hold_index = stop_index - 6
    check(freeze and hold_index > freeze + 1, "Incomplete ocean evidence")
    stopped, *checks = rows[stop_index:-4]
    check([r["event"] for r in [stopped, *checks]] == ["stopped"] + ["membership"] * len(CHECKS),
          "Missing server checks after cancellation")
    # Project just the triangulation and reference records onto EyeLab's
    # solver-only audit. Actual travel and room geometry are checked below.
    solver = [dict(trial, reach=False), *rows[1:freeze+1], stopped, *rows[-4:]]
    score = eye.audit_result(solver, kit=variant.kit)
    check(all(v % 16 == 0 for v in score["target"]), "Expected chunk corner")
    journey = Journey(score["target"])
    candidate = False
    for row in rows[freeze+1:hold_index]:
        check(not candidate and row["event"] == "ocean" and score["seconds"] <= row["elapsed"]
              <= trial["seconds"], "Reordered ocean samples")
        candidate = journey.observe(row)
        check(row["milestones"] == journey.milestones, "Invalid progress evidence")
        if "dryBank" in row:
            check(row["dryBank"] == journey.bank, "Invalid bank evidence")
    check(candidate, "No dry entry after a mounted crossing")
    player = eye.point(stopped["player"], 3)
    check(eye.remaining(player, score["target"]) == stopped["remaining"] <= ENTRY_RADIUS
          and same_cell(player, rows[hold_index-1]["player"]), "Unexpected stronghold")
    hold = rows[hold_index:stop_index]
    last = journey.last
    previous = None
    for row in hold:
        check(row["event"] == "hold" and last < row["elapsed"] and type(row.get("tick")) is int
              and row["tick"] >= 0 and (previous is None or row["tick"]-previous >= 20),
              "Invalid survival evidence")
        previous = row["tick"]
        validate_hold(row, trial["seconds"], player)
        last = row["elapsed"]
    check(last - hold[0]["elapsed"] >= 4, "Survival interval too short")
    for text, row in zip(CHECKS, checks, strict=True):
        check(row["command"] == text, "Wrong membership predicate")
        verify_membership(text, row["chat"], eye.point(row["player"], 3), player)
    return dict(score, case=variant.header["case"], supplied=True, creditsEligible=False, kit=variant.kit,
                crossing=journey.ride.result(), milestones=journey.milestones, dryBank=journey.bank,
                entrySeconds=journey.last, survivedSeconds=last-hold[0]["elapsed"], player=player)


class MembershipProbe(eye.Trial):
    """Check command semantics on a fresh copy of the original failed seed."""
    kit = {}
    header = dict(case="membership_probe", supplied=True, creditsEligible=False)

    def measure(self, seconds, reach=False):
        check(not reach and self.seed == 990671, "Probe requires the fixed control seed")
        check(self.native("agent.campaign_status")["active"] is False, "Unexpected campaign")
        self.guard()
        self.control("command", "gamemode creative @s")
        self.control("wait", 10)
        check(self.guard()["gamemode"] == "creative", "Probe requires creative fixture")
        self.control("command", "tp @s -333.5 68 -1375.5")
        self.control("wait", 60)
        state = self.guard()
        check(state["gamemode"] == "creative"
              and eye.remaining(state["player"]["position"], [-333.5, -1375.5]) < 8,
              "Did not load control column")

        def query(text):
            text = "execute positioned -333.5 -18 -1375.5 " + text.removeprefix("execute ")
            reply = self.control("command", text)
            chat = reply["chat"]
            eye.emit("probe", command=text, chat=chat)
            check(chat[-1:] in (["Test passed"], ["Test failed"]), "No terminal response")
            return chat[-1] == "Test passed"

        # First establish loaded terrain and the ocean above it. The fixture
        # column was chosen from the *failed* run and is never a travel goal.
        check(query("execute if block ~ -19 ~ stone_bricks"), "Missing control floor")
        surface = [query(text) for text in CHECKS[2:]]
        check(not query(f"execute positioned ~ 120 ~ if predicate {PIECE}"), "Sky matched stronghold")
        feet, head = (query(text) for text in CHECKS[:2])
        inside = [y for y in range(-32, -14)
                  if query(f"execute positioned ~ {y} ~ if predicate {PIECE}")]
        eye.emit("probe_column", matchedY=inside, feet=feet, head=head, surface=surface)
        check(feet == (-18 in inside) and head == (-17 in inside), "Inconsistent relative checks")
        check(any(y+1 in inside for y in inside), "No positive two-cell control")
        check(all(surface), "Control column is not ocean below open water")
        return 0


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--audit", type=Path)
    modes.add_argument("--probe-membership", action="store_true")
    modes.add_argument("--armored", action="store_true")
    parser.add_argument("--agent-display", action="store_true")
    parser.add_argument("--seed", type=int, default=990671)
    parser.add_argument("--seconds", type=int, default=1800)
    parser.add_argument("--max-error", type=float, default=32)
    parser.set_defaults(reach=True)
    args = parser.parse_args()
    if args.audit:
        eye.emit("verified", **audit_result(boat.read(args.audit)))
        return
    check(args.version, "A pinned version is required")
    signal.signal(signal.SIGTERM, eye.interrupt)
    if args.probe_membership:
        check(args.seed == 990671, "Probe requires the fixed control seed")
        args.reach = False
        eye.run(args, trial_type=MembershipProbe)
        eye.emit("probe_complete", supplied=True, creditsEligible=False)
        return
    error = eye.run(args, trial_type=ArmoredOcean if args.armored else Ocean)
    eye.emit("passed", errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("failed", reason=str(exc))
        sys.exit(1)
