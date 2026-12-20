import unittest
from collections import Counter
from unittest.mock import patch, Mock
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

import bastion_checkpoint_lab as lab


def trace(eye=False):
    loot = {"ender_pearl": 3} if eye else {"quartz": 6}
    return [dict(event="start", case="housing", kit={"gold_ingot": 1}),
            dict(event="offer", seconds=5, spent=1),
            dict(event="sample", health=20, inventory={"ender_eye": 1, "ender_pearl": 2}
                 if eye else {"quartz": 6, "blaze_powder": 1}),
            dict(event="receipt", delayTicks=122, loot=loot),
            dict(event="result", case="housing", receipts=[loot], spent=1, seconds=12,
                 completed=eye, outcome="eye" if eye else "rng_miss",
                 crossedFirst=True, crossing=[[-2, 112, -3]])]


def stock_trace(rolls, gold=128):
    rows = [dict(event="start", case="bridge", kit={"gold_ingot":gold,"blaze_powder":12})]
    loot = Counter()
    for paid,reward in enumerate(rolls,1):
        rows.append(dict(event="offer",spent=paid,seconds=paid*8))
        rows.append(dict(event="receipt",delayTicks=130,loot=reward))
        loot.update(reward)
    eyes = 12 if loot["ender_pearl"] >= 12 else 0
    loot.update(ender_eye=eyes,blaze_powder=12-eyes,gold_ingot=gold-len(rolls))
    loot["ender_pearl"] -= eyes
    rows.append(dict(event="sample",health=20,inventory=loot))
    rows.append(dict(event="result",case="bridge",spent=len(rolls),receipts=rolls,
                     completed=bool(eyes),outcome="eye" if eyes else "rng_miss",
                     seconds=len(rolls)*8+10,crossedFirst=True,crossing=[[-1,113,4]]))
    return rows


class PackedTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch("nether_field.INSTANCE", lab.LAB))
        self.enterContext(patch.object(lab,"report"))
        self.trial = lab.Packed("test","bridge",1,None,lambda:False)

    def frame(self, tick, ingot, selected=0):
        slots = {i: ("stone",64) for i in range(36)}
        slots.update({0:("iron_sword",1), 1:("cooked_beef",12), 2:("blaze_powder",1)})
        if ingot is not None:
            slots[ingot] = ("gold_ingot",1)
        else:
            del slots[8]
        return dict(tick=tick, selected=selected, inventory=[
            dict(slot=i,item="minecraft:"+item,count=count) for i,(item,count) in slots.items()])

    def test_full_kit_only_one_ingot_outside_hotbar(self):
        kit = self.trial.kit()
        self.assertEqual(kit["inventory.26"],"gold_ingot")
        self.assertEqual(sum(k.startswith(("hotbar.", "inventory.")) for k in kit),36)
        self.assertEqual(Counter(kit.values())["stone 64"],32)
        self.assertEqual(sum(i.startswith("gold_ingot") for i in kit.values()),1)

    def test_selected_before_payment_then_server_checks(self):
        for frame in [(100,35),(150,8),(152,8,8),(155,None,8)]:
            self.trial.observe_pack(self.frame(*frame))
        self.trial.metrics = dict(spent=1,pickups={"quartz":6},eye=False)
        with patch.object(lab.Arrival,"fight"), patch.object(self.trial,"command") as server:
            self.trial.fight(90)
            server.assert_any_call("execute if items entity @s container.* stone",lab.NETHER,"Test passed. Count: 2048")
            server.assert_any_call("execute if items entity @s inventory.26 stone",lab.NETHER,"Test passed. Count: 64")
            server.assert_any_call("execute if items entity @s hotbar.8 quartz",lab.NETHER,"Test passed. Count: 6")
        self.assertEqual(self.trial.metrics["heldTick"],152)
        self.assertEqual(self.trial.metrics["paidTick"],155)

    def test_unverified_movement_or_payment(self):
        for frames in [[(100,8)],[(100,35),(105,None,8)],[(100,35),(105,8),(106,None,8)],
                       [(100,35),(105,8,8),(106,35)],[(100,35),(105,8,8),(105,None,8)],
                       [(100,35),(105,8,8),(106,None,7)],[(100,35),(105,8,8),(106,7,7)]]:
            trial = lab.Packed("test","bridge",1,None,lambda:False)
            with self.subTest(frames=frames), self.assertRaises(RuntimeError):
                for frame in frames:
                    trial.observe_pack(self.frame(*frame))

    def test_missing_filler_or_extra_payment(self):
        for change in [dict(item="minecraft:gold_ingot",count=1),dict(count=63),dict(item="minecraft:air")]:
            frame = self.frame(100,35)
            frame["inventory"][12].update(change)
            with self.assertRaises(RuntimeError):
                self.trial.observe_pack(frame)

    def test_preflight_requires_isolated_single_offer(self):
        with patch.object(lab.mq,"INSTANCE",lab.LAB), patch.object(lab.course,"private_display") as display:
            for cases,gold,strict in [(["stable"],1,False),(["bridge"],2,False),(["bridge"],1,True)]:
                with self.assertRaises(RuntimeError):
                    lab.run_cases("test",cases,gold,90,strict,lambda:False,lab.Packed)
            display.assert_not_called()


