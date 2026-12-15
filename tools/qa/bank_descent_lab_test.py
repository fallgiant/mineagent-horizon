"""Offline bank course replay and fail-closed checks."""
import copy
import unittest
from unittest.mock import Mock

import bank_descent_lab as lab


def sample(i):
    point = [-300-i, 170-i, -1335]
    return dict(event="bank", elapsed=5+i, player=point, health=20, air=300,
                hazard=False, onGround=True, inWater=False, vehicleObserved=True,
                vehicleId=None, vehicle=None, vehicleYaw=None,
                stronghold=dict(ocean=dict(cuts=i, surface=170,
                                          entrance=[-300, 170, -1335], pending=point)))


def example(course=lab.Bank):
    target = [-336, -1376]
    solution = dict(target=target, readings=2, uncertainty=.1)
    rows = [dict(event="trial", version="unit", seed=str(lab.SEED), reach=True, seconds=150,
                 kit=course.kit, maxError=0, **course.header),
            dict(event="basin", origin=list(lab.START), fills=course.fills, checked=course.checks)]
    for i, x in enumerate([lab.START[0], -288.5], 1):
        for j in range(2):
            rows.append(dict(event="eye", id=i, elapsed=2*i+j-1,
                             player=[x, 170, lab.START[2]], pos=[x, 172, -1335-j]))
    rows += [dict(event="survey", elapsed=5, stronghold=solution),
             dict(event="frozen", elapsed=5, movingIds=[1, 2], origin=list(lab.START), **solution)]
    steps = [sample(i) for i in range(1, 7 if course.seam else 4)]
    end = steps[-1]["player"]
    rows += steps + [dict(event="stopped", trace={"input-log": 6, "events": 9},
                          player=end, remaining=lab.eye.remaining(end, target))]
    rows += [dict(event="tread_check", player=end, command=s, chat=["Test passed"])
             for s in lab.confirmations([r["player"] for r in steps], course.seam)]
    return rows + [dict(event="reference", command=lab.eye.locate_command(lab.START),
                        chat=["The nearest minecraft:stronghold is at [-336, ~, -1376] (41 blocks away)"]),
                   dict(event="score", reference=target, provisional=True, errorBlocks=0, **solution),
                   dict(event="shutdown", exitCode=0), dict(event="passed", errorBlocks=0)]


class BankTests(unittest.TestCase):
    def test_success_and_no_coordinates_in_policy(self):
        result = lab.audit_result(example())
        self.assertEqual(len(result["treads"]), 3)
        self.assertFalse(result["creditsEligible"])
        self.assertEqual(lab.Bank.policy, dict(goal="dragon", sightLimitedStronghold=True,
                                              freshWorld=True, allowBreak=True, allowPlace=False))

    def test_incomplete_or_forged_trace(self):
        for index, field, value in [
                (0, "creditsEligible", True), (1, "fills", []), (3, "pos", [-336.5, 172, -1335]),
                (-12, "onGround", False), (-11, "inWater", True), (-10, "hazard", True),
                (-11, "player", [-310, 168, -1335]), (-9, "player", [-300, 170, -1335]),
                (-8, "command", "execute if block ~ ~ ~ air"), (-6, "chat", ["Test failed"]),
                (-2, "exitCode", 1)]:
            with self.subTest(index=index, field=field), self.assertRaises(RuntimeError):
                rows = copy.deepcopy(example())
                rows[index][field] = value
                lab.audit_result(rows)

    def test_pending_targets_can_lead_arrivals_but_never_replace_them(self):
        trace = lab.Descent()
        for i in range(1, 4):
            row = sample(i)
            row["player"] = sample(i-1)["player"]
            self.assertFalse(trace.observe(row))
        self.assertEqual(len(trace.treads), 2)
        final = dict(sample(3), elapsed=9)
        final["stronghold"]["ocean"]["pending"] = None
        self.assertTrue(trace.observe(final))

    def test_disconnected_steps_or_rewinds_fail(self):
        for mode in ("jump", "rewind"):
            trace = lab.Descent()
            trace.observe(sample(1))
            row = sample(2)
            if mode == "jump":
                row["player"][0] -= 2
            else:
                row["stronghold"]["ocean"]["cuts"] = 0
            with self.assertRaises(RuntimeError):
                trace.observe(row)

    def test_seam_has_ocean_policy_and_crosses_the_cap(self):
        rows = example(lab.Seam)
        score = lab.audit_result(rows, require_seam=True)
        self.assertEqual(score["campaign"], lab.ocean.Ocean.policy)
        self.assertEqual(rows[0]["kit"], lab.ocean.Ocean.kit)
        self.assertFalse(score["creditsEligible"])
        self.assertEqual([p[1] for p in score["treads"]], [169, 168, 167, 166, 165, 164])
        self.assertEqual([r["command"].split()[-1] for r in rows if r["event"] == "tread_check"],
                         ["dirt"]*3 + ["stone"]*3 + ["air"])
        self.assertIn("fill -400 166 -1396 -273 167 -1300 dirt", rows[1]["fills"])
        self.assertIn("fill -400 164 -1396 -273 165 -1300 stone", rows[1]["fills"])
        self.assertEqual(lab.audit_result(rows), score)
        with self.assertRaises(RuntimeError):
            lab.audit_result(example(), require_seam=True)

    def test_seam_rejects_underfoot_drop_even_with_pending_and_receipts(self):
        for cut in range(1, 7):
            with self.subTest(cut=cut), self.assertRaises(RuntimeError):
                trace = lab.Descent(seam=True)
                for i in range(1, cut):
                    trace.observe(sample(i))
                dropped = sample(cut)
                dropped["player"][0] += 1  # same X/Z as previous landing
                self.assertEqual(dropped["stronghold"]["ocean"]["pending"], dropped["player"])
                trace.observe(dropped)

    def test_seam_requires_all_six_dry_landings_and_material_receipts(self):
        for i in range(6):
            for fault in ["water", "air", "missing", "rejected", "wrong_support", "no_dispatch"]:
                with self.subTest(i=i, fault=fault), self.assertRaises(RuntimeError):
                    rows = example(lab.Seam)
                    landing = [r for r in rows if r["event"] == "bank"][i]
                    receipt = [r for r in rows if r["event"] == "tread_check"][i]
                    if fault == "water":
                        landing["inWater"] = True
                    elif fault == "air":
                        landing["onGround"] = False
                    elif fault == "missing":
                        rows.remove(receipt)
                    elif fault == "rejected":
                        receipt["chat"] = ["Test failed"]
                    elif fault == "no_dispatch":
                        landing["stronghold"]["ocean"]["pending"] = None
                    else:
                        material = "stone" if i < 3 else "dirt"
                        receipt["command"] = receipt["command"].rsplit(" ", 1)[0] + " " + material
                    lab.audit_result(rows)

    def test_seam_rejects_old_stone_fixture_or_policy(self):
        for i, field, value in [(0,"kit",lab.Bank.kit), (0,"campaign",lab.Bank.policy),
                                (1,"fills",lab.FILLS), (1,"checked",lab.CHECKS)]:
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                rows = example(lab.Seam)
                rows[i][field] = value
                lab.audit_result(rows)

    def test_queries_refused_if_campaign_active(self):
        trial = lab.Bank(None, None, lab.SEED)
        trial.trace = lab.Descent()
        for i in range(1, 4):
            trial.trace.observe(sample(i))
        trial.native = Mock(return_value={"active": True})
        trial.control = Mock()
        with self.assertRaises(RuntimeError):
            trial.after_stop(None)
        trial.control.assert_not_called()


if __name__ == "__main__":
    unittest.main()
