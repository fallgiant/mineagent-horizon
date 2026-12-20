import json
from pathlib import Path
import unittest
from unittest.mock import patch

import portal_barter_lab as lab


def trace(case="west", eye=False):
    d, target = lab.CASES[case]
    rows = []

    def add(z, tick, x=0, dim=lab.NETHER, merchant=None, completed=False, **inv):
        rows.append(dict(dim=dim, pos=[x+.5,112,z+.5], tick=tick, seconds=tick/20,
                         inv=inv, merchant=merchant, hp=20, dead=False, completed=completed))

    add(4,1,dim=lab.OVER)
    add(0,12,dim=lab.OVER)
    add(0,35,dim=lab.OVER)
    add(0,90)
    add(10,112,gold_nugget=11)
    for z, tick in [(10,123),(19,143),(24,157),(31,175),(39,196)]:
        add(z,tick,x=d*3,gold_nugget=2,gold_ingot=1,blaze_powder=1)
    if target:
        for tick in range(214,335,20):
            add(43,tick,x=d*3,gold_nugget=2,blaze_powder=1,merchant=2.)
        if eye:
            add(43,340,x=d*3,gold_nugget=2,ender_eye=1,ender_pearl=2,completed=True)
        else:
            add(43,340,x=d*3,gold_nugget=2,blaze_powder=1,leather=3)
    return rows


class Verification(unittest.TestCase):
    def test_two_deposit_gameplay_receipts(self):
        path = Path(__file__).resolve().parents[2] / "docs/results/dec18/resupply-v164.jsonl"
        records = [json.loads(line) for line in path.read_text().splitlines()]
        rows = [r for r in records if r["event"] == "step"]
        self.assertTrue(all(r["supplied"] and not r["creditsEligible"] for r in rows))
        dimensions = [r["dim"] for r in rows]
        changes = [(a, b) for a, b in zip(dimensions, dimensions[1:]) if a != b]
        self.assertEqual(changes, [(lab.OVER, lab.NETHER)])
        metrics = lab.verify("resupply", rows, changes)
        self.assertEqual(metrics["batches"], [10, 10])
        self.assertEqual(metrics["pickups"], {"leather": 2, "fire_charge": 1})
        self.assertFalse(metrics["eye"])
        metrics["vein"] = records[-2]["vein"]
        lab.verify_yield(metrics, metrics["vein"])
        self.assertEqual(records[-1]["scores"], [metrics])

    def test_mirrored_rolls(self):
        for case in ("west", "east"):
            for eye in (False, True):
                result = lab.verify(case, trace(case, eye), [301])
                self.assertEqual(result["eye"], eye)
                self.assertEqual(result["nuggets"], 11)
                self.assertEqual(result["pickups"], {"ender_pearl":3} if eye else {"leather":3})

    def test_no_merchant(self):
        control = trace("empty")
        self.assertEqual(lab.verify("empty",control,[1])["outcome"], "no_trader")
        control[-1]["inv"].pop("gold_ingot")
        with self.assertRaises(RuntimeError):
            lab.verify("empty", control, [1])

    def test_no_claim_for_staged_arrival(self):
        for events in ([], [1,2]):
            with self.assertRaises(RuntimeError):
                lab.verify("west",trace(),events)
        rows = trace()
        with self.assertRaises(RuntimeError):
            lab.verify("west", rows[3:], [1])

    def test_rejects_unverified_resources_and_interventions(self):
        for idx, change in [(0, dict(inv={"gold_ingot":1})), (4, dict(inv={"gold_nugget":7})),
                            (7, dict(pos=[0.5,112,24.5])), (10, dict(merchant=6)),
                            (12, dict(hp=17)), (13, dict(dead=True)), (-1, dict(completed=True)),
                            (-1, dict(inv={"gold_nugget":2,"blaze_powder":1}))]:
            rows = trace()
            rows[idx].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("west",rows,[1])

    def test_pickup_during_crafting_consumes_exactly_nine(self):
        rows = trace()
        rows[4]["inv"]["gold_nugget"] = 9
        for row in rows[5:]:
            row["inv"]["gold_nugget"] = 5
        result = lab.verify("west", rows, [1])
        self.assertEqual(result["nuggets"], 14)
        self.assertEqual(result["peakCarried"], 9)
        rows[4]["inv"]["gold_nugget"] = 15
        with self.assertRaises(RuntimeError):
            lab.verify("west", rows, [1])

    def test_exact_ore_cuts(self):
        cells = {(x,y,z):"nether_gold_ore" for x, lo, hi in ((4,5,17),(-4,6,16))
                 for y in (112,113) for z in range(lo,hi)}
        self.assertFalse(lab.audit_vein("west",cells))
        del cells[(4,112,14)]
        self.assertEqual(lab.audit_vein("west",cells), [(4,112,14)])
        cells[(4,112,14)] = "netherrack"
        with self.assertRaises(RuntimeError):
            lab.audit_vein("west",cells)

    def test_policy_has_no_routing_hints(self):
        self.assertEqual([step["goal"] for step in lab.STAGES], ["portal","eyes"])
        self.assertTrue(all(set(step) <= {"goal","count","freshWorld","allowBreak","allowPlace"}
                            for step in lab.STAGES))
        self.assertFalse(any(s.startswith(("gold_ingot","gold_nugget","ender_")) for s in lab.GEAR.values()))
        self.assertNotEqual(lab.terrain("west"),lab.terrain("east"))


