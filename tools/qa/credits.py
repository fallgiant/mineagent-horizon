"""Audited survival campaign on an already running, dedicated QA title screen.

MQ_INSTANCE=mineagent-qa python3 -B tools/qa/credits.py --seconds 14400

MINEAGENT_END_TRACE=1 enables an optional read-only end-trace.jsonl for new
managed credits_lab or credits_streak trials only. It never determines a win.

Creates one new random world and retains it for inspection. Does not quit, join
an existing save or grant items. Optional fast-forward permits exactly one
pre-campaign tick rate command in an isolated lab. The audit covers Horizon's
control/input trace, world events, native campaign and persisted saves. It assumes
a trusted client and exclusive use of its native bridge. Other mods, direct file
edits or activity bypassing Horizon's trace cannot be ruled out by this script.
"""
import argparse
import gzip
import json
import math
import os
from pathlib import Path
import secrets
import struct
import time
import uuid

from field import LABS, check
from mq import INSTANCE, call, ctl
from timing import timing_detail

END = "minecraft:the_end"
OVERWORLD = "minecraft:overworld"
START = time.monotonic()
ISOLATED = tuple(f"mineagent-credits-{n}" for n in range(1, 10))
LAB_ROOT = Path.home()/".local/state/horizon-mineagent/credits-lab"


def emit(event, **data):
    print(json.dumps(dict(event=event, seconds=round(time.monotonic()-START, 2),
                          instance=INSTANCE, **data), separators=(",", ":")), flush=True)


class StallRecorder:
    """Save one native timeline per stationary episode, at most three per lab."""
    def __init__(self):
        self.key = None
        self.remaining = 3

    def observe(self, state, observed, campaign, counts):
        tick = observed.get("tick")
        pos = state["player"].get("block_pos")
        if (not self.remaining or not campaign["active"] or campaign["complete"]
                or state["screen"] != "playing" or observed.get("combat") != "idle"
                or type(tick) is not int or not pos):
            self.key = None
            return None
        key = (state["dimension"], tuple(pos), campaign["steps"], dict(counts))
        if key != self.key or tick < self.last:
            self.key, self.start, self.saved = key, tick, False
        self.last = tick
        if self.saved or tick - self.start < 3000:
            return None
        self.saved = True
        self.remaining -= 1
        try:
            receipt = native("mineagent.incident_save", reason="stationary-campaign")
            return bool(receipt.get("saved"))
        except Exception:
            # A failed recorder request cannot decide a trial or trigger retries.
            return False


def survey_receipt(campaign, previous, fluid="lava"):
    """Pass through each observed native survey once. Older clients omit it."""
    trace = campaign.get(fluid + "Survey")
    if isinstance(trace, dict) and trace.get("sequence") and trace.get("outcome"):
        key = (trace.get("tick"), trace["sequence"])
        if key != previous:
            emit(fluid + "_survey", trace=trace)
        return key
    return previous


def mould_telemetry(campaign):
    """Copy native casting receipts without treating a placed bucket as confirmed obsidian."""
    trace = campaign.get("speedcastTrace")
    if not isinstance(trace, dict):
        return {}
    fields = {"confirmed": int, "interruptions": int, "suspended": bool,
              "waterRecovered": bool, "pending": bool}
    sample = {k: trace[k] for k, t in fields.items() if type(trace.get(k)) is t}
    return {"speedcastTrace": sample} if "confirmed" in sample else {}


def shelf_telemetry(campaign):
    """Keep the native probe tick separate from the campaign sample tick."""
    trace = campaign.get("netherShelf")
    if not isinstance(trace, dict):
        return {}
    fields = {"tick": int, "reason": str, "visits": int, "pending": bool, "nextPhase": int}
    sample = {k: trace[k] for k, t in fields.items() if type(trace.get(k)) is t}
    return {"netherShelf": sample} if "tick" in sample and "reason" in sample else {}


def basalt_telemetry(campaign):
    """Keep compact diagnostics in existing samples without new audit events or probes."""
    trace = campaign.get("basaltCrossing")
    if not isinstance(trace, dict):
        return {}
    keys = ("apron", "height", "maxRise", "shoreAttempts", "reason", "attempts",
            "pathLength", "offset", "retreat", "reached", "repeats")
    sample = {k: trace[k] for k in keys if k in trace and type(trace[k]) in (int, bool, str)}
    return {"basaltCrossing": sample} if sample else {}


