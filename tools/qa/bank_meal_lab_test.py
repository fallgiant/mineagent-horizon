"""Offline evidence checks for the supplied quiet-bank cook."""
import unittest
from unittest.mock import patch

import bank_meal_lab as lab


def trace(case="funded"):
    events = []

    def event(kind, **data):
        events.append(dict(id=len(events)+1, type=kind, data=data))

    def row(phase, delta=0, station=None):
        return dict(pos=[lab.X+delta, lab.Y, lab.Z], phase=phase, food=20,
                    wet=False, station=station, tick=len(events)*30, cursor=len(events))

    rows = [row("ready")]
    event("campaign_started")
    if case == "funded":
        site = [lab.X+1, lab.Y, lab.Z]
        event("mission_step_started", portalMeal=True, tool=lab.field.SMELT, arguments=dict(
            count=2, input="minecraft:mutton", output="minecraft:cooked_mutton",
            cleanupAfter=True, privateFurnace=True, fuel="minecraft:leaf_litter"))
        rows.append(row("mission", station=dict(at=site, lit=True)))
        event("furnace_completed", input="minecraft:mutton", output="minecraft:cooked_mutton",
              position=", ".join(map(str,site)), requestedOutput=2, collectedOutput=2,
              placedByHelper=True, phase="cleaned", station=lab.FURNACE, ownedStations=[])
        event("mission_step_verified")
    event("mission_ended", next=dict(seekLake=True, lookFor=["lava"]))
    rows.append(row("exploring", 3))
    return events,rows


class BankMeal(unittest.TestCase):
    def test_three_independent_cases(self):
        for case in lab.CASES:
            proof = lab.verify(case,*trace(case))
            self.assertEqual(proof["cooked"], 2 if case=="funded" else 0)
            self.assertEqual(lab.kit(case,True)["leaf_litter"], dict(
                zip(lab.CASES, (8,3,12)))[case])

    def test_rejects_replacement_and_repeated_cook(self):
        events,rows=trace()
        for step in events[1:4]:
            with self.assertRaises(RuntimeError):
                lab.verify("funded",events+[step],rows)

    def test_lit_and_recovered(self):
        for change in [dict(lit=False), dict(at=[1,2,3])]:
            events,rows=trace()
            rows[1]["station"].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("funded",events,rows)
        for change in [dict(ownedStations=["furnace"]), dict(collectedOutput=1), dict(phase="closing")]:
            events,rows=trace()
            events[2]["data"].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("funded",events,rows)

    def test_rejects_late_or_unrelated_food(self):
        for change in [dict(food=17),dict(phase="exploring"),dict(wet=True)]:
            events,rows=trace()
            rows[1].update(change)
            with self.assertRaises(RuntimeError):
                lab.verify("funded",events,rows)
        for key in ("fuel","input","output"):
            events,rows=trace()
            events[1]["data"]["arguments"][key]="minecraft:stick"
            with self.assertRaises(RuntimeError):
                lab.verify("funded",events,rows)

    def test_controls_require_positive_departure(self):
        for case in lab.CASES[1:]:
            with self.assertRaises(RuntimeError):
                lab.verify(case,*trace())
            events,rows=trace(case)
            rows[-1]["pos"][0]=lab.X
            with self.assertRaises(RuntimeError):
                lab.verify(case,events,rows)
            events,rows=trace(case)
            events[-1]["data"]["next"]["lookFor"]=["water"]
            with self.assertRaises(RuntimeError):
                lab.verify(case,events,rows)

    def test_kit_and_server_counts(self):
        with patch.object(lab.mq,"call") as state, patch.object(lab.field,"server_items") as items, \
                patch.object(lab,"require_test") as score:
            for case in lab.CASES:
                inventory = dict(lab.kit(case,True), iron_chestplate=1,shield=1)
                state.return_value=dict(inventory=[dict(item="minecraft:"+k,count=n) for k,n in inventory.items()])
                lab.check_gear(case,True)
                items.assert_any_call("furnace",1)
                score.assert_any_call(f"if score @s bm_place matches {int(case=='funded')}")
                state.return_value["inventory"].pop()
                with self.assertRaises(RuntimeError):
                    lab.check_gear(case,True)
                items.reset_mock()
                score.reset_mock()


if __name__ == "__main__":
    unittest.main()
