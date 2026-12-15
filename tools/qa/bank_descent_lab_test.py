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


def example():
    target = [-336, -1376]
    solution = dict(target=target, readings=2, uncertainty=.1)
    rows = [dict(event="trial", version="unit", seed=str(lab.SEED), reach=True, seconds=150,
                 kit=lab.Bank.kit, maxError=0, **lab.Bank.header),
            dict(event="basin", origin=list(lab.START), fills=lab.FILLS, checked=lab.CHECKS)]
    for i, x in enumerate([lab.START[0], -288.5], 1):
        for j in range(2):
            rows.append(dict(event="eye", id=i, elapsed=2*i+j-1,
                             player=[x, 170, lab.START[2]], pos=[x, 172, -1335-j]))
    rows += [dict(event="survey", elapsed=5, stronghold=solution),
             dict(event="frozen", elapsed=5, movingIds=[1, 2], origin=list(lab.START), **solution)]
    steps = [sample(i) for i in (1, 2, 3)]
    end = steps[-1]["player"]
    rows += steps + [dict(event="stopped", trace={"input-log": 6, "events": 9},
                          player=end, remaining=lab.eye.remaining(end, target))]
    rows += [dict(event="tread_check", player=end, command=s, chat=["Test passed"])
             for s in lab.confirmations([r["player"] for r in steps])]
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