def retreat_telemetry(observed, campaign):
    """The controller can keep tracking a known shooter beyond the 16-block alert."""
    retreat = campaign.get("retreat")
    if not isinstance(retreat, dict):
        return {}
    shooters = []
    for e in observed.get("entities", []):
        distance = e.get("distance")
        if (e.get("hostile") and isinstance(distance, (int, float)) and 16 < distance <= 24
                and str(e.get("type")).removeprefix("minecraft:") in
                {"skeleton", "stray", "bogged", "parched", "pillager", "witch"}):
            shooters.append({k: e.get(k) for k in ("type", "distance", "pos", "health")})
    return dict(retreat={k: retreat[k] for k in
                         ("state", "replans", "lastReason", "index", "pathLength") if k in retreat},
                distantShooters=sorted(shooters, key=lambda e: e["distance"])[:8])


def forage_telemetry(observed):
    """Report observations only. Native prey checks also use size, taming and other hidden data."""
    inventory = observed.get("inventory")
    free = None
    if inventory is not None:
        free = 36 - len({stack["slot"] for stack in inventory if 0 <= stack["slot"] < 36})

    # game.get_state returns only the nearest 24 entities, sorted by distance.
    entities = observed.get("entities")
    if entities is None:
        return dict(freeSlots=free, entitySampleSize=None, foodAnimals=None)
    animals = {}
    for entity in entities:
        kind = entity["type"].removeprefix("minecraft:")
        if kind not in ("cow", "pig", "sheep", "chicken", "rabbit"):
            continue
        stats = animals.setdefault(kind, dict(count=0, nearest=entity["distance"], visiblyExcluded=0))
        stats["count"] += 1
        name = entity.get("name")
        health = entity.get("health")
        if (entity.get("hostile") or entity.get("player") or ("uuid" in entity and not entity["uuid"].strip())
                or (health is not None and (not math.isfinite(health) or health <= 0))
                or (name is not None and name.lower() != kind and name != entity["type"])):
            stats["visiblyExcluded"] += 1
    return dict(freeSlots=free, entitySampleSize=len(entities), foodAnimals=animals)


# Mirror progression::pick_tier and Survey::new. A spare can be intentional.
PICK_TIERS = {name + "_pickaxe": level for level, names in enumerate(
    (("wooden", "golden"), ("stone", "copper"), ("iron",), ("diamond", "netherite")), 1)
    for name in names}


def mining_telemetry(state, inventory, nav, campaign):
    """Use the existing, separately timed control and native samples only.

    Slot numbers are zero based here. Horizon reports hotbar selection as
    1..9, inventory slots as 0..35 and the offhand as 504. The mission pin,
    crosshair, actual mining target and end of the last plan can all differ.
    """
    def selected(source):
        n = source.get("selected")
        return n-1 if type(n) is int and 1 <= n <= 9 else None

    def wear(stack):
        n = stack.get("durability_left")
        return n if type(n) is int and n >= 0 else None

    def subset(obj, keys):
        return {key: obj[key] for key in keys if key in obj}

    picks = []
    for stack in [*inventory.get("hotbar", []), *inventory.get("main", []),
                  inventory.get("offhand") or {}]:
        item = (stack.get("item") or "").removeprefix("minecraft:")
        if item in PICK_TIERS:
            slot = stack["slot"]
            picks.append(dict(slot=40 if slot == 504 else slot, item=item, left=wear(stack)))
    report = dict(pickWear=picks, inventorySelected=selected(inventory))
    step = (campaign.get("mission") or {}).get("next") or {}
    task = nav.get("task")
    digging = state.get("mining")
    if not (digging or step.get("kind") == "gather" or isinstance(task, dict) and "mine" in task
            or campaign.get("phase") in ("gathering", "checking_pickup")
            or (campaign.get("lastResult") or {}).get("strategy") in
            ("stone_stair", "prospect_level", "cut_return_step") and campaign.get("phase") == "exploring"):
        return report

    look = state.get("looking_at") or {}
    held = state.get("held") or {}
    goal = nav.get("goal") or {}
    plan = nav.get("lastPlan") or {}
    approach = dict(tick=state.get("ticks"), position=state["player"].get("position"),
                    selected=selected(state), held=held.get("item"), heldLeft=wear(held),
                    pin=step.get("observedAt") if step.get("kind") == "gather" else None,
                    digging=subset(digging, ("pos", "progress", "ticks")) if digging else None,
                    crosshair=look.get("kind"), goal=subset(goal, ("type", "pos")),
                    lastPlan=subset(plan, ("start", "end", "moves", "digCells", "complete",
                                           "reason", "searchReason", "expanded")),
                    avoidedEdges=nav.get("avoidedEdges"), fruitlessReplans=nav.get("fruitlessReplans"))
    if look.get("kind") == "block":
        approach["block"] = subset(look.get("block") or {}, ("pos", "block", "face", "distance", "loaded"))
    if goal.get("type") == "any":
        approach["goal"]["candidates"] = len(goal.get("goals") or [])
    report["miningApproach"] = approach
    return report


