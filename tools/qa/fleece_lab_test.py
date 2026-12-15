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


def flock_sample(first_gain=1, second_gain=3):
    rows, page = sample()
    start = rows[0]
    left = dict(start["sheep"], distance=3.3)
    right = dict(left, id=18, uuid="other")
    start.update(inventory=lab.FLOCK_KIT.copy(), sheep=[left, right])
    first = dict(start, tick=19, cursor=6, pos=[lab.X+2, lab.Y, lab.Z], sheep=[right, left],
                 inventory=dict(lab.FLOCK_KIT, white_wool=4+first_gain),
                 fleece=dict(clicks=1, attempts=1, woolGained=first_gain))
    total = first_gain+second_gain
    second = dict(first, tick=33, inventory=dict(lab.FLOCK_KIT, white_wool=4+total),
                  fleece=dict(clicks=2, attempts=2, woolGained=total))
    first["fleece"]["receipts"] = [dict(id=17,uuid="tagged",position=first["pos"],
        clickTick=8,pickupTick=14,settledTick=17,woolBefore=4,woolAfter=4+first_gain)]
    second["fleece"]["receipts"] = first["fleece"]["receipts"] + [dict(id=18,uuid="other",
        position=second["pos"],clickTick=22,pickupTick=29,settledTick=33,
        woolBefore=4+first_gain,woolAfter=4+total)]
    finish = dict(second, tick=55, cursor=8, inventory=lab.remainder(total, True))
    page.update(cursor=8, events=page["events"][:3])
    page["events"][1]["data"]["arguments"].update(count=2, recipeId="white_bed")
    page["events"][2]["data"]["completed"][0].update(requestedGain=2, verifiedGain=2)
    return [start, first, second, finish], page


class Flock(TestCase):
    def test_all_nine_wool_rolls_and_split_pickups(self):
        for a in range(1,4):
            for b in range(1,4):
                rows, page = flock_sample(a,b)
                if a > 1:
                    rows.insert(1, dict(rows[1], tick=18, inventory=dict(lab.FLOCK_KIT,white_wool=5),
                                        fleece=dict(clicks=1,attempts=1,woolGained=0)))
                if b > 1:
                    rows.insert(-2,dict(rows[-2],tick=32,inventory=dict(lab.FLOCK_KIT,white_wool=5+a),
                                        fleece=dict(clicks=2,attempts=2,woolGained=a)))
                proof = lab.verify(rows,page,"local",True)
                self.assertEqual(proof["inventory"].get("white_wool",0), a+b-2)
                self.assertEqual(proof["woolGained"], a+b)
                self.assertEqual(proof["secondPickupTick"],33)
                self.assertEqual(proof["batchSize"],2)
                self.assertEqual(proof["crafts"],{"white_bed":8})

    def test_click_between_reads_requires_both_independent_stock_observations_and_receipts(self):
        rows, page = flock_sample()
        rows[1]["fleece"].update(attempts=2,clicks=2)
        self.assertEqual(lab.verify(rows,page,"local",True)["batchSize"],2)
        for key,value in (("uuid","tagged"),("clickTick",17),("settledTick",22),
                          ("woolBefore",4),("woolAfter",9),("id",99)):
            rows,page = flock_sample()
            rows[-1]["fleece"]["receipts"][1][key]=value
            with self.assertRaises(RuntimeError,msg=key):
                lab.verify(rows,page,"local",True)

    def test_two_distinct_healthy_sheep_and_pickups(self):
        for case in ("same", "replacement", "damage", "reach", "stationary", "single", "late",
                     "missing_first", "missing_second", "uneven", "unverified", "recipe", "two_jobs"):
            rows, page = flock_sample(2,1)
            start,first,second,finish = rows
            if case == "same":
                start["sheep"][1]["uuid"] = start["sheep"][0]["uuid"]
            elif case == "replacement":
                second["sheep"] = [dict(second["sheep"][0],id=200),second["sheep"][1]]
            elif case == "damage":
                second["sheep"] = [dict(second["sheep"][0],health=7),second["sheep"][1]]
            elif case == "reach":
                start["sheep"][1]["distance"] = 2.5
            elif case == "stationary":
                first["pos"] = start["pos"]
            elif case == "single":
                first["inventory"] = second["inventory"]
            elif case == "late":
                second["inventory"]["white_bed"] = 1
            elif case == "missing_first":
                rows.pop(1)
            elif case == "missing_second":
                rows.pop(2)
            elif case == "uneven":
                finish["inventory"]["oak_planks"] += 1
            elif case == "unverified":
                page["events"][2]["data"]["completed"][0]["verifiedGain"] = 1
            elif case == "recipe":
                del page["events"][1]["data"]["arguments"]["recipeId"]
            else:
                page["events"][1]["data"]["arguments"]["count"] = 1
            with self.assertRaises(RuntimeError,msg=case):
                lab.verify(rows,page,"local",True)

    def test_server_wear_crafts_and_living_flock(self):
        with patch.object(lab,"field") as field, patch.object(lab,"server_check") as server, \
                patch.object(lab,"require_test") as require:
            lab.server_proof(lab.remainder(6,True),True)
            field.expect.assert_called_once_with(lab.FLOCK_TABLE,"crafting_table")
            self.assertEqual(server.call_args.args[1],"Test passed. Count: 2")
            for key,n in (("qa_white",2),("qa_red",0),("qa_hit",0),("qa_hurt",0),("qa_kill",0)):
                require.assert_any_call(f"if score @s {key} matches {n}")
            for pair in (("shears[minecraft:damage=2]",1),("white_bed",2),("white_wool",4),
                         ("red_wool",0),("red_bed",0),("mutton",0),("oak_planks",14)):
                field.server_items.assert_any_call(*pair)

    def test_setup_has_no_ai_freeze_or_additional_supplies(self):
        with patch.object(lab,"field") as field, patch.object(lab,"require_test"):
            lab.prepare(True)
            field.supply.assert_called_once_with(**lab.FLOCK_KIT)
            animals = [r.args[0] for r in field.cmd.call_args_list if r.args[0].startswith("summon")]
            self.assertEqual(len(set(animals)),2)
            self.assertTrue(all("minecraft:sheep" in cmd and "NoAI" not in cmd for cmd in animals))


