import unittest
from unittest.mock import patch

import mixed_pearl_lab as lab


def trace(pearl=1):
    rows = []
    for tick in range(0, 481, 10):
        enemy = 60 <= tick < 210
        inv = {}
        if tick >= 140:
            inv["ender_pearl"] = 3
        if tick >= 220:
            inv["ender_pearl"] += pearl
        if tick >= 350:
            inv["leather"] = 4
        if tick >= 480:
            inv["ender_pearl"] += 2
        rows.append(dict(tick=tick, pos=[0,112,-max(0,8-abs(tick-180)//5)], hp=20,
                         gold=3-sum(tick>=p for p in (10,230,360)), loot=inv,
                         merchant="piglin", merchantHP=16, merchantGap=3,
                         enemy="e1" if enemy else None, gap=14 if tick<160 else 2,
                         enemyHP=(40 if tick<180 else 25) if enemy else None))
    return rows


def score(rows, kills=1, ground=0, require=False):
    proof=lab.Evidence(rows[0])
    for row in rows[1:]:
        proof.add(row)
    return proof.score(kills, ground, require)


class MixedTests(unittest.TestCase):
    def test_separate_sources(self):
        got=score(trace(), require=True)
        self.assertEqual((got["huntedPearls"],got["tradedPearls"]),(1,5))
        self.assertEqual(got["trades"],[{"ender_pearl":3},{"leather":4},{"ender_pearl":2}])

    def test_immediate_repayment_preserves_timing_and_attribution(self):
        rows=trace()
        rows[35]["gold"]=0  # reward and next debit observed together
        got=score(rows)
        self.assertEqual(got["appraisalTicks"], [130,120,130])
        self.assertEqual(got["receiptToHitTicks"], 40)
        self.assertEqual(got["pickupToTradeTicks"], 10)
        self.assertIsNone(score(trace(0))["pickupToTradeTicks"])

    def test_rng_miss_is_not_a_pickup(self):
        self.assertEqual(score(trace(0))["hunt"],"rng_miss")
        with self.assertRaisesRegex(RuntimeError,"RNG miss"):
            score(trace(0), require=True)

    def test_missing_proof(self):
        for kwargs in [dict(kills=0),dict(ground=None),dict(ground=1)]:
            with self.subTest(kwargs=kwargs), self.assertRaises(RuntimeError):
                score(trace(0), **kwargs)
        with self.assertRaises(RuntimeError):
            score(trace()[:-1])

    def test_bad_handoff_identity_and_trade_order(self):
        for index, changes in [(0,dict(loot={"ender_pearl":1})),(0,dict(enemy="e1")),
                               (1,dict(merchantGap=7)),(2,dict(merchant="other")),
                               (6,dict(gap=11)),(7,dict(enemy="other")),(8,dict(enemyHP=20)),
                               (11,dict(gold=1)),(18,dict(pos=[0,112,0])),(21,dict(merchantHP=15)),(22,dict(hp=0)),
                               (23,dict(enemy="e1",enemyHP=20)),(27,dict(tick=340)),
                               (48,dict(loot={"leather":4,"ender_pearl":5}))]:
            rows=trace()
            rows[index].update(changes)
            with self.subTest(index=index), self.assertRaises(RuntimeError):
                score(rows)

    def test_impossible_hunt_reward_or_unwitnessed_combat(self):
        with self.assertRaises(RuntimeError):
            score(trace(2))
        rows=trace()
        for row in rows:
            if row["enemy"]:
                row["enemyHP"]=40
        with self.assertRaises(RuntimeError):
            score(rows)

    def test_wrong_instance_refused(self):
        with patch("nether_field.INSTANCE","production"), self.assertRaises(RuntimeError):
            lab.Mixed("epoch","mixed",3,None,lambda:False)


if __name__ == "__main__":
    unittest.main()
