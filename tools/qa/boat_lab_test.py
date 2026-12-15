"""Offline boat trial tests. No client or server access."""
from copy import deepcopy
import json
import unittest
from unittest.mock import Mock, patch

import boat_lab as lab
import eye_lab as eye


def sample(t, x, swim=False):
    return dict(event="water", player=[x, 63, 0], elapsed=t, inWater=swim, vehicleObserved=True,
                vehicle=None if swim else "minecraft:oak_boat", vehicleId=None if swim else 8,
                vehicleYaw=None if swim else 0,
                boat=dict(phase="Idle" if swim else "Sail", active=not swim, returning=False,
                          id=None if swim else 8, outcome="" if swim else "crossing", gatheredRequests=2))


def preboarding():
    def craft(i, item, n):
        return dict(id=i, type="crafting_completed",
                    data=dict(phase="completed", active=False, failure=None,
                              completed=[dict(item="minecraft:" + item, verifiedGain=n, requestedGain=n)]))

    def mine(i):
        return dict(id=i, type="block_mined", data=dict(pos=[3, 63+i, 4], mined=1))

    def land(t, cursor, logs, events):
        return dict(sample(t, 0, True), inWater=False,
                    provision=dict(cursor=cursor, logs=logs, events=events))

    return [land(1, 10, [], []), land(1.25, 11, ["minecraft:oak_log"], [mine(11)]),
            land(1.75, 18, [], [craft(12, "oak_planks", 4), mine(13), craft(14, "oak_planks", 4),
                               mine(15), craft(16, "crafting_table", 1), craft(17, "oak_planks", 4),
                               craft(18, "oak_boat", 1)])]


def records(case):
    cls = lab.trial_type(case)
    trial = dict(event="trial", seed="990671", version="test", kit=cls.kit, reach=True,
                 maxError=32, seconds=100, **cls.header)
    origin = [0, 64, 0]
    target = [32, 0]
    result = dict(target=target, readings=2, uncertainty=1.)
    rows = [trial]
    for ident in (2, 3):
        for i in range(2):
            rows.append(dict(event="eye", elapsed=1, id=ident, player=origin, pos=[i, 66, 0]))
    rows += [dict(event="survey", elapsed=1, stronghold=result),
             dict(event="frozen", elapsed=1, origin=origin, movingIds=[2, 3], **result),
             dict(event="travel", elapsed=1, player=origin, remaining=32)]
    water = [sample(t, t * 4, case == "swim") for t in range(2, 6)]
    evidence = lab.Evidence(case)
    for row in water:
        evidence.observe(row)
    final = [32, 64, 0]
    if case == "gather":
        rows += preboarding()
    rows += water + [
        dict(event="arrived", player=final, observed=final, elapsed=8, remaining=0),
        dict(event="stopped", player=final, remaining=0, trace={"input-log": 3, "events": 8}),
        dict(event="arrival_check", command="execute positioned 32 ~ 0 if entity @s[distance=..8]",
             chat=["Test passed. Count: 1"], crossing=evidence.result()),
        dict(event="reference", command=eye.locate_command(origin),
             chat=["The nearest minecraft:stronghold is at [32, ~, 0] (32 blocks away)"]),
        dict(event="score", errorBlocks=0, reference=target, provisional=True, **result),
        dict(event="shutdown", exitCode=0), dict(event="passed", errorBlocks=0)]
    return json.loads(json.dumps(rows))