def pick_read(tool, **args):
    """An unavailable optional observation must not stop or validate a run."""
    try:
        reply = call(tool, instance=INSTANCE, timeout=1, **args)
        if isinstance(reply, dict) and not reply.get("error"):
            return reply
    except (OSError, ValueError):
        pass
    return {}


class PickTelemetry:
    """Sample held tools on count changes and every minute. Never infer crafts from gains."""
    def __init__(self):
        self.counts = None
        self.next_read = 0
        self.pending = None
        self.confirmed = set()
        self.by_reason = {}

    def sample(self, observed, now, mission=None):
        if "inventory" not in observed:
            return {}
        job = observed.get("job") or {}
        # The mission can still name a job that finished between status and state reads.
        mission = mission or {}
        step = mission.get("next") or {}
        jid = mission.get("job") if step.get("tool") == "crafting.craft" else None
        if not jid and job.get("tool") == "crafting.craft":
            jid = job.get("id")
        if jid and jid not in self.confirmed:
            self.pending = (jid, now)
        current = {}
        slots = {}
        for stack in observed["inventory"]:
            item = stack["item"].removeprefix("minecraft:")
            if item in PICK_TIERS:
                current[item] = current.get(item, 0) + stack["count"]
                slots[stack["slot"]] = item
        old, self.counts = self.counts, current
        if current == old and (not current or now < self.next_read):
            return {}
        if not current and old is None:
            return {}
        self.next_read = now + 60
        gains = {k: n - old.get(k, 0) for k, n in current.items()
                 if old is not None and n > old.get(k, 0)}
        menu = pick_read("inventory.get") if current else {}
        detail = {r["inventorySlot"]: r for r in menu.get("slots", [])
                  if r.get("inventorySlot") in slots and r.get("known") is True}
        tools = []
        for slot, item in sorted(slots.items()):
            row = detail.get(slot, {})
            left = row.get("durabilityLeft") if row.get("item", "").removeprefix("minecraft:") == item else None
            status = ("equipment" if slot >= 36 else "unknown" if left is None else
                      "reserved" if left <= 3 else "usable")
            tools.append(dict(item=item, slot=slot, selected=slot == observed.get("selected"),
                              durabilityLeft=left, status=status))

        report = dict(tools=tools, gains=gains)
        # Only associate a recent, uniquely identified completed job with a
        # matching gain. Short jobs can fall between samples. Totals are lower bounds.
        if gains and self.pending:
            jid, seen = self.pending
            self.pending = None
            result = pick_read("agent.job_get", id=jid) if now - seen <= 60 else {}
            item = (result.get("arguments") or {}).get("item", "").removeprefix("minecraft:")
            if (result.get("tool") == "crafting.craft" and result.get("id") == jid
                    and result.get("state") == "completed" and item in gains):
                self.confirmed.add(jid)
                peers = [t for t in tools if PICK_TIERS[t["item"]] >= PICK_TIERS[item]]
                usable = [t for t in peers if t["status"] == "usable"]
                reason = ("usable_overlap" if len(usable) >= 2 else
                          "uncertain" if not any(t["item"] == item for t in usable)
                          or any(t["status"] == "unknown" for t in peers) else
                          "worn_replacement" if any(t["status"] == "reserved" for t in peers)
                          else "no_usable_spare")
                self.by_reason[reason] = self.by_reason.get(reason, 0) + 1
                report["completedCraft"] = dict(id=jid, item=item, category=reason)
        report["confirmedCrafts"] = dict(self.by_reason)
        return dict(pickaxes=report)