def supply_trace():
    rows = trace("east")
    for row in rows:
        row["screen"] = "playing"
        row["inv"]["blaze_powder"] = 12
    for n, z in enumerate([53, 63, 73, 77, 77, 77, 67, 57, 47, 47] + [47]*6):
        inv = dict(blaze_powder=12, leather=3, gold_nugget=2)
        if n in (3, 4):
            inv.update(gold_nugget=11)
        elif 5 <= n <= 8:
            inv.update(gold_ingot=1)
        elif n == 15:
            inv.update(leather=6)
        tick = rows[-1]["tick"] + 20
        rows.append(dict(rows[-1], tick=tick, seconds=tick/20, pos=[3.5,112,z+.5],
                         merchant=2 if z==47 else None, inv=inv))
    return rows


class ResupplyTrial(unittest.TestCase):
    def test_repeat_drop_is_a_separate_receipt(self):
        rows = supply_trace()
        result = lab.verify("resupply", rows, [1])
        self.assertEqual(result["batches"], [11, 9])
        self.assertEqual(result["pickups"], {"leather":6})
        self.assertEqual(result["spent"], 2)
        self.assertEqual(result["returnTicks"], 80)
        self.assertFalse(result["eye"])
        for row in rows[17:]:
            row["inv"]["ender_pearl"] = row["inv"].pop("leather")
        result = lab.verify("resupply", rows, [1])
        self.assertEqual(result["pickups"], {"ender_pearl":6})
        self.assertFalse(result["eye"])

    def test_refuses_unfunded_repeated_spending_and_disappearing_loot(self):
        for index, updates in [(22, {"gold_nugget":8}), (24, {"leather":2}),
                               (28, {"gold_ingot":1}), (28, {"leather":6}),
                               (33, {"leather":3}), (33, {"ender_eye":1})]:
            rows = supply_trace()
            rows[index]["inv"].update(updates)
            with self.assertRaises(RuntimeError, msg=str(updates)):
                lab.verify("resupply", rows, [1])
        rows = supply_trace()
        rows[27]["merchant"] = None
        with self.assertRaises(RuntimeError):
            lab.verify("resupply", rows, [1])

    def test_requires_both_veins_and_real_nugget_yield(self):
        result = lab.verify("resupply", supply_trace(), [1])
        vein = [(4,112,6), (4,112,7), (4,112,78), (4,113,78)]
        lab.verify_yield(result, vein)
        for cuts in (vein[:-1], vein[1:], vein[:2]*2, vein[2:]*2):
            with self.assertRaises(RuntimeError):
                lab.verify_yield(result, cuts)

    def test_resupply_only_changes_supply_and_goal_count(self):
        self.assertEqual(lab.SINGLE_CASES, ("west", "east", "empty"))
        self.assertEqual(lab.stages("resupply"), [lab.STAGES[0], dict(lab.STAGES[1], count=12)])
        self.assertEqual(lab.gear("resupply"), {**lab.GEAR, "hotbar.2":"blaze_powder 12"})
        self.assertEqual(lab.stages("east"), lab.STAGES)
        self.assertEqual(lab.gear("east"), lab.GEAR)
        self.assertIn("fill 4 112 77 4 113 87 nether_gold_ore", lab.terrain("resupply"))


