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
            self.assertEqual(score["crossing"]["blocks"], 12)
            with self.assertRaises(RuntimeError):
                eye.audit_result(rows)
        self.assertEqual(eye.KIT, {"ender_eye": 20, "cooked_beef": 32})
        self.assertFalse(eye.Trial.policy["allowPlace"])

    def test_reject_incomplete_or_altered_evidence(self):
        rows = records("gather")
        for index, changes in [
                (0, dict(kit=dict(eye.KIT, oak_boat=1))), (0, dict(campaign=eye.Trial.policy)),
                (8, dict(vehicleObserved=False)), (9, dict(vehicleId=9)),
                (9, dict(vehicle="minecart")), (9, dict(vehicleYaw=None)),
                (9, dict(boat=dict(rows[9]["boat"], gatheredRequests=0))),
                (9, dict(boat=dict(rows[9]["boat"], phase="Mount"))),
                (9, dict(boat=dict(rows[9]["boat"], returning=True))),
                (9, dict(elapsed=3.8)), (10, dict(player=rows[9]["player"])),
                (-5, dict(chat=["Test failed"])), (-5, dict(command="locate")),
                (-5, dict(crossing={})), (-6, dict(player=[0, 64, 0])), (-2, dict(exitCode=1))]:
            altered = deepcopy(rows)
            altered[index].update(changes)
            with self.subTest(index=index, changes=changes), self.assertRaises(RuntimeError):
                lab.audit_result(altered)
        for index in (-5, -6, -7, 5, 8):
            with self.assertRaises(RuntimeError):
                lab.audit_result(rows[:index] + rows[index+1:])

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