def early_sample(a=1,b=2):
    rows,page=flock_sample(a,b)
    start, first, second, finish=rows
    for r in rows:
        r.update(food=20,phase="shearing",cursor=9,accepted=False,action=None)
    start.update(inventory=lab.EARLY_KIT.copy(),phase="idle",cursor=5)
    post=dict(start,tick=9,cursor=9,inventory=dict(lab.EARLY_KIT,iron_ingot=2,shears=1))
    first.update(inventory=dict(post["inventory"], white_wool=a))
    second.update(inventory=lab.remainder(a+b,True,True))
    finish.update(inventory=second["inventory"].copy(),phase="foraging",accepted=True,action="combat.start_entity")
    for r in finish["fleece"]["receipts"]:
        r["woolBefore"]-=4
        r["woolAfter"]-=4
    req=dict(tool="crafting.craft",huntShears=True,shearSupply=True,
             arguments=dict(item="minecraft:shears",recipeId="minecraft:shears",count=1,autoCraftingTable=False))
    page["events"][1]["data"]=req
    page["events"][2]["data"]["completed"]=[dict(item="minecraft:shears",requestedGain=1,verifiedGain=1)]
    page["events"].append(dict(id=9,type="mission_step_verified",data=req))
    page["cursor"]=9
    return [start,post,first,second,finish],page


class Early(TestCase):
    def test_no_shears_to_verified_forage_handoff(self):
        for a in range(1,4):
            for b in range(1,4):
                rows,page=early_sample(a,b)
                result=lab.verify(rows,page,"local",True,True)
                self.assertEqual(result["ironSpent"],2)
                self.assertEqual(result["craftableBeds"],min((a+b)//3,1))
                self.assertEqual(result["bedsAfterSurvivalReserves"],0)
                self.assertEqual(result["bedsCrafted"],0)
                self.assertEqual(result["woolGained"],a+b)
                self.assertEqual(result["handoff"],"combat.start_entity")
                rows[-1].update(action="baritone.goto")
                self.assertEqual(lab.verify(rows,page,"local",True,True)["handoff"],"baritone.goto")

    def test_incomplete_or_unverified_chain_never_passes(self):
        for case in ("preloaded","monies","post","wool","animal","duplicate","food","verified","late",
                     "craft","intent","handoff","error","phase","identity","history"):
            rows,page=early_sample()
            start,post,first,second,end=rows
            if case=="preloaded":
                start["inventory"]["shears"]=1
            elif case=="monies":
                end["inventory"]["iron_ingot"]=1
            elif case=="post":
                rows.pop(1)
            elif case=="wool":
                first["inventory"]["white_wool"]=3
            elif case=="animal":
                end["sheep"][0]["health"]=7
            elif case=="duplicate":
                end["fleece"]["receipts"][1]["uuid"]="tagged"
            elif case=="food":
                post["food"]=19
            elif case=="verified":
                page["events"][-1]["type"]="mission_ended"
            elif case=="late":
                post["cursor"]=first["cursor"]=8
            elif case=="craft":
                page["events"][2]["data"]["completed"][0]["verifiedGain"]=0
            elif case=="intent":
                page["events"][1]["data"]["huntShears"]=False
            elif case=="handoff":
                end["action"]="crafting.craft"
            elif case=="error":
                end["accepted"]=False
            elif case=="phase":
                end["phase"]="retrying"
            elif case=="identity":
                page["epoch"]="other"
            else:
                page["events"].pop(1)
            with self.assertRaises(RuntimeError,msg=case):
                lab.verify(rows,page,"local",True,True)

    def test_only_four_ingots_no_shears_and_server_receipts(self):
        with patch.object(lab,"field") as field, patch.object(lab,"server_check"), \
                patch.object(lab,"require_test") as require:
            lab.prepare(True,True)
            field.supply.assert_called_once_with(**lab.EARLY_KIT)
            self.assertFalse({"shears","white_wool","white_bed","ender_eye"} & lab.EARLY_KIT.keys())
            for key,n in [("iron_ingot",4),("white_wool",0),("shears",0)]:
                field.server_items.assert_any_call(key,n)
            field.reset_mock()
            require.reset_mock()
            lab.server_proof(lab.remainder(3,True,True),True,True)
            for key,n in [("iron_ingot",2),("white_wool",3),("shears[minecraft:damage=2]",1),("white_bed",0)]:
                field.server_items.assert_any_call(key,n)
            for key,n in [("qa_shears",1),("qa_white",0),("qa_hit",0),("qa_hurt",0),("qa_kill",0)]:
                require.assert_any_call(f"if score @s {key} matches {n}")


if __name__ == "__main__":
    main()
