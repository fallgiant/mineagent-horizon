"""Offline fleece evidence regressions. No client access."""
from unittest import TestCase, main
from unittest.mock import patch, call

import fleece_lab as lab


def sample(gain=2):
    sheep = dict(id=17, uuid="tagged", type="minecraft:sheep", health=8, distance=1.5,
                 hostile=False, player=False)
    first = dict(tick=7, cursor=5, hp=20, pos=[lab.X, lab.Y, lab.Z], sheep=sheep,
                 inventory=lab.KIT.copy(), fleece=dict(clicks=0, attempts=0, woolGained=0),
                 screen="playing")
    pickup = dict(first, tick=16, cursor=6, inventory=dict(lab.KIT, white_wool=2+gain),
                  fleece=dict(clicks=1, attempts=1, woolGained=gain))
    finish = dict(pickup, tick=35, cursor=10, inventory=lab.remainder(gain))
    events = [dict(id=6, type="campaign_started", data={})]
    for item in ("minecraft:white_bed", "minecraft:red_bed"):
        request = dict(tool="crafting.craft", endBedSupply=True, arguments=dict(item=item,count=1))
        receipt = dict(phase="completed", cleanupComplete=True, failure=None, ownedTable=None,
                       completed=[dict(item=item, requestedGain=1, verifiedGain=1)])
        for kind, data in (("mission_step_started", request), ("crafting_completed", receipt)):
            events.append(dict(id=6+len(events), type=kind, data=data))
    return [first,pickup,finish], dict(epoch="local", truncated=False, cursor=10, events=events)


class Evidence(TestCase):
    def test_one_to_three_actual_wool(self):
        for gain in range(1,4):
            report = lab.verify(*sample(gain), "local")
            self.assertEqual(report["inventory"].get("white_wool",0), gain-1)
            self.assertEqual(set(report["crafts"]), lab.BEDS)
            self.assertEqual(report["woolGained"], gain)

    def test_cannot_infer_pickup_from_beds_or_shearing(self):
        for i, update in [(0, dict(inventory=dict(lab.KIT, white_wool=3))),
                          (1, dict(inventory=lab.KIT)), (1, dict(hp=19)), (2,dict(tick=70)),
                          (2, dict(fleece=dict(clicks=2, attempts=2, woolGained=2))),
                          (2, dict(fleece=dict(clicks=1, attempts=1, woolGained=0))),
                          (2, dict(inventory=dict(lab.remainder(2), oak_planks=15))),
                          (2, dict(inventory=dict(lab.remainder(2), mutton=1))),
                          (2, dict(inventory=lab.remainder(3)))]:
            rows, page = sample()
            rows[i].update(update)
            with self.assertRaises(RuntimeError, msg=update):
                lab.verify(rows, page, "local")

    def test_same_healthy_sheep(self):
        for altered in (dict(uuid="other"),dict(id=33),dict(health=7)):
            rows, page = sample()
            rows[1]["sheep"] = dict(rows[1]["sheep"], **altered)
            with self.assertRaises(RuntimeError):
                lab.verify(rows, page, "local")

    def test_complete_workshop_history(self):
        for mode in ("scope","history","receipt","intent","item","unverified","attack","table"):
            rows, page = sample()
            events = page["events"]
            if mode == "scope":
                page["epoch"] = "other"
            elif mode == "history":
                events.pop(0)
            elif mode == "receipt":
                events[-1]["type"] = "other"
            elif mode == "intent":
                events[1]["data"]["endBedSupply"] = False
            elif mode == "item":
                events[-1]["data"]["completed"][0]["item"] = "minecraft:white_bed"
            elif mode == "unverified":
                events[-1]["data"]["completed"][0]["verifiedGain"] = 0
            elif mode == "attack":
                events[0]["type"] = "combat_technique"
            else:
                events[-1]["data"]["ownedTable"] = list(lab.TABLE)
            with self.assertRaises(RuntimeError, msg=mode):
                lab.verify(rows, page, "local")

    def test_server_audit_requires_undamaged_animals_and_exact_materials(self):
        with patch.object(lab, "field") as field, patch.object(lab, "server_check") as server, \
                patch.object(lab, "require_test") as require:
            lab.server_proof(lab.remainder(1))
            server.assert_called_once()
            field.expect.assert_called_once_with(lab.TABLE,"crafting_table")
            for pair in (("white_wool",0),("red_wool",0),("oak_planks",14),("mutton",0),
                         ("shears[minecraft:damage=1]",1),("white_bed",1),("red_bed",1)):
                self.assertIn(call(*pair), field.server_items.call_args_list)
            for key in ("qa_hurt","qa_kill","qa_hit"):
                require.assert_any_call(f"if score @s {key} matches 0")


if __name__ == "__main__":
    main()