class StockTests(unittest.TestCase):
    def test_rolls_across_stacks_and_excess_pearls(self):
        rows=stock_trace([{"gravel":8}]*64+[{"ender_pearl":n} for n in (3,4,4,3)])
        metrics=lab.score("bridge",128,1500,rows,12)
        self.assertEqual((metrics["spent"],metrics["crafted"],metrics["pickups"]["ender_pearl"]),(68,12,14))

    def test_missing_unearned_or_wasted_rolls(self):
        for sizes in [(3,4,4),(4,4,5),(4,4,3,1),(4,4,4,2)]:
            rolls=[{"ender_pearl":n} for n in sizes]
            with self.assertRaises(RuntimeError):
                lab.score("bridge",len(rolls),1500,stock_trace(rolls,len(rolls)),12)

    def test_wrong_powder_supplied_loot_or_unconfirmed_eyes(self):
        for key in ["blaze_powder","ender_pearl","ender_eye","gold_ingot"]:
            for index,name in [(0,"kit"),(-2,"inventory")]:
                rows=stock_trace([{"ender_pearl":4}]*3)
                rows[index][name][key]=1
                with self.assertRaises(RuntimeError):
                    lab.score("bridge",128,1500,rows,12)

    def test_server_craft_proof(self):
        rolls=[{"ender_pearl":4}]*3
        with patch("nether_field.INSTANCE", lab.LAB), patch("bastion_variants.BastionVariant.fight"), \
                patch.object(lab,"report") as log:
            trial=lab.PearlStock("test","bridge",128,None,lambda:False)
            self.assertEqual(trial.kit()["hotbar.2"],"blaze_powder 12")
            self.assertEqual([trial.kit()[k] for k in ("hotbar.3","hotbar.4")],["gold_ingot 64"]*2)
            trial.rows=stock_trace(rolls)
            trial.stats={"eyes":"eyeproof"}
            with patch.object(trial,"command") as command:
                trial.fight(1500)
                command.assert_called_with("execute if score @s eyeproof matches 12",lab.NETHER,"Test passed")
                log.assert_called_once_with("verified_eyes",case="bridge",crafted=12,pearls=12,goldSpent=3)

    def test_exhausted_gold_is_distinct_from_unfinished_controller(self):
        rolls=[{"ender_pearl":3}]*3
        with self.assertRaises(lab.GoldExhausted):
            lab.score("bridge",3,1500,stock_trace(rolls,3),12)
        with self.assertRaises(RuntimeError) as ctx:
            lab.score("bridge",128,1500,stock_trace(rolls),12)
        self.assertNotIsInstance(ctx.exception,lab.GoldExhausted)
        with patch("nether_field.INSTANCE", lab.LAB), patch.object(lab,"report") as log:
            for error,reason in [(lab.GoldExhausted(),"rng_miss"),(RuntimeError(),"full_inventory")]:
                trial=lab.PearlStock("test","bridge",3,None,lambda:False)
                trial.rows=stock_trace(rolls,3)
                trial.rows[-2]["freeSlots"]=0
                with patch.object(lab.Arrival,"fight",side_effect=error), self.assertRaises(RuntimeError):
                    trial.fight(1500)
                self.assertEqual(log.call_args.kwargs["reason"],reason)
                self.assertEqual(log.call_args.kwargs["pearls"],9)

    def test_bounds_before_launch(self):
        with patch.object(lab.mq,"INSTANCE",lab.LAB), patch.object(lab.course,"private_display") as display:
            for gold,seconds,strict,trial in [(129,600,True,lab.PearlStock),(128,1501,True,lab.PearlStock),
                                               (3,120,False,lab.PearlStock),(4,601,True,lab.Arrival)]:
                with self.assertRaises(RuntimeError):
                    lab.run_cases("test",["bridge"],gold,seconds,strict,lambda:False,trial)
            display.assert_not_called()