def chain_trace(eye=False):
    rows = trace("chain", eye)
    for i, row in enumerate(rows):
        row.update(blazes=[], kind=None, action=None)
        if i >= 4:
            row["inv"].pop("blaze_powder", None)
            if row["inv"].get("ender_eye"):
                row["inv"]["blaze_powder"] = 1
            else:
                row["inv"]["blaze_rod"] = 1
            row["tick"] += 65
            row["seconds"] += 65/20

    def leg(tick, z, blazes, **items):
        return dict(rows[3], tick=tick, seconds=tick/20, pos=[.5,112,z+.5],
                    blazes=blazes, inv=items, hp=17.5, kind="fortress", action="baritone.goto")

    rows[4:4] = [leg(104, 6, []), leg(123, 12, [(91, lab.CAGE)]),
                 leg(144, 14, [(91, (-1,112,14))]), leg(160, 14, [], blaze_rod=1)]
    return rows


class FortressChain(unittest.TestCase):
    def test_passive_combat_receipts_keep_use_and_blocking_distinct(self):
        game = dict(food=11, saturation=0, selected=1, tick=41, position=[1, 100, 1],
                    inventory=[dict(slot=40,item="minecraft:shield"),dict(slot=1,item="minecraft:cooked_beef")],
                    blocking=False, usingItem=True, combat="idle")
        bridge = dict(adapter=dict(motion="lava=false fire=true air=300", hurtTime=7, damageTaken=2.5))
        client = dict(ticks=40, player=dict(shield_cooldown=4), projectiles=[
            dict(id=i, kind="SmallFireball", position=[1+i,100,1], velocity=[-0.12345,0,0])
            for i in range(6,0,-1)])
        client["projectiles"].extend([None,dict(position=[0,1])])
        info = lab.chain_observations(game,bridge,client)
        self.assertEqual([info[k] for k in ("food","saturation","held","offhand","blocking","usingItem",
                         "shieldCooldown","hurtTime","damageTaken","onFire","gameTick","clientTick")],
                         [11,0,"cooked_beef","shield",False,True,4,7,2.5,True,41,40])
        self.assertEqual(info["projectileCount"],6)
        self.assertEqual([p["distance"] for p in info["projectiles"]],[1,2,3,4])
        self.assertEqual(info["projectiles"][0]["velocity"],[-0.123,0,0])
        self.assertEqual(info["projectileSource"],"status")
        json.dumps(info, allow_nan=False)

    def test_older_snapshot_reports_sampled_projectiles_and_no_invented_hurt(self):
        game = dict(inventory=[], position=[1,2,3], entities=[
            dict(id=1,type="minecraft:small_fireball",pos=[4,2,7]),
            dict(id=2,type="minecraft:blaze",pos=[1,2,3])])
        info = lab.chain_observations(game, dict(adapter=dict(motion={})), dict(player="legacy"))
        self.assertEqual(info["projectileSource"],"entities")
        self.assertEqual(info["projectileCount"],1)
        self.assertEqual(info["projectiles"][0]["distance"],5)
        self.assertIsNone(info["projectiles"][0]["velocity"])
        for k in ("onFire","hurtTime","damageTaken","blocking","food"):
            self.assertIsNone(info[k])
        self.assertFalse(lab.chain_observations(game,dict(adapter=dict(motion="fire=false")), {})["onFire"])
        rows = chain_trace()
        original = lab.verify("chain",rows,[1])
        for row in rows:
            row.update(info)
        self.assertEqual(lab.verify("chain",rows,[1]),original)

    def test_new_course_has_no_supplied_ingredient_or_waypoint(self):
        self.assertNotIn("chain", lab.SINGLE_CASES)
        self.assertEqual(lab.stages("chain"), lab.STAGES)
        self.assertEqual(lab.gear("chain"), {k:v for k,v in lab.GEAR.items() if k != "hotbar.2"})
        commands = lab.terrain("chain")
        cages = [line for line in commands if "spawner{" in line]
        self.assertEqual(len(cages), 1)
        self.assertIn('id:"minecraft:blaze"', cages[0])
        self.assertFalse(any("summon" in line for line in commands))

    def test_real_rod_can_be_carried_or_consumed(self):
        for eye in (False, True):
            result = lab.verify("chain", chain_trace(eye), [1])
            self.assertEqual((result["rods"], result["powder"], result["eye"]), (1, 2*int(eye), eye))
            self.assertLess(result["spawned"], result["rodPickup"])
            self.assertLess(result["rodPickup"], result["crafted"])
            self.assertEqual(result["minimumHealth"], 17.5)

    def test_reject_unearned_trade_or_unsafe_hunt(self):
        for i, change in [(0, dict(inv={"blaze_powder":1})),
                          (5, dict(blazes=[(91, (0,112,3))])),
                          (5, dict(inv={"gold_nugget":9})),
                          (6, dict(hp=7)), (6, dict(inv={"ender_eye":1})),
                          (-1, dict(inv={"blaze_rod":2, "gold_nugget":2, "leather":3})),
                          (-1, dict(inv={"blaze_powder":1, "gold_nugget":2, "leather":3}))]:
            rows = chain_trace()
            rows[i].update(change)
            with self.subTest(i=i, change=change), self.assertRaises(RuntimeError):
                lab.verify("chain", rows, [1])

    def test_reject_missing_handoff_evidence(self):
        for field, replacement in (("kind", None), ("blazes", []), ("inv", {})):
            rows = chain_trace()
            for row in rows[4:8]:
                row[field] = replacement
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                lab.verify("chain", rows, [1])


