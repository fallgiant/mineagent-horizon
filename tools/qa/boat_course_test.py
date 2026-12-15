"""Exercise the course with fake bridge snapshots only."""
import math
import unittest
from unittest.mock import Mock, patch

import boat_course as lab

eye = lab.eye


def sample(i):
    sailing = i < 17
    return dict(elapsed=i*.5, player=[10, 169.6 if sailing else 170, -27-4*i if sailing else -99],
                onGround=not sailing, inWater=False, vehicleObserved=True,
                vehicle="minecraft:oak_boat" if sailing else None, vehicleId=87 if sailing else None,
                vehicleYaw=180 if sailing else None, boat=dict(phase="Sail" if sailing else "Idle",
                outcome="crossing" if sailing else "landed", id=87, active=sailing, returning=False))


class CourseTests(unittest.TestCase):
    def test_mount_and_far_bank(self):
        crossing = lab.Crossing()
        for i in range(19):
            self.assertEqual(crossing.observe(sample(i)), i == 18)
        self.assertEqual(crossing.crossed["northBlocks"], 64)

    def test_refuses_discontinuous_crossing_or_bad_dismount(self):
        for index, patch_row in [
                (8, dict(vehicleObserved=False)), (8, dict(vehicleId=42)),
                (8, dict(vehicle="minecraft:birch_boat")), (8, dict(elapsed=8)),
                (8, dict(player=[80, 169.5, -59])), (17, dict(inWater=True)),
                (17, dict(player=[10, 170, -97])), (17, dict(onGround=False)),
                (17, dict(vehicleId=87)), (17, dict(boat=dict(sample(17)["boat"], id=90))),
                (17, dict(boat=dict(sample(17)["boat"], outcome="missed_landing")))]:
            crossing = lab.Crossing()
            for i in range(19):
                row = sample(i)
                if i == index:
                    row.update(patch_row)
                self.assertFalse(crossing.observe(row), patch_row)

    def test_setup_bounds_kit_and_failure(self):
        for text in lab.FILLS:
            coords = list(map(int, text.split()[1:7]))
            self.assertLessEqual(math.prod(1+abs(a-b) for a, b in zip(coords, coords[3:])), 32768)
        self.assertEqual(lab.Course.kit, dict(eye.KIT, oak_boat=1))
        self.assertTrue(lab.Course.header["supplied"])
        self.assertFalse(lab.Course.header["creditsEligible"])
        trial = lab.Course(None, None, lab.SEED)
        trial.guard = Mock(return_value=dict(gamemode="spectator"))
        trial.control = Mock(return_value=dict(chat=["Unloaded region"]))
        with patch.object(eye.Trial, "setup") as setup, self.assertRaisesRegex(RuntimeError, "Unloaded"):
            trial.setup()
        setup.assert_called_once()
        trial.seed += 1
        with self.assertRaisesRegex(RuntimeError, "seed"):
            trial.setup()

    def simulate(self, tamper=False, deny=False):
        trial = lab.Course(None, None, lab.SEED)
        trial.epoch = "session"
        trial.origin = lab.START
        self.active = False
        self.frame = -1
        self.lane = -1
        self.clock = 0
        self.events = []
        self.queries = []

        def native(tool, **args):
            if tool == "agent.campaign_start":
                self.assertEqual(args, dict(goal="dragon", sightLimitedStronghold=True,
                                            allowBreak=False, allowPlace=True))
                self.active = True
            elif tool == "agent.campaign_cancel":
                self.active = False
                self.events.append("cancel")
            elif tool == "game.get_state":
                self.assertTrue(self.active)
                self.clock += .5
                self.frame += 1
                state = dict(instance=eye.NAME, inWorld=True, dead=False, creative=False,
                             health=20, dimension=eye.OVERWORLD, navigation="moving")
                if self.frame < 4:
                    return dict(state, position=list(lab.START), entities=[dict(
                        id=1+self.frame//2, type="eye_of_ender", pos=[7, 175, -3*self.frame])])
                self.lane += 1
                row = sample(self.lane)
                return dict(state, position=row["player"], onGround=row["onGround"])
            elif tool == "agent.campaign_status":
                return dict(active=self.active, boat=sample(self.lane)["boat"],
                            stronghold=dict(readings=2, uncertainty=1.,
                                            target=[-336, -1376] if self.frame >= 3 else None))
            elif tool == "mineagent.bridge_status":
                row = sample(self.lane)
                return dict(epoch="session", instance=eye.NAME, inWorld=True,
                            adapter=dict(motion="ground=true water=false", **{
                                k: row[k] for k in ("vehicle", "vehicleObserved", "vehicleId", "vehicleYaw")}))
            elif tool != "baritone.get_status":
                self.fail(tool)
            return {}

        def control(op, *args, **kwargs):
            if op in ("input-log", "events"):
                if tamper and not self.active and self.frame > 0 and op == "events":
                    return dict(last=1, events=[dict(seq=1, event="user-input")])
                return dict(last=0, events=[])
            self.assertFalse(self.active)
            self.assertEqual(op, "command")
            text = args[0]
            self.queries.append(text)
            if text.startswith("execute if block"):
                return dict(chat=["Test failed" if deny else "Test passed"])
            if text.startswith("execute if entity"):
                return dict(chat=["Test passed. Count: 1"])
            self.assertEqual(text, eye.locate_command(lab.START))
            return dict(chat=["The nearest minecraft:stronghold is at [-336, ~, -1376] (1419 blocks away)"])

        trial.native = native
        trial.control = control
        trial.guard = lambda: dict(screen="playing", gamemode="survival",
                                  player=dict(health=20, position=[10, 170, -99], flying=False))
        with patch.object(eye, "verify_save"), patch.object(eye.time, "sleep"), \
                patch.object(eye.time, "monotonic", side_effect=lambda: self.clock), \
                patch.object(eye, "emit", side_effect=lambda event, **kw: self.events.append(event)):
            return trial.measure(150, reach=True)

    def test_native_solver_cancels_before_reference(self):
        self.assertEqual(self.simulate(), 0.)
        self.assertIn("frozen", self.events)
        self.assertEqual(self.events[-5:], ["cancel", "stopped", "bank_check", "bank_check", "score"])
        self.assertEqual(len(self.queries), 3)

    def test_reject_external_input_or_negative_server_check(self):
        with self.assertRaisesRegex(RuntimeError, "Interrupted"):
            self.simulate(tamper=True)
        self.assertFalse(self.active)
        self.assertEqual(self.queries, [])
        with self.assertRaisesRegex(RuntimeError, "Server rejected"):
            self.simulate(deny=True)
        self.assertEqual(len(self.queries), 1)
        self.assertNotIn("score", self.events)


if __name__ == "__main__":
    unittest.main()