def read_dat(path):
    """Read a bounded Java-edition NBT save without an external package."""
    with gzip.open(path, "rb") as stream:
        data = stream.read(8_388_609)
    check(len(data) <= 8_388_608, f"Oversized NBT in {path.name}")
    offset = 0

    def take(n):
        nonlocal offset
        check(0 <= n <= len(data)-offset, f"Invalid NBT length in {path.name}")
        offset += n
        return data[offset-n:offset]

    def scalar(fmt):
        return struct.unpack(">"+fmt, take(struct.calcsize(">"+fmt)))[0]

    def string():
        return take(scalar("H")).decode("utf-8", errors="replace")

    def parse(tag, depth=0):
        check(depth < 64, "Excessive NBT nesting")
        if 1 <= tag <= 6:
            return scalar("bhiqfd"[tag-1])
        if tag == 8:
            return string()
        if tag == 10:
            fields = {}
            while child := scalar("B"):
                key = string()
                fields[key] = parse(child, depth+1)
            return fields
        if tag == 9:
            child, size = scalar("B"), scalar("i")
            check(0 <= size <= 100_000, "Invalid NBT list")
            return [parse(child, depth+1) for _ in range(size)]
        if tag in (7, 11, 12):
            return take(scalar("i") * {7: 1, 11: 4, 12: 8}[tag])
        raise ValueError(f"Invalid NBT tag {tag}")

    check(scalar("B") == 10, "Expected NBT root compound")
    string()
    root = parse(10)
    check(offset == len(data), "Trailing NBT data")
    return root


def control(*words, timeout=30):
    result = ctl(*words, instance=INSTANCE, timeout=timeout)
    check(isinstance(result, dict) and not result.get("error") and result.get("ok", True),
          (words[0], result))
    return result


def native(tool, **args):
    reply = call(tool, instance=INSTANCE, **args)
    check(isinstance(reply, dict) and not reply.get("error"), (tool, reply))
    return reply


def persisted(root, seed, won=False, *, resume=None):
    level = read_dat(root/"level.dat")["Data"]
    settings = read_dat(root/"data/minecraft/world_gen_settings.dat")["data"]
    players = list((root/"players/data").glob("*.dat"))
    if resume is None:
        check(len(players) == 1, "Expected one saved player")
        player = read_dat(players[0])
    else:
        # The original world was created under the generic Player.
        # Horizon adopts the named profile at first shutdown and keeps
        # that owner on every subsequent in-game save as well.
        expected = resume["ownerFile"]
        allowed = {resume["ownerFile"], resume["playerFile"]}
        present = {p.name for p in players}
        check(present == allowed
              and str(uuid.UUID(bytes=level["singleplayer_uuid"]))+".dat" == expected
              and level["Version"]["Name"] == "26.3", "Unexpected saved profile or version")
        for path in players:
            record = read_dat(path)
            abilities = record["abilities"]
            check(path.name == str(uuid.UUID(bytes=record["UUID"])) + ".dat"
                  and record["playerGameType"] == 0 and not record.get("Invulnerable")
                  and (not record["seenCredits"] or won)
                  and all(abilities[key] == 0 for key in ("flying", "mayfly", "instabuild", "invulnerable")),
                  "Invalid resumed player, mode or abilities")
            if path.name == expected:
                player = record
    difficulty = level["difficulty_settings"]["difficulty"]
    check(level["LevelName"] == root.name and level["allowCommands"] == 0
          and level["GameType"] == player["playerGameType"] == 0
          and difficulty in ("easy", "normal", "hard"), "Unsafe saved world or game mode")
    check(settings["seed"] == seed and settings["bonus_chest"] == 0
          and settings["dimensions"][OVERWORLD]["generator"]["type"] == "minecraft:noise",
          "Wrong seed, bonus chest or non-standard generator")
    fight = root/"dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat"
    killed = fight.exists() and read_dat(fight)["data"]["dragon_killed"] == 1
    check(killed == won and player["seenCredits"] == int(won), "Dragon or credits evidence mismatch")
    identity = {}
    if resume is not None:
        check(player["Dimension"] in (OVERWORLD, "minecraft:the_nether", END)
              and player["Health"] > 0, "Invalid resumed player or dimension")
        identity = dict(profile=expected, dimension=player["Dimension"], position=player["Pos"])
    elif not won:
        check(0 <= level["Time"] <= 1200 and not player["Inventory"] and player["XpTotal"] == 0,
              "Expected a fresh world and empty player")
    return dict(ticks=level["Time"], difficulty=difficulty, commands=False, bonusChest=False,
                inventoryStacks=len(player["Inventory"]), dragonKilled=killed, seenCredits=won,
                playerFile=resume["playerFile"] if resume else players[0].name, **identity)