def withdrawal_trace(eye=False):
    rows = chain_trace(eye)[:8]

    def add(x, z, merchant=None, completed=False, **items):
        tick = rows[-1]["tick"] + 20
        rows.append(dict(rows[-1], pos=[x+.5,112,z+.5], tick=tick, seconds=tick/20,
                         inv=items, merchant=merchant, completed=completed))

    for x,z in [(4,23), (4,27), (-1,31)]:
        add(x,z,blaze_rod=1)
    add(-3,37,blaze_rod=1,gold_nugget=11)
    for z in [37,46,56,66]:
        add(-3,z,blaze_rod=1,gold_nugget=2,gold_ingot=1)
    for _ in range(5):
        add(3,73,merchant=1,blaze_rod=1,gold_nugget=2)
    if eye:
        add(3,73,merchant=1,blaze_powder=1,gold_nugget=2,ender_eye=1,ender_pearl=2,completed=True)
    else:
        add(3,73,merchant=1,blaze_rod=1,gold_nugget=2,leather=3)
    return rows


class Withdrawal(unittest.TestCase):
    def test_separated_vein_without_new_supplies_or_waypoints(self):
        self.assertEqual(lab.gear("withdrawal"), lab.gear("chain"))
        self.assertEqual(lab.stages("withdrawal"), lab.STAGES)
        self.assertNotIn("withdrawal", lab.SINGLE_CASES)
        self.assertEqual(lab.veins("chain"), [(-4,5,16),(4,6,15)])
        self.assertNotIn("fill 1 112 31 6 117 32 basalt", lab.terrain("chain"))
        lines = lab.terrain("withdrawal")
        self.assertIn("fill 1 112 31 6 117 32 basalt", lines)
        self.assertEqual([l for l in lines if "spawner{" in l],
                         [l for l in lab.terrain("chain") if "spawner{" in l])
        self.assertFalse(any("summon" in line for line in lines))
        cells = {(x,y,z):"nether_gold_ore" for x,low,high in lab.veins("withdrawal")
                 for z in range(low,high+1) for y in (112,113)}
        self.assertTrue(all(z-lab.CAGE[2] > 16 and lab.CASES["withdrawal"][1]-z > 24
                            for _,_,z in cells))
        self.assertEqual(lab.audit_vein("withdrawal",cells),[])
        del cells[-4,112,36], cells[-4,113,36]
        cuts = lab.audit_vein("withdrawal",cells)
        self.assertEqual(len(cuts),2)
        lab.verify_yield(dict(nuggets=11),cuts)
        with self.assertRaises(RuntimeError):
            lab.verify_yield(dict(nuggets=13),cuts)

    def test_ordered_fixture_fills_leave_all_ore_cells_intact(self):
        # Reconstruct the actual server fill order, including decorations
        # placed AFTER ore. Defining expected ore alone cannot catch this.
        for case in lab.CASES:
            cells = {}
            for line in lab.terrain(case):
                fields = line.split()
                if fields[0] != "fill":
                    continue
                x,y,z,u,v,t = map(int,fields[1:7])
                block = fields[7]
                for i in range(min(x,u),max(x,u)+1):
                    for j in range(min(y,v),max(y,v)+1):
                        for k in range(min(z,t),max(z,t)+1):
                            inside = i not in (x,u) and j not in (y,v) and k not in (z,t)
                            cells[i,j,k] = "air" if inside and fields[8:] == ["hollow"] else block
            with self.subTest(case=case):
                self.assertEqual(lab.audit_vein(case,cells), [])
                if case == "withdrawal":
                    self.assertEqual(cells[-4,112,39], "nether_gold_ore")
                    self.assertEqual(cells[-4,113,50], "chiseled_polished_blackstone")
                    cells[-4,112,39] = "chiseled_polished_blackstone"
                    with self.assertRaisesRegex(RuntimeError, "Unexpected vein edits"):
                        lab.audit_vein(case,cells)

    def test_both_real_receipt_variants(self):
        for eye in (False,True):
            result = lab.verify("withdrawal",withdrawal_trace(eye),[1])
            self.assertLess(result["rodPickup"],result["withdrawal"])
            self.assertLess(result["withdrawal"],result["firstNugget"])
            self.assertLess(result["firstNugget"],result["crafted"])
            self.assertEqual((result["eye"],result["rods"],result["spent"]),(eye,1,1))

    def test_no_early_mining_no_skipped_witness_and_no_fake_trade(self):
        for i, change in [(8,dict(inv={"gold_nugget":9,"blaze_rod":1})),
                          (10,dict(pos=[3.5,112,31.5])),
                          (10,dict(pos=[-.5,112,30.5])),
                          (11,dict(pos=[-.5,112,33.5])),
                          (11,dict(inv={"blaze_rod":1,"gold_nugget":8})),
                          (16,dict(merchant=None)), (-1,dict(inv={"blaze_rod":1}))]:
            rows = withdrawal_trace()
            rows[i].update(change)
            with self.subTest(i=i,change=change), self.assertRaises(RuntimeError):
                lab.verify("withdrawal",rows,[1])
        with self.assertRaises(RuntimeError):
            lab.verify("withdrawal",chain_trace(),[1])
        with self.assertRaises(RuntimeError):
            lab.verify("chain",withdrawal_trace(),[1])


