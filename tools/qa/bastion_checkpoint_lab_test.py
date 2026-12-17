import unittest
from collections import Counter
from unittest.mock import patch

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


if __name__ == "__main__":
    unittest.main()
