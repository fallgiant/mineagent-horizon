"""Supply an arrival beside a live Nether portal and measure unassisted trades.

python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 760 -- \
  python3 -B -u tools/qa/bastion_checkpoint_lab.py VERSION --case all

Use --case bridge --full-pack to require one ingot staged from full storage.
Only a final verdict after shutdown counts. A verified non-pearl roll is a
successful trade. --require-eye additionally requires at least one crafted eye.
For a sustained vanilla barter run with no supplied pearls or loot overrides:
python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 1620 -- \
  python3 -B -u tools/qa/bastion_checkpoint_lab.py VERSION --case bridge --pearl-stock
Requires 12 crafted eyes from repeated verified trades. Gold exhaustion fails.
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


class GoldExhausted(RuntimeError):
    """Only raised when every supplied ingot bought a confirmed reward."""


def score(case, gold, seconds, rows, target=1):
    """Independently reconcile all observed rewards including converted pearls."""
    check(rows and rows[0]["event"] == "start" and rows[-1]["event"] == "result",
          "Missing checkpoint or result")
    start, result = rows[0], rows[-1]
    check(start["case"] == case == result["case"] and start["kit"]["gold_ingot"] == gold
          and result["crossedFirst"] and result["crossing"] and result["seconds"] <= seconds,
          "Missing timely crossing")
    if target > 1:
        check(start["kit"].get("blaze_powder") == target and not start["kit"].get("ender_eye")
              and not any(start["kit"].get(k) for k in REWARDS), "Supplied rewards or wrong powder")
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
            if target > 1:
                check(loot["ender_pearl"] < target and (item != "ender_pearl" or 2 <= amount <= 4),
                      "Extra offer or invalid pearl roll")
            receipts.append(row["loot"])
            loot.update(row["loot"])
    eye = target if loot["ender_pearl"] >= target else 0
    check(sample and offers and len(offers) == len(receipts) == result["spent"]
          and receipts == result["receipts"] and (eye or len(offers) == gold)
          and sample.get("gold_ingot", 0) == gold-len(offers)
          and sample.get("blaze_powder", 0) == target-eye and sample.get("ender_eye", 0) == eye
          and all(sample.get(k, 0) + (eye if k == "ender_pearl" else 0) == loot[k] for k in REWARDS)
          and result["completed"] == bool(eye) and result["outcome"] == ("eye" if eye else "rng_miss"),
          "Unverified loot, unspent gold, or incomplete crafting")
    if target > 1 and eye != target:
        raise GoldExhausted(("Insufficient pearls", loot["ender_pearl"], len(offers)))
    return dict(case=case, firstOfferSeconds=offers[0], seconds=result["seconds"],
                spent=len(offers), pickups=dict(loot), eye=bool(eye), crafted=eye)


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
            if self.eye_target > 1:
                name = self.tag + "eye"
                chat = self.command(f"scoreboard objectives add {name} minecraft.crafted:minecraft.ender_eye", NETHER)
                check(chat and "Created" in chat[-1], chat)
                self.stats["eyes"] = name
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
        for stat, name in self.stats.items():
            if stat == "eyes":
                continue
            self.command(f"execute unless score @s {name} matches 1..", NETHER, "Test passed")
        self.command(f"execute if entity @e[tag={self.tag},type=piglin]", NETHER, "Test passed. Count: 1")
        if self.result == "missing_receipt":
            source = f"@e[tag={self.tag},type=piglin,limit=1]"
            data = {key: self.command(f"data get entity {source} {key}", NETHER)[-1:]
                    for key in ["Inventory", "equipment.mainhand", "equipment.offhand"]}
            report("missing_receipt", case=self.case, merchant=data,
                   remainingDrops=self.command("execute if entity @e[type=item,distance=..10]", NETHER)[-1:])
        self.metrics = score(self.case, self.gold, seconds, self.rows, self.eye_target)
        if self.eye_target > 1:
            self.command(f"execute if score @s {self.stats['eyes']} matches {self.eye_target}", NETHER, "Test passed")
            report("verified_eyes", case=self.case, crafted=self.eye_target,
                   pearls=self.metrics["pickups"]["ender_pearl"], goldSpent=self.metrics["spent"])


class Packed(Arrival):
    """One storage ingot, no spare slots, no partial reward stacks."""
    def __init__(self, epoch, case, gold, proc, cancelled):
        check(case == "bridge" and gold == 1, "Expected the single-ingot bridge checkpoint")
        super().__init__(epoch, case, gold, proc, cancelled)
        self.storage_tick = self.held_tick = self.hotbar = self.paid_tick = None

    def kit(self):
        kit = super().kit()
        for i in range(3, 35):
            kit[f"hotbar.{i}" if i < 9 else f"inventory.{i-9}"] = "stone 64"
        kit["inventory.26"] = "gold_ingot"
        return kit

    def observe_pack(self, game):
        if self.paid_tick is not None:
            return
        slots = {i["slot"]: (i["item"].removeprefix("minecraft:"), i["count"])
                 for i in game["inventory"] if 0 <= i["slot"] < 36}
        tick = game["tick"]
        gold = [i for i, (item, _) in slots.items() if item == "gold_ingot"]
        check(sum(stack == ("stone",64) for stack in slots.values()) == 32
              and slots.get(0) == ("iron_sword",1) and slots.get(1) == ("cooked_beef",12)
              and slots.get(2) == ("blaze_powder",1), "Filler or travel kit changed")
        if self.storage_tick is None:
            check(gold == [35] and slots[35] == ("gold_ingot",1), "Wrong starting ingot")
            self.storage_tick = tick
            report("storage", tick=tick, slot=35, occupied=len(slots))
        if gold:
            slot = gold[0]
            check(len(gold) == 1 and slots[slot] == ("gold_ingot",1) and len(slots) == 36,
                  "Pack changed before payment")
            if slot == 35:
                check(self.hotbar is None, "Swap was reversed")
                return
            check(3 <= slot < 9 and self.hotbar in (None, slot) and slots[35] == ("stone",64)
                  and tick > self.storage_tick, "No direct swap into the hotbar")
            self.hotbar = slot
            if game["selected"] == slot and self.held_tick is None:
                self.held_tick = tick
                report("held", tick=tick, slot=slot, occupied=len(slots), replacedBy="stone")
            check(self.held_tick is None or game["selected"] == slot, "Lost selection")
            return
        check(self.held_tick is not None and tick > self.held_tick
              and game["selected"] == self.hotbar and set(range(36)) - slots.keys() == {self.hotbar},
              "Missing held-ingot payment or wrong slot freed")
        self.paid_tick = tick
        report("freed", tick=tick, slot=self.hotbar)

    def fight(self, seconds):
        super().fight(seconds)
        check(self.paid_tick is not None and self.metrics["spent"] == 1, "No staged offer")
        item, amount = next(iter(self.metrics["pickups"].items()))
        # The base trial independently checks the merchant, ingot delta and
        # every server pickup counter, including pearls later crafted away.
        self.command("execute if items entity @s container.* stone", NETHER,
                     "Test passed. Count: 2048")
        self.command("execute if items entity @s inventory.26 stone", NETHER,
                     "Test passed. Count: 64")
        if not self.metrics["eye"]:
            self.command(f"execute if items entity @s hotbar.{self.hotbar} {item}", NETHER,
                         f"Test passed. Count: {amount}")
        self.metrics.update(storageTick=self.storage_tick, heldTick=self.held_tick,
                            paidTick=self.paid_tick, hotbar=self.hotbar, fullPack=True)


class PearlStock(Arrival):
    eye_target = 12

    def fight(self, seconds):
        try:
            super().fight(seconds)
        except Exception as error:
            sample = next((r for r in reversed(self.rows) if r["event"] == "sample"), {})
            receipts = [r["loot"] for r in self.rows if r["event"] == "receipt"]
            paid = sum(r["event"] == "offer" for r in self.rows)
            if isinstance(error, GoldExhausted):
                reason = "rng_miss"
            elif self.result == "route_failed" or not paid:
                reason = "approach_unverified"
            elif paid != len(receipts):
                reason = "missing_receipt"
            elif sample.get("freeSlots") == 0:
                reason = "full_inventory"
            else:
                reason = "controller_or_verification"
            report("stock_failure", case=self.case, reason=reason, paid=paid,
                   receipts=len(receipts), pearls=sum(r.get("ender_pearl", 0) for r in receipts),
                   freeSlots=sample.get("freeSlots"), error=str(error))
            raise


def run(version, cases, gold, seconds, require_eye, cancelled):
    check(mq.INSTANCE == LAB and cases and all(c in CASES for c in cases)
          and 1 <= gold <= 32 and 15 <= seconds <= 600, "Invalid supplied trial")
    run_cases(version, cases, gold, seconds, require_eye, cancelled, Arrival)


def run_cases(version, cases, gold, seconds, require_eye, cancelled, trial_type):
    stock = trial_type is PearlStock
    check(mq.INSTANCE == LAB and cases and 15 <= seconds <= (1500 if stock else 600), "Invalid supplied trial")
    if trial_type is Packed:
        check(cases == ["bridge"] and gold == 1 and not require_eye, "Invalid full pack trial")
    if stock:
        check(3 <= gold <= 128 and all(c in CASES for c in cases) and require_eye, "Invalid pearl stock run")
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
                # This game is disposable. Collect completed incident bundles
                # after the writer exits, including on failed trial audits.
                from qa_incidents import retain
                retain(game)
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
    parser.add_argument("--gold", type=int)
    parser.add_argument("--seconds", type=int)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument("--full-pack", action="store_true", help="One unselected storage ingot on --case bridge")
    variants.add_argument("--pearl-stock", action="store_true", help="Require 12 eyes from live trades; defaults to 128 ingots, 1500 seconds per case")
    parser.add_argument("--require-eye", action="store_true")
    args = parser.parse_args()
    interrupted = False

    def cancel(signum, frame):
        global interrupted
        interrupted = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, cancel)
    cases = CASES if args.case == "all" else [args.case]
    if args.full_pack:
        run_cases(args.version, cases, 1 if args.gold is None else args.gold,
                  90 if args.seconds is None else args.seconds, args.require_eye, lambda: interrupted, Packed)
    elif args.pearl_stock:
        run_cases(args.version, cases, 128 if args.gold is None else args.gold,
                  1500 if args.seconds is None else args.seconds, True, lambda: interrupted, PearlStock)
    else:
        run(args.version, cases, 4 if args.gold is None else args.gold,
            90 if args.seconds is None else args.seconds, args.require_eye, lambda: interrupted)
