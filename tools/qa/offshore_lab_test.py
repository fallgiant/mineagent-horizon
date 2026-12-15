"""Offline offshore drop, swim, receipt and bounded retry checks."""
from copy import deepcopy
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import offshore_lab as lab
from recovery_boat_lab_test import samples


def trial():
    rows = list(samples())
    for i, r in enumerate(rows[-2:]):
        r.update(player=[10,170,-97.6], air=300, health=20, elapsed=9.5+i*.35)
        r["boat"]["recoveryTrace"] = dict(anchor=[10,170,-97.6], surfaceFetchTick=231,
                                           hullGone=True, clicks=8, lastClickTick=220)
        r["boat"]["lastRecovery"]["tick"] = 266
    for i in range(3):
        r = deepcopy(rows[-1])
        r.update(elapsed=8.5+i*.32, player=[10,169.2,-96.3] if i else [10,170,-97.6],
                 inWater=i>0, onGround=i==0, oakBoats=int(i==2))
        b = r["boat"]
        b.update(active=True, phase="Recover", outcome="crossing", lastRecovery=None,
                 recovery="surface_pickup" if i<2 else "returning_dry")
        b["lastLaunch"]["result"] = None
        if i < 2:
            b["recoveryTrace"]["nearbyItem"] = dict(id=235, position=[10,169,-95.5])
        rows.insert(17+i,r)
    return rows


def replay(rows):
    proof = lab.OffshorePickup()
    assert [proof.observe(row) for row in rows] == [False]*(len(rows)-1)+[True]
    return proof


class Offshore(unittest.TestCase):
    def test_observed_wet_roundtrip(self):
        proof = replay(trial())
        self.assertEqual((proof.ident,proof.fetch,proof.drop,proof.wet),(87,231,235,9.14))

    def test_dry_is_not_a_swim(self):
        rows = list(samples())
        for row in rows[-2:]:
            row["boat"]["recoveryTrace"] = dict(surfaceFetchTick=None)
        self.assertIsNone(replay(rows).fetch)
        with self.assertRaisesRegex(RuntimeError,"lacks surface"):
            replay(list(samples()))

    def test_reject_unobserved_or_invalid_swim(self):
        for fault in ("dry","on_bank","lost","untracked","swapped","late","bad_time",
                      "no_air","remount","wrong_hull","duplicate","no_return","no_receipt"):
            rows = trial()
            swim = rows[17:20]
            receipt = rows[-1]["boat"]["lastRecovery"]
            if fault=="dry":
                for row in swim: row["inWater"] = False
            if fault=="on_bank":
                for row in swim: row["player"] = [10,170,-97.6]
            if fault=="lost": swim[1]["boat"]["recoveryTrace"]["surfaceFetchTick"] = None
            if fault=="untracked":
                for row in swim: row["boat"]["recoveryTrace"].pop("nearbyItem",None)
            if fault=="swapped": swim[1]["boat"]["recoveryTrace"]["nearbyItem"]["id"] = 300
            if fault=="late": receipt["tick"] = 304
            if fault=="bad_time": swim[0]["boat"]["recoveryTrace"]["surfaceFetchTick"] = 215
            if fault=="no_air": swim[1]["air"] = 90
            if fault=="remount": swim[1]["vehicleId"] = 87
            if fault=="wrong_hull": receipt["vehicleId"] = 99
            if fault=="duplicate": receipt["before"] = 1
            if fault=="no_return": rows[-1]["player"] = [18,170,-99]
            if fault=="no_receipt": rows[-1]["boat"]["lastRecovery"] = None
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                replay(rows)

    def test_budget_and_fail_closed(self):
        args = SimpleNamespace(trials=2, seconds=150)
        for outcomes, expected in [([None,231],2),([231],1),([None,None],None),(["failure"],None)]:
            calls = []
            def run(args, trial_type):
                i = len(calls)
                calls.append(trial_type.header["attempt"])
                t = trial_type(None,None,lab.course.SEED)
                t.proof = SimpleNamespace(fetch=outcomes[i],drop=235,wet=9.14)
                t.measure(150,True)
                if outcomes[i]=="failure": raise RuntimeError("Client shutdown failed")
                return 0
            with patch.object(lab.eye,"run",run),patch.object(lab.eye,"emit"), \
                    patch.object(lab.RecoveryCourse,"measure",return_value=0):
                if expected is None:
                    with self.assertRaises(RuntimeError): lab.run(args)
                else:
                    self.assertEqual(lab.run(args), expected)
                self.assertEqual(calls, list(range(1,len(outcomes)+1)))
        for n in (0,9):
            with self.assertRaises(RuntimeError):
                lab.run(SimpleNamespace(trials=n,seconds=150))


if __name__ == "__main__":
    unittest.main()
