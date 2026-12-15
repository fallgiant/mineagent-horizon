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

    def test_grounded_edge_collection_matches_sampled_drift(self):
        # Translate the measured offshore2 motions relative to this fixture's
        # bank. Six ticks from the fetch decision to the collection receipt.
        rows = trial()
        del rows[18]
        for row in rows[17:]:
            row["boat"]["recoveryTrace"]["anchor"] = [10,170,-97.5847768]
            if row["boat"].get("lastRecovery"):
                row["boat"]["lastRecovery"]["tick"] = 237
        rows[17]["player"] = [10,170,-97.5257772]
        rows[17]["boat"]["recoveryTrace"]["nearbyItem"]["position"] = [9.479,170.203,-96.151]
        rows[18].update(player=[10,170,-97.1935458], inWater=False, onGround=True)
        proof = replay(rows)
        self.assertIsNone(proof.wet)
        self.assertEqual(proof.edge,rows[18]["elapsed"])
        for fault in ("water","airborne","outside","no_stock","late","loss","untracked"):
            events = deepcopy(rows)
            if fault=="water": events[18]["inWater"] = True
            if fault=="airborne": events[18]["onGround"] = False
            if fault=="outside": events[18]["player"][2] = -96.9
            if fault=="no_stock": events[18]["oakBoats"] = 0
            if fault=="late": events[-1]["boat"]["lastRecovery"]["tick"] = 304
            if fault=="loss": events[-1]["oakBoats"] = 0
            if fault=="untracked": events[17]["boat"]["recoveryTrace"]["nearbyItem"] = None
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                replay(events)

    def test_budget_and_fail_closed(self):
        for required, outcomes, expected in [
                ("swim",["dry","swim"],2), ("swim",["swim"],1),
                ("swim",["edge","swim"],2), ("swim",["edge","edge"],None),
                ("edge",["edge"],1), ("edge",["dry","dry"],None),
                ("edge",["swim","edge"],2), ("swim",["failure"],None)]:
            args = SimpleNamespace(trials=2, seconds=150, require=required)
            calls = []
            def run(args, trial_type):
                i = len(calls)
                calls.append(trial_type.header["attempt"])
                t = trial_type(None,None,lab.course.SEED)
                t.proof = SimpleNamespace(fetch=None if outcomes[i]=="dry" else 231,drop=235,
                                          wet=9.14 if outcomes[i]=="swim" else None,
                                          edge=9.14 if outcomes[i]=="edge" else None)
                t.measure(150,True)
                if outcomes[i]=="failure": raise RuntimeError("Client shutdown failed")
                return 0
            with patch.object(lab.eye,"run",run),patch.object(lab.eye,"emit") as emit, \
                    patch.object(lab.RecoveryCourse,"measure",return_value=0):
                if expected is None:
                    with self.assertRaises(RuntimeError): lab.run(args)
                else:
                    self.assertEqual(lab.run(args), expected)
                self.assertEqual(calls, list(range(1,len(outcomes)+1)))
                self.assertEqual([c.kwargs["outcome"] for c in emit.call_args_list],
                                 [lab.OUTCOME.get(name,"dry_only") for name in outcomes if name!="failure"])
        for n in (0,9):
            with self.assertRaises(RuntimeError):
                lab.run(SimpleNamespace(trials=n,seconds=150))


if __name__ == "__main__":
    unittest.main()