class CheckpointTests(unittest.TestCase):
    def test_rolls_and_eyes(self):
        for eye in (True, False):
            metrics = lab.score("housing", 1, 20, trace(eye))
            self.assertEqual(metrics["eye"], eye)
            self.assertEqual(metrics["firstOfferSeconds"], 5)

    def test_damage_or_no_detour(self):
        for i, fields in [(2, dict(health=18)), (-1, dict(crossedFirst=False)),
                          (-1, dict(crossing=[])), (-1, dict(crossing=[[0, 112, 2]])),
                          (-1, dict(seconds=22))]:
            rows = trace()
            rows[i].update(fields)
            with self.assertRaises(RuntimeError):
                lab.score("housing", 1, 20, rows)

    def test_receipts(self):
        for i, fields in [(1, dict(spent=2)), (2, dict(inventory={"blaze_powder":1})),
                          (3, dict(loot={"dirt": 5})), (3, dict(delayTicks=2)),
                          (-1, dict(receipts=[])), (-1, dict(completed=True))]:
            rows = trace()
            rows[i].update(fields)
            with self.assertRaises(RuntimeError):
                lab.score("housing", 1, 20, rows)

    def test_unsuccessful_early_stop(self):
        rows = trace()
        rows[0]["kit"]["gold_ingot"] = 2
        rows[2]["inventory"]["gold_ingot"] = 1
        with self.assertRaises(RuntimeError):
            lab.score("housing", 2, 20, rows)

    def test_synthetic_arrival(self):
        for case in lab.CASES:
            with patch("nether_field.INSTANCE", lab.LAB), patch.object(lab, "emit") as out:
                trial = lab.Arrival("test", case, 4, None, lambda:False)
                self.assertEqual(trial.terrain()[-2:], list(lab.PORTAL))
                trial.record("start", case=case)
                out.assert_called_once_with("start", case=case, supplied=True, creditsEligible=False)

    def test_no_mutation_without_owned_client(self):
        with patch("nether_field.INSTANCE", lab.LAB), patch.object(lab, "owns_control", return_value=False):
            trial = lab.Arrival("test", "stable", 4, None, lambda:False)
            with self.assertRaises(RuntimeError):
                trial.run(20)


class DisposableIncidents(unittest.TestCase):
    def setUp(self):
        self.cache = Path(self.enterContext(TemporaryDirectory())).resolve()
        (self.cache/"horizon-resources.json").touch()
        self.proc = SimpleNamespace(returncode=None)
        self.trial = Mock()
        self.trial.metrics = dict(eye=False)
        self.enterContext(patch.multiple(lab.course, CACHE=self.cache, RESOURCES=self.cache,
                                       private_display=Mock(), build=Mock(), copy_world=Mock(),
                                       launch=Mock(return_value=self.proc), wait_course=Mock()))
        self.enterContext(patch.object(lab.mq, "INSTANCE", lab.LAB))
        self.enterContext(patch.multiple(lab, guard=Mock(), report=Mock(),
                                       shutdown=Mock(side_effect=self.stop)))
        self.dest = self.cache / "saved"
        self.enterContext(patch.dict("os.environ", MINEAGENT_QA_INCIDENTS=str(self.dest)))

    def stop(self, proc, name):
        self.assertEqual(name, lab.LAB)
        self.game = lab.course.launch.call_args.args[0]
        incident = self.game / "mineagent" / "incidents" / "interruption"
        incident.mkdir(parents=True)
        (incident/"incident.json").write_text('{"shutdown":true}')
        proc.returncode = 0

    def assert_retained(self):
        self.assertFalse(self.game.exists())
        files = list(self.dest.glob("qa-*/interruption/incident.json"))
        self.assertEqual([f.read_text() for f in files], ['{"shutdown":true}'])

    def run_trial(self):
        lab.run_cases("test", ["withdrawal"], 0, 90, False, lambda: False,
                      Mock(return_value=self.trial))

    def test_saved_before_temp_cleanup(self):
        self.run_trial()
        self.assert_retained()

    def test_failed_audit_retains_but_still_fails(self):
        self.trial.run.side_effect = RuntimeError("Rejected input")
        with self.assertRaisesRegex(RuntimeError, "Rejected input"):
            self.run_trial()
        self.assert_retained()
        self.assertNotIn("verdict", [a.args[0] for a in lab.report.call_args_list])


if __name__ == "__main__":
    unittest.main()