class BoatTests(unittest.TestCase):
    def test_long_ride_requires_progress_in_the_right_direction(self):
        rows = records("gather")
        self.assertEqual(lab.audit_result(rows, 12)["rideProgress"], 12)
        with self.assertRaises(RuntimeError):
            lab.audit_result(rows, 13)
        for row in rows:
            if row["event"] == "water" and row["vehicleId"]:
                row["player"][0] *= -1
        with self.assertRaisesRegex(RuntimeError, "Longest ride"):
            lab.audit_result(rows, 1)
        with self.assertRaises(RuntimeError):
            lab.audit_result(records("swim"), 1)

    def test_policies_and_scores(self):
        for case in lab.CASES:
            rows = records(case)
            self.assertEqual(rows[0]["kit"], dict(ender_eye=20, cooked_beef=32,
                             **({"oak_boat": 1} if case == "supplied" else {})))
            policy = rows[0]["campaign"]
            self.assertIs(policy["allowPlace"], case != "swim")
            self.assertIs(policy["allowBreak"], case == "gather")
            self.assertIs(policy.get("freshWorld", False), case == "gather")
            score = lab.audit_result(rows)
            self.assertEqual(score["travelSeconds"], 7)
            if case == "gather":
                self.assertEqual(score["provision"]["distinctMinedBlocks"], 3)
                self.assertEqual(score["provision"]["plankGains"], {"oak": 12})
                self.assertEqual(score["provision"]["craftedBoat"], "minecraft:oak_boat")
            else:
                self.assertNotIn("provision", score)
            self.assertEqual(score["crossing"]["blocks"], 12)
            with self.assertRaises(RuntimeError):
                eye.audit_result(rows)
        self.assertEqual(eye.KIT, {"ender_eye": 20, "cooked_beef": 32})
        self.assertFalse(eye.Trial.policy["allowPlace"])

    def test_reject_incomplete_or_altered_evidence(self):
        rows = records("gather")
        i = next(i for i,r in enumerate(rows) if r.get("vehicleId"))
        for index, changes in [
                (0, dict(kit=dict(eye.KIT, oak_boat=1))), (0, dict(campaign=eye.Trial.policy)),
                (i, dict(vehicleObserved=False)), (i+1, dict(vehicleId=9)),
                (i+1, dict(vehicle="minecart")), (i+1, dict(vehicleYaw=None)),
                (i+1, dict(boat=dict(rows[i+1]["boat"], gatheredRequests=0))),
                (i+1, dict(boat=dict(rows[i+1]["boat"], phase="Mount"))),
                (i+1, dict(boat=dict(rows[i+1]["boat"], returning=True))),
                (i+1, dict(elapsed=3.8)), (i+2, dict(player=rows[i+1]["player"])),
                (-5, dict(chat=["Test failed"])), (-5, dict(command="locate")),
                (-5, dict(crossing={})), (-6, dict(player=[0, 64, 0])), (-2, dict(exitCode=1))]:
            altered = deepcopy(rows)
            altered[index].update(changes)
            with self.subTest(index=index, changes=changes), self.assertRaises(RuntimeError):
                lab.audit_result(altered)
        for index in (-5, -6, -7, 5, 8):
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows[:index] + rows[index+1:])

    def test_requests_alone_and_tampered_workshop_history_do_not_count(self):
        rows = records("gather")
        self.assertRaises(RuntimeError, lab.audit_result, rows[:8] + rows[11:])
        self.assertRaises(RuntimeError, lab.audit_result, rows[:10] + [rows[11], rows[10]] + rows[12:])
        for kind in ("missing", "duplicate_block", "no_inventory_log", "wrong_species",
                     "bad_gain", "failed", "other_vehicle", "wrong_table", "unobserved",
                     "gap", "truncated", "no_planks", "replayed"):
            adjusted = deepcopy(rows)
            events = adjusted[10]["provision"]["events"]
            boat = events[-1]["data"]
            if kind == "missing":
                events[-1]["type"] = "other"
            elif kind == "duplicate_block":
                events[3]["data"]["pos"] = events[1]["data"]["pos"]
            elif kind == "no_inventory_log":
                adjusted[9]["provision"]["logs"] = []
            elif kind == "wrong_species":
                boat["completed"][0]["item"] = "minecraft:birch_boat"
            elif kind == "bad_gain":
                boat["completed"][0]["verifiedGain"] = True
            elif kind == "failed":
                boat["failure"] = "craft_failed"
            elif kind == "other_vehicle":
                for row in adjusted[11:15]:
                    row["vehicle"] = "minecraft:spruce_boat"
                adjusted[-5]["crossing"]["vehicle"] = "minecraft:spruce_boat"
            elif kind == "wrong_table":
                events[4]["type"] = "other"
            elif kind == "unobserved":
                adjusted[9]["vehicleObserved"] = False
            elif kind == "gap":
                events.pop(2)
            elif kind == "truncated":
                adjusted[10]["provision"]["cursor"] += 1
            elif kind == "no_planks":
                events[0]["type"] = "other"
            elif kind == "replayed":
                events[-1]["id"] -= 1
            with self.subTest(kind=kind), self.assertRaises(RuntimeError):
                lab.audit_result(adjusted)

    def test_live_receipts_are_read_only_and_replayed(self):
        trial = lab.trial_type("gather")(Mock(), None, 990671)
        trial.epoch = "local"
        trial.control = Mock()
        for row in preboarding() + [sample(2, 8)]:
            adapter = dict(motion="water=false", **{
                k: row[k] for k in ("vehicleObserved", "vehicle", "vehicleId", "vehicleYaw")})
            data = row.get("provision", dict(cursor=19, logs=[], events=[]))
            state = dict(position=row["player"], cursor=data["cursor"],
                         inventory=[dict(item=name, count=1) for name in data["logs"]])
            replies = [dict(instance=eye.NAME, epoch="local", inWorld=True, adapter=adapter)]
            if data["events"]:
                replies.append(dict(epoch="local", truncated=False, events=data["events"]))
            trial.native = Mock(side_effect=replies)
            with patch.object(eye, "emit") as emit:
                trial.travel_sample(state, dict(boat=row["boat"]), row["elapsed"] * 3)
                self.assertEqual(emit.call_args.kwargs.get("provision"), row.get("provision"))
            self.assertTrue(all(c.args[0] in ("mineagent.bridge_status", "agent.wait")
                                for c in trial.native.call_args_list))
            trial.control.assert_not_called()
        for bad in [dict(epoch="other"), dict(truncated=True), dict(events=[]),
                    dict(events=[dict(id=12, type="other")])]:
            trial.native = Mock(return_value={**dict(epoch="local", truncated=False,
                                                     events=[dict(id=11, type="other")]), **bad})
            with self.assertRaises(RuntimeError):
                list(lab.history(trial, 10, 11))

    def test_poplar_boat_requires_the_actual_log_not_a_leaf_color(self):
        rows = json.loads(json.dumps(records("gather")).replace("minecraft:oak_", "minecraft:poplar_"))
        proof = lab.audit_result(rows)["provision"]
        self.assertEqual(proof["craftedBoat"], "minecraft:poplar_boat")
        self.assertEqual(proof["plankGains"], {"poplar": 12})
        for color in ("red", "orange", "yellow"):
            rows[9]["provision"]["logs"] = [f"minecraft:{color}_poplar_log"]
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_mixed_harvest_cannot_spend_future_planks_on_a_table(self):
        for early_table in (True, False):
            rows = records("gather")
            events = rows[10]["provision"]["events"]
            # Two oak logs at one site, one birch log at a second. A table
            # made from eight oak boards leaves only four matching boards.
            events[3]["data"]["pos"] = [-178,64,-684]
            events[5]["data"]["completed"][0]["item"] = "minecraft:birch_planks"
            if early_table:
                with self.assertRaisesRegex(RuntimeError, "earlier table supplies"):
                    lab.audit_result(rows)
            else:
                events[4],events[5] = events[5],events[4]
                events[4]["id"],events[5]["id"] = 16,17
                score = lab.audit_result(rows)
                self.assertEqual(score["provision"]["plankGains"], {"oak":8, "birch":4})

    def test_two_boats_require_two_receipts_and_separate_planks(self):
        rows = records("gather")
        for row in rows[11:15]:
            row["boat"]["gatheredRequests"] = 0  # Real boat3 cleared this before launch.
        self.assertEqual(lab.audit_result(rows)["provision"]["crossingCraftEvent"], 18)
        second = deepcopy(rows[11:15])
        for i,row in enumerate(second):
            row.update(vehicleId=42, elapsed=6+i, player=[5*i, 63, 0])
            row["boat"]["id"] = 42
        land = deepcopy(rows[9])
        land["elapsed"] = 5.5
        events = [deepcopy(rows[9]["provision"]["events"][0]),
                  deepcopy(rows[10]["provision"]["events"][0]),
                  deepcopy(rows[10]["provision"]["events"][-1])]
        events[0]["data"]["pos"] = [30,64,0]
        for i,event in enumerate(events):
            event["id"] = 19+i
        land["provision"].update(cursor=21, events=events)
        rows[15:15] = [land, *second]
        rows[-7]["elapsed"] = 11
        rows[-5]["crossing"].update(vehicleId=42, blocks=15)
        score = lab.audit_result(rows)
        self.assertEqual(score["provision"]["crossingCraftEvent"], 21)
        self.assertEqual([m["vehicleId"] for m in score["provision"]["boats"]], [8,42])
        self.assertEqual(score["crossing"]["blocks"],15)
        for i in range(3):
            changed = deepcopy(rows)
            changed[15]["provision"]["events"][i]["type"] = "other"
            with self.subTest(missing=i), self.assertRaises(RuntimeError):
                lab.audit_result(changed)
        with self.assertRaises(RuntimeError):
            lab.audit_result(rows[:15]+rows[16:])

    def test_verified_recovery_can_fund_one_new_network_id(self):
        rows = records("gather")
        item = "minecraft:oak_boat"
        proof = dict(vehicleId=8, item=item, before=0, after=1, launchTick=80, tick=200)
        for r in rows[11:15]:
            r.update(hullCounts={})
            r["boat"].update(lastLaunch=dict(tick=80))
        landed = dict(sample(5.5,20,True),inWater=False,hullCounts={item:1},
                      provision=dict(cursor=18,logs=[],events=[]))
        landed["boat"].update(id=8,outcome="landed",recovery="collected",lastRecovery=proof,
                               lastLaunch=dict(tick=80,result="landed",
                                    dismount=dict(reason="intermediate_bank",tick=185)))
        second = deepcopy(rows[11:15])
        for i,r in enumerate(second):
            r.update(vehicleId=42,elapsed=6+i,player=[5*i,63,0])
            r["boat"].update(id=42,lastRecovery=dict(proof),lastLaunch=dict(tick=220))
        rows[15:15] = [landed,deepcopy(landed),*second]
        rows[16]["elapsed"] = 5.7
        rows[-7]["elapsed"] = 11
        rows[-5]["crossing"].update(vehicleId=42, blocks=15)
        summary = lab.audit_result(rows)["provision"]
        self.assertEqual(summary["crossingCraftEvent"], 18)
        self.assertEqual(summary["boats"][1]["recoveredFrom"], 8)
        for key in ("no_gain","old_mount","no_baseline","no_receipt","no_spend","stale","identity",
                    "wrong_species","wet","timing","invalid_count","changed_receipt","no_dismount"):
            changed = deepcopy(rows)
            for r in changed[15:17]:
                if key == "no_gain": r["hullCounts"] = {}
                if key == "no_receipt": r["boat"].pop("lastRecovery")
                if key == "wet": r["inWater"] = True
                if key == "identity": r["boat"]["lastRecovery"]["vehicleId"] = 9
                if key == "timing": r["boat"]["lastRecovery"]["tick"] = 120
                if key == "wrong_species": r["boat"]["lastRecovery"]["item"] = "minecraft:birch_boat"
                if key == "no_dismount": r["boat"]["lastLaunch"].pop("dismount")
                if key == "invalid_count": r["hullCounts"][item] = True
            if key == "stale": changed[17]["boat"]["lastLaunch"]["tick"] = 199
            if key == "old_mount": changed[17]["vehicleId"] = 8
            if key == "no_baseline": changed[14].pop("hullCounts")
            if key == "no_spend": changed[17]["hullCounts"] = {item:1}
            if key == "changed_receipt": changed[16]["boat"]["lastRecovery"]["tick"] += 1
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.audit_result(changed)
        audit = lab.Provision()
        for row in rows[8:21]:
            audit.observe(row)
        audit.observe(rows[16])
        with self.assertRaisesRegex(RuntimeError,"unused"):
            audit.observe(dict(sample(10,25),vehicleId=99))

    def test_same_id_can_be_reboarded_without_reusing_receipt_for_new_id(self):
        p = lab.Provision()
        for row in preboarding() + [sample(2,8)]:
            p.observe(row)
        land = preboarding()[0]
        land["provision"]["cursor"] = 18
        p.observe(land)
        p.observe(sample(3,8))
        self.assertEqual(len(p.mounted),1)
        p.observe(land)
        with self.assertRaises(RuntimeError):
            p.observe(dict(sample(4,10),vehicleId=9))

    def test_only_compare_matching_swim_and_boat_routes(self):
        swim, boat = records("swim"), records("supplied")
        swim[-7]["elapsed"] += 2
        self.assertEqual(lab.compare(swim, boat)["totalSecondsSaved"], 2)
        with self.assertRaises(RuntimeError):
            lab.compare(boat, swim)
        for key in ("seed", "version", "seconds", "maxError"):
            altered = deepcopy(boat)
            altered[0][key] = 999
            with self.assertRaisesRegex(RuntimeError, "Unmatched"):
                lab.compare(swim, altered)

    def test_swim_needs_water_and_no_vehicle(self):
        for changes in [dict(inWater=False), dict(vehicleId=4), dict(vehicleObserved=False)]:
            rows = records("swim")
            rows[9].update(changes)
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows)

    def test_live_hooks_are_read_only_until_stop(self):
        trial = lab.trial_type("supplied")(Mock(), None, 990671)
        trial.epoch = "local"
        trial.control = Mock(return_value=dict(chat=["Test passed. Count: 1"]))
        trial.native = Mock()
        with patch.object(eye, "emit") as emit:
            for t in range(2, 6):
                row = sample(t, t*4)
                adapter = dict(motion="ground=false water=false", **{
                    k: row[k] for k in ("vehicleObserved", "vehicle", "vehicleId", "vehicleYaw")})
                trial.native.return_value = dict(instance=eye.NAME, inWorld=True, epoch="local", adapter=adapter)
                trial.travel_sample(dict(position=row["player"]), dict(boat=row["boat"]), t)
                trial.native.assert_called_with("mineagent.bridge_status")
                trial.control.assert_not_called()
            trial.after_stop([32, 0])
            trial.control.assert_called_once_with("command", "execute positioned 32 ~ 0 if entity @s[distance=..8]")
            self.assertEqual(emit.call_args.kwargs["crossing"]["blocks"], 12)
            trial.native.return_value["epoch"] = "other"
            with self.assertRaises(RuntimeError):
                trial.travel_sample({}, {}, 7)
            trial.control.return_value = dict(chat=["Test failed"])
            with self.assertRaises(RuntimeError):
                trial.after_stop([32, 0])


if __name__ == "__main__":
    unittest.main()