def reject_input(source, entry, observed):
    # Never log raw input records: they can contain keys, typed commands,
    # mouse coordinates and button names. The guard sample precedes the
    # poll and may be from a different tick than the rejected event.
    def counter(value):
        return value if type(value) is int and 0 <= value < 2**64 else None

    world_event = source == "events"
    origin = "user" if world_event else entry.get("origin")
    kind = entry.get("input" if world_event else "kind")
    screen = (observed or {}).get("screen")
    if origin not in ("agent", "user"):
        origin = "unknown"
    if kind not in ("key", "mouse", "wheel", "cursor", "motion", "pad", "command"):
        kind = "unknown"
    if screen not in ("playing", "inventory", "container", "dead", "win", "title",
                      "paused", "chat", "options", "creative", "gamemode-switcher"):
        screen = None
    seq = counter(entry.get("seq"))
    emit("rejected_input", source=source, origin=origin, kind=kind, seq=seq,
         tick=counter(entry.get("tick")), observedScreen=screen,
         observedTick=counter((observed or {}).get("ticks")))
    if world_event:
        raise RuntimeError("Manual intervention")
    raise RuntimeError(f"Unexpected {origin} input at {seq}")


class Trace:
    def __init__(self):
        self.inputs = control("input-log")["last"]
        self.events = control("events")["last"]
        self.opened = self.end = self.win = False

    def poll(self, name, expected=None, *, observed=None):
        # Explicit sequence checks catch overwritten ring entries even when
        # Horizon's "skipped" only reflects the caller's optional limit.
        inputs = control("input-log", "--since", self.inputs)
        for e in inputs["events"]:
            self.inputs += 1
            check(e["seq"] == self.inputs, "Input log gap")
            if e.get("origin") == "game":
                continue
            if not (expected and e.get("origin") == "agent" and e.get("kind") == "command"
                    and e.get("line") == expected):
                reject_input("input-log", e, observed)
            expected = None
        check(self.inputs == inputs["last"] and not expected, "Missing input evidence")
        changes = control("events", "--since", self.events)
        for e in changes["events"]:
            self.events += 1
            check(e["seq"] == self.events, "World event gap")
            kind = e["event"]
            if kind == "user-input":
                reject_input("events", e, observed)
            if kind == "world":
                check(not self.opened and e["state"] == "opened" and (e["name"] == name or
                      (e["name"] == "" and e["tick"] == 0 and control("state")["world"] == name)),
                      "Unexpected world change")
                self.opened = True
            elif kind == "dimension":
                self.end |= e["to"] == END
                emit("dimension", dimension=e["to"], tick=e["tick"])
            elif kind == "screen":
                check(e["to"] not in ("creative", "gamemode-switcher"), "Creative UI")
                if e["to"] == "win":
                    check(self.end, "Credits without End entry")
                    self.win = True
            elif kind == "death":
                emit("death", tick=e["tick"], cause=e.get("cause"))
        check(self.events == changes["last"], "Missing world evidence")


