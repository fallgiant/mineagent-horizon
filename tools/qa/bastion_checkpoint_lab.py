"""Supply an arrival beside a live Nether portal and measure unassisted trades.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 760 -- \
  python3 -B -u tools/qa/bastion_checkpoint_lab.py VERSION --case all

Only a final verdict after shutdown counts. A verified non-pearl roll is a
successful trade. --require-eye additionally requires at least one crafted eye.
No natural generation, portal transition or credits claim.
"""
import argparse
from collections import Counter
import os
from pathlib import Path
import signal
import tempfile

if __name__ == "__main__":
    os.environ["MQ_INSTANCE"] = "mineagent-lab-4"

from bastion_variants import BastionVariant, CASES, BRICKS
from barter_lab import REWARDS
from dimension_lab import course, guard, mq, owns_control, shutdown, NETHER as LAB
from field import check
from nether_field import emit, NETHER

PORTAL = ("fill -9 111 -2 -9 115 1 obsidian",
          "fill -9 112 -1 -9 114 0 nether_portal[axis=z]")


def report(event, **values):
    emit(event, supplied=True, creditsEligible=False, **values)


def score(case, gold, seconds, rows):
    """Independently reconcile all observed rewards including converted pearls."""
    check(rows and rows[0]["event"] == "start" and rows[-1]["event"] == "result",
          "Missing checkpoint or result")
    start, result = rows[0], rows[-1]
    check(start["case"] == case == result["case"] and start["kit"]["gold_ingot"] == gold
          and result["crossedFirst"] and result["crossing"] and result["seconds"] <= seconds,
          "Missing timely crossing")
    sign = -1 if case == "housing" else 1
    check(all(-2 <= x <= 0 and y >= 112 + (case == "bridge") and z*sign >= 2
              for x, y, z in result["crossing"]), "Invalid flank")
    offers, receipts = [], []
    loot = Counter()
    sample = None
    for row in rows[1:-1]:
        if row["event"] == "sample":
            check(row["health"] == 20, "Damage during approach")
            sample = row["inventory"]
        elif row["event"] == "offer":
            check(len(offers) == len(receipts) and row["spent"] == len(offers)+1 <= gold,
                  "Unmatched offer")
            offers.append(row["seconds"])
        else:
            check(row["event"] == "receipt" and len(offers) == len(receipts)+1
                  and row["delayTicks"] >= 80 and len(row["loot"]) == 1, "Unmatched receipt")
            item, amount = next(iter(row["loot"].items()))
            check(item in REWARDS and type(amount) is int and amount > 0, "Invalid reward")
            receipts.append(row["loot"])
            loot.update(row["loot"])
    eye = int(loot["ender_pearl"] > 0)
    check(sample and offers and len(offers) == len(receipts) == result["spent"]
          and receipts == result["receipts"] and (eye or len(offers) == gold)
          and sample.get("gold_ingot", 0) == gold-len(offers)
          and sample.get("blaze_powder", 0) == 1-eye and sample.get("ender_eye", 0) == eye
          and all(sample.get(k, 0) + (eye if k == "ender_pearl" else 0) == loot[k] for k in REWARDS)
          and result["completed"] == bool(eye) and result["outcome"] == ("eye" if eye else "rng_miss"),
          "Unverified loot, unspent gold, or incomplete crafting")
    return dict(case=case, firstOfferSeconds=offers[0], seconds=result["seconds"],
                spent=len(offers), pickups=dict(loot), eye=bool(eye))


