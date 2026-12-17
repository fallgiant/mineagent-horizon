"""Offline evidence and terrain checks for beach_water_lab."""
import math
import unittest
from unittest.mock import patch

import beach_water_lab as lab


def trace(case):
    supported = case == "supported"
    survey = dict(scanned=True, mode="fill", visibleSeeds=1, largestOpenPool=2,
                  nearestVisible=math.sqrt(257), origin=lab.START, readDenied=False,
                  bank=lab.at(14,0,0) if supported else None, bankCandidates=4 if supported else 0,
                  outcome="approach" if supported else "no_bank", dryRoutes=int(supported))
    rows = []
    for i in range(7):
        filled = int(i == 6 and supported)
        rows.append(dict(pos=lab.at(min(14,3*i) if supported else -i,0,0), tick=10*i, cursor=i,
                         hp=20, wet=False, air=300, ground=True, scan=survey if i else None,
                         strategy="approach_bank" if i and supported else "surface_forage",
                         uses=4+filled, empty=2-filled, filled=filled))
    events = [dict(id=i,type="campaign_started" if i==1 else "state") for i in range(1,7)]
    return case, rows, "test", dict(cursor=6, epoch="test", truncated=False, events=events)


def blocks(case, filled):
    cells = {}
    for a,b,state in lab.layout(case):
        for x in range(9,24):
            for y in range(-5,2):
                for z in range(-7,8):
                    p = (x,y,z)
                    if all(l <= v <= h for l,v,h in zip(a,p,b)):
                        if state.endswith("hollow") or state == "air strict":
                            cells.pop(lab.at(*p), None)
                        else:
                            cells[lab.at(*p)] = "water[level=0]" if state == "water" else state
    if filled:
        del cells[lab.SOURCE]
    return {"blocks":[[*p, "minecraft:"+name] for p,name in cells.items()]}


class BeachWater(unittest.TestCase):
    def test_both_verdicts(self):
        for case in lab.CASES:
            proof = lab.verify(*trace(case))
            self.assertEqual(proof["uses"], int(case == "supported"))

    def test_terrain_and_nonrenewing_source(self):
        for case,filled in (("supported",False), ("supported",True), ("suspended",False)):
            with patch.object(lab.mq, "ctl", return_value=blocks(case,filled)):
                lab.terrain(case,filled)
                with self.assertRaises(RuntimeError):
                    lab.terrain(case,not filled)
                with self.assertRaises(RuntimeError):
                    lab.terrain("suspended" if case=="supported" else "supported",filled)

    def test_one_flowing_replacement_and_no_other_edits(self):
        actual = blocks("supported", True)
        actual["blocks"].append([*lab.SOURCE, "minecraft:water[level=1]"])
        with patch.object(lab.mq, "ctl", return_value=actual):
            self.assertEqual(lab.terrain("supported", True), lab.SOURCE)
            actual["blocks"][0][-1] = "minecraft:air"
            with self.assertRaises(RuntimeError):
                lab.terrain("supported", True)

    def test_reject_idle_or_invisible_water(self):
        for change in (dict(scanned=False),dict(visibleSeeds=0),dict(nearestVisible=3),
                       dict(mode="cast"),dict(largestOpenPool=1)):
            args = trace("suspended")
            args[1][1]["scan"].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_refusal_must_be_explicit_and_sustained(self):
        for change in (dict(outcome="throttled"),dict(readDenied=True),dict(bankCandidates=1)):
            args = trace("suspended")
            args[1][1]["scan"].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(*args)
        for change in (dict(uses=5),dict(strategy="approach_bank")):
            args = trace("suspended")
            args[1][-1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(*args)
        args = trace("suspended")
        del args[1][4:]
        with self.assertRaises(RuntimeError):
            lab.verify(*args)

    def test_no_fake_pickup(self):
        for change in (dict(uses=4),dict(uses=6),dict(empty=2),dict(filled=0),
                       dict(wet=True),dict(hp=19),dict(pos=lab.START)):
            args = trace("supported")
            args[1][-1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify(*args)

    def test_interruptions_and_edits(self):
        for case in lab.CASES:
            for change in (dict(truncated=True),dict(epoch="other"),dict(cursor=3)):
                args = trace(case)
                args[3].update(change)
                with self.assertRaises(RuntimeError):
                    lab.verify(*args)
            args = trace(case)
            args[3]["events"][4]["type"] = "block_mined"
            with self.assertRaises(RuntimeError):
                lab.verify(*args)


if __name__ == "__main__":
    unittest.main()
