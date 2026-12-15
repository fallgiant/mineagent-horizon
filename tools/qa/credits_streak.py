"""Three consecutive fresh random worlds, one native build, no resume or seed options."""
import argparse
import json
import os
from pathlib import Path
import signal
import tempfile
import time

import credits
import credits_lab
import credits_resume
import survival_report
from credits import check

REQUIRED = 3


def validate_policy(policy):
    check(set(policy) == {"instance", "version", "seconds", "agent_display", "fast_start",
                          "recovery", "seed", "resume"}
          and type(policy["seconds"]) is int and policy["seconds"] > 0
          and policy["instance"] in credits.ISOLATED and policy["agent_display"] is True
          and policy["fast_start"] is True and policy["recovery"] is True
          and policy["seed"] is None and policy["resume"] is None, "Invalid series policy")


def exact(a, b):
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def unique_object(pairs):
    # A second "event" or "seed" can otherwise overwrite the original.
    value = dict(pairs)
    check(len(value) == len(pairs), "Duplicate key in streak evidence")
    return value


def verify_player(game, result, instance):
    root = game / "saves" / result["world"]
    owner = credits_resume.profile(f"CreditsQA{instance[-1]}")
    if (root / "players/data" / owner).exists():
        # survival_report.verify_win already checked the adopted owner.
        return
    # A retained generic-only profile normally takes the fresh-save branch
    # in credits.persisted, which does not check UUID or player abilities.
    # Use its strict profile verification with the *same* file in both
    # roles. This only reads NBT and never opens the world for play.
    player = credits_resume.profile("Player")
    credits.persisted(root, int(result["seed"]), won=True,
                      resume=dict(ownerFile=player, playerFile=player))


def verify(game, policy, series, index, seen):
    check(game.parent == credits.LAB_ROOT / policy["instance"] and game.resolve() == game,
          "Unexpected game location")
    config = json.loads(credits_resume.regular(game / "config.json").read_text(),
                        object_pairs_hook=unique_object)
    check(exact(config, dict(policy, series=series, ordinal=index, inherited=None))
          and config["seed"] is None and config["resume"] is None,
          "Changed policy, seeded replay or interrupted series")
    trace = credits_resume.regular(game / "audit.jsonl")
    with trace.open("rb") as stream:
        for line in stream:
            json.loads(line, object_pairs_hook=unique_object)
    result = survival_report.attempt(trace)
    check(result["result"] == "credits" and result["origin"] == "fresh"
          and result["difficulty"] == "normal" and result["version"] == policy["version"],
          f"World {index} lacks verified fresh Normal credits")
    check(result["seed"] not in seen, "Repeated seed")
    verify_player(game, result, policy["instance"])
    seen.add(result["seed"])
    return result["seed"]


def audit(path):
    rows = [json.loads(line, object_pairs_hook=unique_object)
            for line in credits_resume.regular(path).read_text().splitlines()]
    check(len(rows) == 2 + REQUIRED * 2, "Incomplete or interrupted streak")
    policy = rows[0]["policy"]
    check(set(rows[0]) == {"policy"}, "Unexpected series header")
    validate_policy(policy)
    seen = set()
    for i in range(1, REQUIRED + 1):
        start, stop = rows[2*i-1:2*i+1]
        check(set(start) == {"begin","game"} and exact(start["begin"], i), "Missing or reordered world")
        seed = verify(Path(start["game"]), policy, path.parent.name, i, seen)
        check(exact(stop, {"won": i, "seed": seed}), "Mismatched win")
    check(exact(rows[-1], {"complete": REQUIRED}), "No completion record")
    return sorted(seen)


def run(policy):
    validate_policy(policy)
    root = credits.LAB_ROOT
    check(root.resolve() == root and root.is_dir(), "Missing private lab")
    folder = Path(tempfile.mkdtemp(prefix="streak-", dir=root))
    path = folder / "series.jsonl"
    print(json.dumps(dict(event="series", evidence=str(path))), flush=True)
    seen = set()
    with path.open("x") as stream:
        def record(**data):
            print(json.dumps(data), file=stream, flush=True)
            os.fsync(stream.fileno())
        record(policy=policy)
        for index in range(1, REQUIRED + 1):
            games = []
            def register(game):
                check(not games, "Multiple starts in one trial")
                record(begin=index, game=str(game))
                games.append(game)
            args = argparse.Namespace(**policy, series=folder.name, ordinal=index)
            credits.START = time.monotonic()
            if credits_lab.run(args, register=register) != 0:
                record(failed=index)
                raise RuntimeError(f"Streak broken on world {index}")
            check(len(games) == 1, "Missing world registration")
            seed = verify(games[0], policy, folder.name, index, seen)
            record(won=index, seed=seed)
        record(complete=REQUIRED)
    return audit(path)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", nargs="?")
    parser.add_argument("--instance", choices=credits.ISOLATED)
    parser.add_argument("--seconds", type=int, default=14400)
    parser.add_argument("--audit", type=Path)
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, credits_lab.interrupt)
    if args.audit:
        seeds = audit(args.audit.resolve())
    else:
        if not args.version or not args.instance or args.seconds < 1:
            parser.error("Supply VERSION, --instance and a positive per-world time budget")
        seeds = run(dict(version=args.version, instance=args.instance, seconds=args.seconds,
                         fast_start=True, recovery=True, agent_display=True, seed=None, resume=None))
    print(json.dumps(dict(verifiedConsecutiveCredits=REQUIRED, seeds=seeds)))