def ranged_rows(recover=False):
    rows = withdrawal_trace()
    for i,r in enumerate(rows):
        r["inv"].update(bow=1, arrow=lab.ARROWS-int(i >= 6)+int(recover and i >= 8))
        r.update(screen="playing", held="bow" if i in (5,6) else "iron_sword", usingItem=i == 5,
                 blazeHP=[(identity, 20 if i == 5 else 12) for identity,_ in r["blazes"]])
    return rows


class RangedWithdrawal(unittest.TestCase):
    def test_kit_is_default_off_and_withdrawal_only(self):
        self.assertFalse(lab.Passage.ranged)
        self.assertTrue(lab.RangedPassage.ranged)
        self.assertEqual(lab.gear("withdrawal"),lab.gear("chain"))
        self.assertEqual(lab.gear("withdrawal", True),
                         {**lab.gear("chain"),"hotbar.2":"bow","hotbar.5":"arrow 16"})
        for case in set(lab.CASES)-{"withdrawal"}:
            with self.assertRaises(RuntimeError):
                lab.gear(case, True)

    def test_shot_and_recovery_require_independent_receipts(self):
        for recover in (True,False):
            rows = ranged_rows(recover)
            bow = lab.BowEvidence()
            for r in rows:
                bow.observe(r)
            result = lab.verify("withdrawal",rows,[1])
            evidence = bow.verify(["CourseQA2 has 1 [bow]"], 15+int(recover), result["rodPickup"])
            self.assertEqual(evidence["bowUses"],1)
            self.assertEqual(evidence["huntSpend"],1)
            self.assertEqual(evidence["observedDraws"],1)
            self.assertEqual(evidence["correlatedHealthLosses"],1)
            self.assertEqual(evidence["recoveredArrows"],int(recover))
            self.assertNotIn("kills",evidence)
            self.assertEqual(result["rods"],1)
            self.assertEqual(result["spent"],1)
            with self.assertRaises(RuntimeError):
                lab.verify("withdrawal",rows,[])

    def test_no_rod_only_credit_no_implied_damage(self):
        for error in ("no_spend", "no_blaze", "other_item", "cursor", "missing_server",
                      "score_mismatch", "ammo_mismatch", "late", "gap", "no_health"):
            rows = ranged_rows()
            if error == "no_spend":
                for r in rows:
                    r["inv"]["arrow"] = 16
            if error == "no_blaze":
                rows[5]["blazes"] = []
            if error == "other_item":
                rows[5]["held"] = "iron_sword"
            if error == "cursor":
                rows[6]["screen"] = "inventory"
            if error == "late":
                rows[6]["inv"]["blaze_rod"] = 1
            if error == "gap":
                rows[5]["tick"] -= 20
            if error == "no_health":
                rows[6]["blazeHP"] = []
            bow = lab.BowEvidence()
            for r in rows:
                bow.observe(r)
            score = [] if error == "missing_server" else ["CourseQA2 has %d [bow]" % (2 if error == "score_mismatch" else 1)]
            if error == "no_health":
                self.assertEqual(bow.verify(score,15,8.)["correlatedHealthLosses"],0)
                continue
            with self.subTest(error=error), self.assertRaises(RuntimeError):
                bow.verify(score, 16 if error == "ammo_mismatch" else 15, 8.)


