import unittest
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