def guard(name, epoch):
    # Horizon can report the new dimension before its player exists. Never
    # accept an incomplete snapshot or skip the input and event sequence audit.
    deadline = time.monotonic()+12
    while True:
        state = control("state")
        status = control("status")
        server = status["server"]
        check(state["world"] == name and state["gamemode"] == "survival" and not status["creative"]
              and server["address"] == "local" and server["players"] == [server["name"]],
              "Expected the same solo survival world")
        bridge = native("mineagent.bridge_status")
        check(bridge["instance"] == INSTANCE and bridge["epoch"] == epoch, "Native session changed")
        if bridge["inWorld"] and state.get("player"):
            adapter = bridge.get("adapter") or {}
            timing = {k: adapter[k] for k in (
                "snapshotUs", "brainUs", "tickUs", "peakSnapshotUs", "peakBrainUs", "peakTickUs"
            ) if type(adapter.get(k)) is int and adapter[k] >= 0}
            detail = timing_detail(adapter.get("timingDetail"), timing)
            if detail is not None:
                state = dict(state, agentTimingDetail=detail)
            if type(adapter.get("fullbright")) is bool:
                state = dict(state, fullbright=adapter["fullbright"])
            return dict(state, agentTimingUs=timing) if timing else state
        check(time.monotonic() < deadline, "Player did not load after a dimension transition")
        time.sleep(.1)


