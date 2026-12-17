"""Read and validate credits-lab provenance before opening an existing trial.

An audit chain helps detect mistakes and changed evidence. As for a fresh
trial, the client, private lab owner and contents outside the trace are trusted.
"""
from contextlib import contextmanager
import fcntl
import hashlib
import json
import math
import os
import re
import shutil
import uuid

import credits
from credits import check


def private(path):
    check(path.resolve(strict=True) == path and path.is_dir()
          and path.stat().st_uid == os.getuid() and not path.stat().st_mode & 0o077,
          f"Expected private lab directory: {path}")


def regular(path):
    check(not path.is_symlink() and path.is_file() and path.stat().st_uid == os.getuid()
          and path.stat().st_nlink == 1, f"Expected local file: {path}")
    return path


def managed(game, instance):
    check(instance in credits.ISOLATED and game.parent == credits.LAB_ROOT/instance
          and re.fullmatch(r"run-[a-z0-9_]{8}", game.name), "Invalid trial directory")
    for folder in (credits.LAB_ROOT, game.parent, game):
        private(folder)


@contextmanager
def exclusive(game, instance):
    managed(game, instance)
    fd = os.open(game, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def digest(path):
    with regular(path).open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def profile(name):
    raw = hashlib.md5(f"OfflinePlayer:{name}".encode()).digest()
    return str(uuid.UUID(bytes=raw, version=3))+".dat"


def checkpoint(game, instance, info):
    """Do not let Horizon's open-or-create command silently make a new save."""
    managed(game, instance)
    check(re.fullmatch(r"Credits_[a-f0-9]{20}", info["world"])
          and info["ownerFile"] == profile(f"CreditsQA{instance[-1]}")
          and info["playerFile"] == profile("Player"), "Invalid resume profile")
    saves = game/"saves"
    private(saves)
    root = saves/info["world"]
    check(list(saves.iterdir()) == [root], "Expected only the original save")
    private(root)
    for directory, folders, files in root.walk(on_error=raise_error):
        for child in folders:
            private(directory/child)
        for child in files:
            regular(directory/child)
    # Probe the existing JVM-compatible lock read-only. Never create a lock
    # or keep it held while the integrated server is trying to open the save.
    with regular(root/"session.lock").open("rb") as lock:
        fcntl.lockf(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
    if "checkpoint" in info:
        for path in (root/"level.dat", root/"data/minecraft/world_gen_settings.dat",
                     root/"players/data"/info["ownerFile"], root/"players/data"/info["playerFile"]):
            check(digest(path) == info["checkpoint"][path.name], "Save changed after inspection")
    saved = credits.persisted(root, info["seed"], resume=info)
    check(saved["ticks"] >= info["ticks"] and saved["difficulty"] == info["difficulty"],
          "Save predates the audit or difficulty changed")
    return saved


def raise_error(error):
    raise error


def verify_profile_retry(game, info, folder, after, config, events):
    launch, create, shutdown, failure = events
    check(launch["event"] == "resume_launch" and launch["directory"] == str(game)
          and launch["version"] == config["version"] and config["resume"] == str(game)
          and create["event"] == "resuming" and create["world"] == info["world"]
          and create["seed"] == str(info["seed"]) and create["fastStart"] is info["fastStart"]
          and create["recovery"] is info["recovery"] and shutdown["event"] == "shutdown"
          and shutdown["exitCode"] == 0 and failure["event"] == "failed" and failure["ok"] is False
          and failure["reason"] == "RuntimeError: Unexpected saved profile or version",
          "Not a clean pre-campaign profile failure")
    root = game/"saves"/info["world"]
    if after is None:
        checkpoint(game, game.parent.name, info)
    for filename in ("level.dat", "world_gen_settings.dat", info["ownerFile"], info["playerFile"]):
        if after:
            path = after/filename
        elif filename == "level.dat":
            path = root/filename
        elif filename == "world_gen_settings.dat":
            path = root/"data/minecraft"/filename
        else:
            path = root/"players/data"/filename
        before = credits.read_dat(folder/filename)
        current = credits.read_dat(regular(path))
        if filename == "level.dat":
            before, current = before["Data"], current["Data"]
            check(0 <= current.pop("Time") - before.pop("Time") <= 1200,
                  "Unexpected play time before retry")
            for d in (before, current):
                d.pop("LastPlayed", None)
        elif filename == info["ownerFile"]:
            for d in (before, current):
                d.pop("warden_spawn_tracker", None)
        check(before == current, f"Pre-campaign failure changed {filename}")


def passive_trace(row):
    # These are the extra native receipts emitted by credits.run between
    # campaign samples. Never let them stand in for a campaign observation.
    if set(row) != {"event", "instance", "seconds", "trace"}:
        return False
    trace = row["trace"]
    if not isinstance(trace, dict) or not trace:
        return False
    if row["event"] == "compact_cast":
        return any(k != "tick" for k in trace)
    return (row["event"] in ("water_survey", "lava_survey")
            and type(trace.get("sequence")) is int and trace["sequence"] > 0
            and isinstance(trace.get("outcome"), str) and bool(trace["outcome"]))


def search_receipt(events):
    """Only two unambiguous pre-water stops. Never infer a route or restore a target."""
    rows = [r for r in events if r["event"] == "campaign"]
    if len(rows) < 3 or events[-1]["event"] in ("death", "dimension"):
        return None
    last = rows[-1]
    block, counts = last.get("position"), last.get("inventory")
    if not (isinstance(block, list) and len(block) == 3 and all(type(v) is int for v in block)
            and isinstance(counts, dict) and all(type(v) is int and v > 0 for v in counts.values())
            and counts.get("minecraft:bucket", 0) >= 2 and counts.get("minecraft:flint_and_steel")):
        return None
    # Missing older observations cannot establish the original automatic cap.
    prev = -1
    for r in rows:
        legs, stalls = r.get("lakeLegs"), r.get("lakeStalls")
        inv = r.get("inventory")
        if not (type(legs) is int and prev <= legs <= 48 and legs >= 0
                and type(stalls) is int and 0 <= stalls <= 8
                and r.get("dimension") == credits.OVERWORLD and r.get("respawns") == 0
                and isinstance(inv, dict) and "minecraft:water_bucket" not in inv):
            return None
        prev = legs
    pair = last["lakeLegs"], last["lakeStalls"]
    marker = {(48, 0): "spent48", (0, 8): "stalled8"}.get(pair)
    if not marker or any(r["event"] in ("dimension", "death") for r in events):
        return None
    if marker == "stalled8":
        # Reconstruct the baseline only at the original stall, before any kit gains.
        first = next(i for i, r in enumerate(rows) if r["lakeStalls"] == 8)
        if not any(r["lakeStalls"] in range(1, 8) for r in rows[:first]) or any(
                r["lakeStalls"] != 8 or r.get("position") != block or r["inventory"] != counts
                for r in rows[first:]):
            return None
    elif not any(0 < r["lakeLegs"] < 48 for r in rows):
        return None
    tick = -1
    for r in rows[-2:]:
        plan = r.get("planSnapshot")
        if plan is None:
            plan = r.get("previousPlanSnapshot")
        now = r.get("observedTick")
        if not (r.get("active") is True and r.get("screen") == "playing"
                and r.get("onGround") is True and r.get("inWater") is False
                and r.get("position") == block and r["inventory"] == counts
                and (r["lakeLegs"], r["lakeStalls"]) == pair
                and isinstance(plan, dict) and plan.get("surveyLakes") is False
                and plan.get("block") == block and plan.get("onGround") is True
                and plan.get("inWater") is False and type(plan.get("tick")) is int
                and type(now) is int and tick < plan["tick"] <= now <= plan["tick"] + 60):
            return None
        tick = plan["tick"]
    return dict(marker=marker, block=block, counts=counts, planTick=tick)


def search_args(info, status, state, inventory):
    receipt = info.get("searchReceipt")
    if (not receipt or status.get("resumeLakeCapability") != receipt["marker"]
            or state.get("dimension") != credits.OVERWORLD or state.get("screen") != "playing"
            or state["player"].get("block_pos") != receipt["block"]
            or inventory.get("counts") != receipt["counts"] or inventory.get("carried") is not None):
        return {}
    return {"resumeLake": receipt["marker"]}


def history(game, instance, *, continuation=False):
    managed(game, instance)
    resumes = game/"resumes"
    if resumes.exists() or resumes.is_symlink():
        private(resumes)
        previous = sorted(resumes.iterdir())
    else:
        previous = []
    info = dict(used=0, attempt=len(previous)+1, ownerFile=profile(f"CreditsQA{instance[-1]}"))
    for index, folder in enumerate([game, *previous]):
        if index:
            check(folder.name == f"{index:04}", "Missing or unexpected continuation")
            private(folder)
        config = json.loads(regular(folder/"config.json").read_text())
        path = regular(folder/"audit.jsonl")
        events = [json.loads(line) for line in path.read_text().splitlines()]
        check(len(events) >= 4 and all(e["instance"] == instance for e in events)
              and config["instance"] == instance, "Wrong or incomplete trial")
        launch, create = events[:2]
        if index:
            check(launch["attempt"] == index and launch["previous"] == info["previous"]
                  and launch["evidence"] == str(folder) and create["priorRespawns"] == info["used"], "Broken resume evidence chain")
            archived = {"level.dat", "world_gen_settings.dat", info["ownerFile"], info["playerFile"]}
            check(set(create["checkpoint"]) in (archived, archived | {"latest.log"})
                  and all(digest(folder/name) == value for name, value in create["checkpoint"].items()),
                  "Archived checkpoint changed")
            if len(events) == 4:
                # The original verifier expected the generic profile
                # on a live save. It failed BEFORE campaign_start. Bind
                # the retry to identical evidence on both sides of that
                # failed launch, including any future audit-chain checks.
                after = previous[index] if index < len(previous) else None
                if after:
                    private(after)
                verify_profile_retry(game, info, folder, after, config, events)
                info["previous"] = {k: digest(folder/k) for k in ("audit.jsonl", "client.log", "config.json")}
                continue
        check(len(events) >= 6, "Incomplete trial")
        # Entering a previously visited dimension may emit before the
        # first save snapshot. Keep those events in the parent audit.
        pos = 2
        while pos < len(events) - 2 and events[pos]["event"] == "dimension":
            pos += 1
        spawn = events[pos]
        shutdown, failure = events[-2:]
        expected = ["resume_launch", "resuming", "resume_start"] if index else ["launch", "creating", "spawn"]
        check([launch["event"], create["event"], spawn["event"]] == expected and launch["directory"] == str(game)
              and launch["version"] == config["version"]
              and re.fullmatch(r"native-7ec3f5b-[0-9a-f]+", launch["version"]),
              "Trial identity mismatch")
        check(shutdown["event"] == "shutdown" and shutdown["exitCode"] == 0
              and failure["event"] == "failed" and failure.get("ok") is False
              and failure["reason"].startswith(("KeyboardInterrupt:", "RuntimeError: Timeout in ",
                                                "RuntimeError: Campaign stopped before confirmed credits:")),
              "Only cleanly interrupted or unsuccessful campaigns are resumable")
        middle = events[pos+1:-2]
        check(all((e["event"] in ("dimension", "death", "campaign") or passive_trace(e)) and not e.get("complete")
                  and e.get("screen") not in ("creative", "gamemode-switcher", "win") for e in middle)
              and any(e["event"] == "campaign" for e in middle), "Invalid prior campaign evidence")
        if not index:
            check(re.fullmatch(r"Credits_[a-f0-9]{20}", create["world"]) and 0 < int(create["seed"]) < 1 << 63
                  and config["seed"] in (None, int(create["seed"])) and 0 <= spawn["ticks"] <= 1200
                  and spawn["inventoryStacks"] == 0 and spawn["difficulty"] in ("easy", "normal", "hard")
                  and spawn["playerFile"] == profile("Player"), "Missing fresh start")
            info.update(world=create["world"], seed=int(create["seed"]), playerFile=spawn["playerFile"],
                        difficulty=spawn["difficulty"], ticks=spawn["ticks"],
                        recovery=config.get("recovery", False), fastStart=config.get("fast_start", False))
        else:
            check(spawn["ticks"] >= info["ticks"] and spawn["profile"] == info["ownerFile"],
                  "Changed owner or earlier save")
        check(spawn["world"] == create["world"] == info["world"] and str(info["seed"]) == create["seed"]
              and spawn["playerFile"] == info["playerFile"] and spawn["difficulty"] == info["difficulty"]
              and create.get("recovery", False) is info["recovery"] and create.get("fastStart", False) is info["fastStart"]
              and all(spawn[k] is False for k in ("commands", "bonusChest", "seenCredits", "dragonKilled")),
              "Changed identity, policy or game mode")
        # No inherited proof from a different attempt. A pre-start profile retry
        # has no new campaign, so only the most recent real audit is considered.
        info.pop("searchReceipt", None)
        if continuation and info["used"] == 0 and (receipt := search_receipt(middle)):
            info["searchReceipt"] = receipt
        spent = max(sum(e["event"] == "death" for e in middle), max(e.get("respawns", 0) for e in middle))
        info.update(used=info["used"]+spent, ticks=spawn["ticks"],
                    previous={k: digest(folder/k) for k in ("audit.jsonl", "client.log", "config.json")})
    check(info["used"] <= (3 if info["recovery"] else 0), "Recovery budget exhausted")
    return info


def same_loadout(player, receipt):
    # 26.3 persists worn armor and offhand separately from storage.
    counts = {}
    equipment = player.get("equipment", {})
    if not isinstance(equipment, dict) or not isinstance(player.get("Inventory"), list):
        return False
    for stack in [*player["Inventory"], *equipment.values()]:
        if not isinstance(stack, dict) or not isinstance(stack.get("id"), str):
            return False
        amount = stack.get("count", 1)
        if type(amount) is not int or amount <= 0:
            return False
        counts[stack["id"]] = counts.get(stack["id"], 0) + amount
    return counts == receipt["counts"]


def prepare(game, instance):
    info = history(game, instance, continuation=True)
    # Horizon writes its settings and logs in this home. Never let a
    # redirected top-level entry point at somebody else's client.
    for entry in game.iterdir():
        if entry.is_dir():
            private(entry)
        else:
            regular(entry)
    saved = checkpoint(game, instance, info)
    info.update(ticks=saved["ticks"], dimension=saved["dimension"])
    folder = game/"resumes"/f'{info["attempt"]:04}'
    folder.parent.mkdir(mode=0o700, exist_ok=True)
    folder.mkdir(mode=0o700)
    # Keep the examined player, generator and level files and the game log
    # even if a later shutdown rotates them. Never write into saves/.
    root = game/"saves"/info["world"]
    files = [root/"level.dat", root/"data/minecraft/world_gen_settings.dat",
             root/"players/data"/info["playerFile"], root/"players/data"/info["ownerFile"]]
    if (game/"logs").exists() or (game/"logs").is_symlink():
        private(game/"logs")
        if (game/"logs/latest.log").exists():
            files.append(game/"logs/latest.log")
    info["checkpoint"] = {}
    for path in files:
        copy = folder/path.name
        shutil.copyfile(regular(path), copy)
        info["checkpoint"][copy.name] = digest(copy)
    if "searchReceipt" in info and (saved["dimension"] != credits.OVERWORLD
            or list(map(math.floor, saved["position"])) != info["searchReceipt"]["block"]
            or not same_loadout(credits.read_dat(folder/info["ownerFile"]), info["searchReceipt"])):
        del info["searchReceipt"]
    return folder, info