class FastForward(unittest.TestCase):
    @staticmethod
    def fast(rows):
        return [dict(r, speed=dict(rate=100, multiplier=5), seconds=r["tick"]/100,
                     hostTick=r["tick"]+2, gameTick=r["tick"]) for r in rows]

    def test_native_and_host_receipt_clocks(self):
        for case, rows in [("west", trace()), ("resupply", supply_trace()),
                           ("withdrawal", withdrawal_trace())]:
            with self.subTest(case=case):
                normal = lab.verify(case, rows, [1])
                self.assertNotIn("speed", normal)
                score = lab.verify(case, self.fast(rows), [1])
                ticks = rows[-1]["tick"] - rows[0]["tick"]
                self.assertEqual(score["gameTicks"], ticks)
                self.assertEqual(score["gameSeconds"], ticks/20)
                self.assertEqual(score["effectiveTPS"], 100)
                self.assertLessEqual(score["maxSampleGapTicks"], 28)
                self.assertEqual(score["pickups"], normal["pickups"])

    def test_game_deadline_is_terminal_even_before_wall_budget(self):
        rows = self.fast(trace())
        rows[-1]["phase"] = "timeout"
        with patch.object(lab, "report") as report, self.assertRaisesRegex(RuntimeError, "Native campaign timeout"):
            lab.check_deadline("west", rows, 17)
        self.assertEqual(report.call_args.args[0], "campaign_timeout")
        self.assertEqual(report.call_args.kwargs["effectiveTPS"], 100)
        self.assertEqual(report.call_args.kwargs["budgetSeconds"], 17)
        self.assertLess(report.call_args.kwargs["wallSeconds"], 17)

    def test_rejects_clock_gaps_or_inconsistent_speed(self):
        for change in [dict(speed=None), dict(speed=dict(rate=60, multiplier=3)),
                       dict(gameTick=None), dict(hostTick=126), dict(tick=124, gameTick=124)]:
            rows = self.fast(trace())
            rows[4].update(change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                lab.verify("west", rows, [1])

    def test_speed_confirmation_precedes_input_cursors(self):
        trial = object.__new__(lab.Passage)
        trial.cancelled = lambda: False
        trial.proc, trial.case = object(), "west"
        calls = []
        def ctl(name):
            calls.append(name)
            if name == "input-log":
                raise RuntimeError("stop before handoff")
            return {"last":0}
        def speed(native):
            self.assertIs(native, lab.mq.call)
            calls.append("speed")
            return dict(rate=100, multiplier=5)
        with patch.object(lab, "owns_control", return_value=True), patch.object(lab, "report"), \
                patch.object(trial, "guard"), patch.object(lab.mq, "ctl", side_effect=ctl), \
                patch("qa_speed.accelerate", side_effect=speed):
            with self.assertRaisesRegex(RuntimeError, "stop before handoff"):
                trial.fight(15)
        self.assertEqual(calls, ["speed", "events", "input-log"])

    def test_audit_failure_propagates_before_campaign(self):
        trial = object.__new__(lab.Passage)
        trial.cancelled = lambda: False
        trial.proc, trial.case = object(), "west"
        with patch.object(lab, "owns_control", return_value=True), patch.object(lab, "report"), \
                patch.object(trial, "guard"), patch.object(lab.mq, "ctl", return_value={"last":0}), \
                patch.object(lab.mq, "call", return_value={}) as native, \
                patch("qa_speed.accelerate", return_value=dict(rate=100, multiplier=5)), \
                patch.object(lab, "audit", side_effect=RuntimeError("Unexpected input")):
            with self.assertRaisesRegex(RuntimeError, "Unexpected input"):
                trial.fight(15)
        native.assert_called_once_with("mineagent.bridge_status")


if __name__ == "__main__":
    unittest.main()