class Arrival(BastionVariant):
    def __init__(self, epoch, case, gold, proc, cancelled):
        super().__init__(epoch, case, gold)
        self.proc, self.cancelled = proc, cancelled
        self.rows = []

    def guard(self, dimension=None):
        check(owns_control(self.proc, LAB), "Lost disposable client")
        return super().guard(dimension)

    def terrain(self):
        return [*super().terrain(), *PORTAL]

    def spawn(self, kind, x, y, z):
        if not self.stats:
            for stat in ("damage_taken", "damage_dealt"):
                name = self.tag + str(len(self.stats)) + "s"
                chat = self.command(f"scoreboard objectives add {name} minecraft.custom:minecraft.{stat}", NETHER)
                check(chat and "Created" in chat[-1], chat)
                self.stats[stat] = name
            self.verify_bank()
        super().spawn(kind, x, y, z)

    def verify_bank(self):
        for cell, block in [("-9 112 0", "nether_portal[axis=z]"), ("-1 111 0", "lava"),
                            (f"-1 {111+self.height} {4*self.sign}", BRICKS)]:
            self.command(f"execute if block {cell} {block}", NETHER, "Test passed")

    def record(self, event, **data):
        check(not self.cancelled(), "Interrupted")
        self.rows.append(dict(event=event, **data))
        report(event, **{"case": self.case, **data})

    def fight(self, seconds):
        super().fight(seconds)
        self.verify_bank()
        for name in self.stats.values():
            self.command(f"execute unless score @s {name} matches 1..", NETHER, "Test passed")
        self.command(f"execute if entity @e[tag={self.tag},type=piglin]", NETHER, "Test passed. Count: 1")
        if self.result == "missing_receipt":
            source = f"@e[tag={self.tag},type=piglin,limit=1]"
            data = {key: self.command(f"data get entity {source} {key}", NETHER)[-1:]
                    for key in ["Inventory", "equipment.mainhand", "equipment.offhand"]}
            report("missing_receipt", case=self.case, merchant=data,
                   remainingDrops=self.command("execute if entity @e[type=item,distance=..10]", NETHER)[-1:])
        self.metrics = score(self.case, self.gold, seconds, self.rows)


def run(version, cases, gold, seconds, require_eye, cancelled):
    check(mq.INSTANCE == LAB and cases and all(c in CASES for c in cases)
          and 1 <= gold <= 32 and 15 <= seconds <= 600, "Invalid supplied trial")
    run_cases(version, cases, gold, seconds, require_eye, cancelled, Arrival)


def run_cases(version, cases, gold, seconds, require_eye, cancelled, trial_type):
    check(mq.INSTANCE == LAB and cases and 15 <= seconds <= 600, "Invalid supplied trial")
    course.private_display()
    folder = course.build(version)
    check((course.RESOURCES/"horizon-resources.json").is_file(), "Missing pinned resources")
    cache = course.CACHE
    cache.mkdir(mode=0o700, exist_ok=True, parents=True)
    check(cache.resolve() == cache and cache.stat().st_uid == os.getuid()
          and not cache.stat().st_mode & 0o022, "Unsafe workspace")
    scores = []
    with tempfile.TemporaryDirectory(prefix="bastion-", dir=cache) as home, \
            tempfile.TemporaryDirectory(prefix="bst-", dir="/tmp") as tmp:
        game, runtime = Path(home), Path(tmp)
        course.copy_world(game)
        check(not cancelled(), "Interrupted")
        previous = course.NAME, mq.RUN
        course.NAME, mq.RUN = LAB, runtime/"horizon-mineagent"
        try:
            mq.RUN.mkdir(mode=0o700)
            proc = course.launch(game, folder, runtime)
            try:
                course.wait_course(proc, cancelled)
                epoch = guard(proc, LAB)
                for case in cases:
                    check(not cancelled(), "Interrupted")
                    report("checkpoint", case=case, gold=gold, seconds=seconds, version=version)
                    trial = trial_type(epoch, case, gold, proc, cancelled)
                    trial.run(seconds)
                    guard(proc, LAB, epoch)
                    scores.append(trial.metrics)
                    report("measured", **trial.metrics)
            finally:
                shutdown(proc, LAB)
            check(proc.returncode == 0 and not cancelled(), "Unclean shutdown or interrupted")
        finally:
            course.NAME, mq.RUN = previous
    check(not require_eye or any(s["eye"] for s in scores), "No verified crafted eye")
    report("verdict", passed=True, scores=scores, version=version, requireEye=require_eye)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--case", choices=(*CASES, "all"), default="all")
    parser.add_argument("--gold", type=int, default=4)
    parser.add_argument("--seconds", type=int, default=90)
    parser.add_argument("--require-eye", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    run(args.version, CASES if args.case == "all" else [args.case], args.gold,
        args.seconds, args.require_eye, lambda: interrupted)