def campaign_attempts(seconds):
    # A successful boss fight alone can need hundreds of short handoffs.
    # Allow one replan per two seconds on long trials. Stage-specific limits,
    # progress checks and the external wall-clock deadline remain independent.
    return min(10_000, max(2048, int(seconds) // 2))


def run(seconds, seed=None, *, lab_game_dir=None, recovery=False, fast_start=False, resume=None):
    if lab_game_dir is None:
        check(INSTANCE in LABS, f"Refusing non-lab instance {INSTANCE}")
        game = Path.home()/".local/share/horizon/instances"/INSTANCE
    else:
        game = Path(lab_game_dir)
        check(INSTANCE in ISOLATED and game.parent == LAB_ROOT/INSTANCE
              and game.name.startswith("run-") and game.resolve() == game and game.is_dir()
              and not (game/"saves").is_symlink(), "Expected a dedicated credits lab directory")
    state = control("state")
    check(state["screen"] == "title" and state["world"] is None, "Start at the QA title screen")
    if resume is None:
        name = "Credits_" + secrets.token_hex(10)
        seed = seed if seed is not None else 1 + secrets.randbelow((1 << 63)-1)
        check(0 < seed < 1 << 63, "Expected a positive signed 64-bit seed")
        root = game/"saves"/name
        check(not root.exists() and not root.is_symlink()
              and all(w["folder"] != name for w in control("worlds")["worlds"]), "Existing save")
        trace = Trace()
        emit("creating", world=name, seed=str(seed), recovery=recovery, fastStart=fast_start)
        control("open", name, seed, timeout=180)
        expected = f"open {name} {seed}"
        remaining = 3
    else:
        import credits_resume
        check(lab_game_dir is not None and INSTANCE in ISOLATED and seed is None,
              "Resume requires an isolated lab and no seed override")
        name, seed = resume["world"], resume["seed"]
        recovery, fast_start = resume["recovery"], resume["fastStart"]
        remaining = 3 - resume["used"]
        root = game/"saves"/name
        check([w["folder"] for w in control("worlds")["worlds"]] == [name], "Missing original world")
        before = credits_resume.checkpoint(game, INSTANCE, resume)
        check(before["ticks"] == resume["ticks"] and before["dimension"] == resume["dimension"],
              "Save changed before launch")
        trace = Trace()
        emit("resuming", world=name, seed=str(seed), recovery=recovery, fastStart=fast_start,
             priorRespawns=resume["used"], checkpoint=resume["checkpoint"])
        control("open", name, timeout=180)
        expected = f"open {name}"
    control("wait-ready", 180, timeout=200)
    trace.poll(name, expected)
    check(trace.opened, "Missing world-open event")
    speed = None
    if lab_game_dir is not None:
        from qa_speed import accelerate
        speed = accelerate(native)
        if speed:
            # Horizon redacts console lines. The exact single tick command and
            # both clock receipts are checked by accelerate before accepting
            # this one sequence entry. Empty inventory and save checks follow.
            trace.poll(name, "command <redacted>")
    epoch = native("mineagent.bridge_status")["epoch"]
    initial = guard(name, epoch)
    check(initial["dimension"] == (OVERWORLD if resume is None else resume["dimension"])
          and initial["screen"] == "playing", "Bad spawn")
    if resume is not None:
        check(math.dist(initial["player"]["position"], before["position"]) <= 5,
              "Unexpected saved player position")
    else:
        inv = control("inventory")
        check(inv["counts"] == {} and inv["carried"] is None, "Starting supplies")
    control("save", timeout=120)
    trace.poll(name, "save", observed=initial)
    start = persisted(root, seed, resume=resume)
    if resume is not None:
        check(start["ticks"] >= resume["ticks"] and math.dist(start["position"], before["position"]) <= 5
              and start["dimension"] == initial["dimension"] and start["difficulty"] == resume["difficulty"],
              "Loaded a different save")
        trace.end |= initial["dimension"] == END
    if speed:
        start["speed"] = speed
    emit("spawn" if resume is None else "resume_start", world=name, **start)
    status = native("agent.campaign_status")
    check(not status["active"], "Campaign already active")
    current = guard(name, epoch)
    search = {}
    if resume is not None and resume.get("searchReceipt") and status.get("resumeLakeCapability"):
        search = credits_resume.search_args(resume, status, current, control("inventory"))
    previous = None
    last_cast = None
    last_survey = last_water = None
    heartbeat = 0.0
    stalls = StallRecorder() if lab_game_dir is not None and os.getenv("MINEAGENT_QA_INCIDENTS") else None
    picks = PickTelemetry()
    deadline = time.monotonic()+seconds
    started = False
    # Optional supplementary observations only, never part of the win gate.
    from fresh_end_trace import Observer
    witness = Observer(game if lab_game_dir is not None and resume is None else None,
                       name, INSTANCE, epoch, START, control)
    try:
        receipt = native("agent.campaign_start", goal="credits", freshWorld=True, discardSurplus=True,
               maxAttempts=campaign_attempts(seconds),
               autoShelter=True, autoRespawn=recovery and remaining > 0,
               portalCamp=bool(lab_game_dir is not None and resume is None and recovery and remaining > 0),
               maxRespawns=max(remaining, 1), fastStart=fast_start, **search)
        started = True
        if search:
            expected = (48, 0) if search["resumeLake"] == "spent48" else (0, 8)
            check(receipt.get("resumeLake") == search["resumeLake"]
                  and (receipt.get("lakeLegs"), receipt.get("lakeStalls")) == expected,
                  "Native resume search receipt mismatch")
        while True:
            state = guard(name, epoch)
            trace.poll(name, observed=state)
            campaign = native("agent.campaign_status")
            check(campaign["creativeSeen"] is False, "Campaign saw creative mode")
            # Preserve bucket receipts even when the mission phase stays constant.
            cast = campaign.get("compactEdgeTrace")
            receipt = {k: v for k, v in cast.items() if k != "tick"} if cast else None
            if receipt and receipt != last_cast:
                emit("compact_cast", trace=cast)
            last_cast = receipt
            last_survey = survey_receipt(campaign, last_survey)
            last_water = survey_receipt(campaign, last_water, "water")
            mould = mould_telemetry(campaign)
            key = (campaign["phase"], campaign["steps"], campaign["attempts"], state["player"]["health"],
                   state["dimension"], campaign["active"], campaign["complete"], mould)
            if key != previous or time.monotonic() >= heartbeat:
                heartbeat = time.monotonic() + 10
                nav = native("baritone.get_status")
                prior = campaign.get("lastResult") or {}
                job_id = prior.get("job") if prior.get("phase") == "job_failed" else None
                job = call("agent.job_get", instance=INSTANCE, id=job_id) if job_id else None
                observed = native("game.get_state") if state["screen"] == "playing" else {}
                threats = sorted((e for e in observed.get("entities", []) if e.get("hostile")
                                  and e.get("distance", 99) <= 16), key=lambda e: e["distance"])[:8]
                inventory = control("inventory")
                incident = stalls.observe(state, observed, campaign, inventory["counts"]) if stalls else None
                emit("campaign", **({"stallIncident": incident} if incident is not None else {}),
                     **retreat_telemetry(observed, campaign), threats=[{k: e.get(k) for k in ("type", "distance", "pos", "health")}
                                          for e in threats], combat=observed.get("combat"), navigation={k: nav.get(k) for k in (
                         "state", "task", "replans", "allowBreak", "allowPlace", "lastReason", "next", "blocksBroken", "index", "pathLength", "planning", "searchExpanded")},
                     agentTimingUs=state.get("agentTimingUs"), agentTimingDetail=state.get("agentTimingDetail"),
                     fullbright=state.get("fullbright"),
                     jobFailure=job, action=prior.get("action"), phase=campaign["phase"], dimension=state["dimension"],
                     steps=campaign["steps"], attempts=campaign["attempts"], active=campaign["active"],
                     complete=campaign["complete"], screen=state["screen"],
                     respawns=campaign.get("respawns", 0), health=state["player"]["health"], food=state["player"]["food"],
                     reclaim=campaign.get("reclaim"), blocking=observed.get("blocking"),
                     usingItem=observed.get("usingItem"), observedTick=observed.get("tick"),
                     onGround=observed.get("onGround"), inWater=observed.get("inWater"),
                     eyeInWater=observed.get("eyeInWater"), air=observed.get("air"),
                     dragonCycle=campaign.get("dragonCycle"), dragonPhase=campaign.get("dragonPhase"),
                     fleece=campaign.get("fleece"), bedSupply=campaign.get("bedSupply"),
                     **({"resumeLake": search["resumeLake"]} if search else {}),
                     lakeLegs=campaign.get("lakeLegs"), lakeStalls=campaign.get("lakeStalls"),
                     deepLakeLegs=campaign.get("deepLakeLegs"), deepLakeProbe=campaign.get("deepLakeProbe"),
                     conventionalBankMisses=campaign.get("conventionalBankMisses"),
                     island=campaign.get("island"), boat=campaign.get("boat"),
                     **basalt_telemetry(campaign), **shelf_telemetry(campaign), **mould,
                     inventory=inventory["counts"], **forage_telemetry(observed),
                     **mining_telemetry(state, inventory, nav, campaign),
                     **picks.sample(observed, time.monotonic(), campaign.get("mission")),
                     position=state["player"].get("block_pos"),
                     planSnapshot=(campaign.get("mission") or {}).get("lastPlanSnapshot"),
                     previousPlanSnapshot=prior.get("lastPlanSnapshot"),
                     next=(campaign.get("mission") or {}).get("next"),
                     strategy=(campaign.get("lastResult") or {}).get("strategy"),
                     destination=(campaign.get("lastResult") or {}).get("destination"),
                     lastNext=(campaign.get("lastResult") or {}).get("next"),
                     lastPhase=(campaign.get("lastResult") or {}).get("phase"))
                previous = key
            # A native completion can land between the two socket reads.
            if not campaign["active"] or campaign["complete"]:
                state = guard(name, epoch)
                trace.poll(name, observed=state)
            if state["screen"] == "win":
                check(state["dimension"] == END and trace.end and trace.win, "Unverified win screen")
                control("save", timeout=120)
                trace.poll(name, "save", observed=state)
                final = persisted(root, seed, won=True, resume=resume)
                if resume is not None:
                    check(final["ticks"] >= start["ticks"] and final["profile"] == start["profile"]
                          and final["difficulty"] == start["difficulty"], "Changed resume identity")
                check(start["playerFile"] == final["playerFile"], "Different saved player")
                state = guard(name, epoch)
                check(state["screen"] == "win", "Credits closed during audit")
                trace.poll(name, observed=state)
                break
            check(campaign["active"] and not campaign["complete"],
                  f"Campaign stopped before confirmed credits: {str(campaign.get('lastResult'))[:240]}")
            check(time.monotonic() < deadline, f"Timeout in {campaign['phase']}")
            witness.pause(state,campaign)
    finally:
        witness.close()
        if started:
            guard(name, epoch)
            if native("agent.campaign_status")["active"]:
                native("agent.campaign_cancel")
    trace.poll(name)
    emit("credits" if resume is None else "resumed_credits", ok=True, world=name, seed=str(seed),
         screen="win", recovery=recovery, respawns=campaign.get("respawns", 0),
         inputSeq=trace.inputs, eventSeq=trace.events, **final)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=14400)
    parser.add_argument("--seed",type=int,help="Replay terrain in a new world, default random")
    args = parser.parse_args()
    if args.seconds < 1:
        parser.error("--seconds must be positive")
    try:
        run(args.seconds,args.seed)
    except (Exception, KeyboardInterrupt) as exc:
        emit("failed", ok=False, reason=f"{type(exc).__name__}: {exc}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
