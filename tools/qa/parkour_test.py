"""Replay observed FleetLab landings offline. No client or game control."""
import time
import unittest
from unittest.mock import patch

import parkour as p


def sample(tick, airborne=False, x=-30.346, z=.51945):
    return tick, dict(tick=tick, position=[x, p.HEIGHT + (1.2522 if airborne else 0), z],
                      block_pos=[int(x//1), p.HEIGHT + int(airborne), int(z//1)],
                      health=20, effects=False, velocity=[0, 0, .03], on_ground=not airborne)


class LandingTests(unittest.TestCase):
    def setUp(self):
        self.log = dict(target=[p.X, p.HEIGHT, p.Z], sampleSource="game_tick", landings=[],
                        lowHealth=20, peakAirOffset=0, peakSideSpeed=0, maxSampleGap=0,
                        longestHoldTicks=0, maxBatch=0)
        self.capture = dict(course=[], instance=p.INSTANCE, inWorld=True, epoch="session")
        self.frames = [sample(i, airborne=i<18) for i in range(7, 27)]

    def observe(self, frames):
        p.observe_jumps(self.log, 0, [(0, 0)], time.monotonic(), frames)

    def test_five_ticks_per_render_still_requires_every_tick(self):
        batches = [dict(self.capture, course=[row for _, row in self.frames[i:i+5]])
                   for i in range(0, len(self.frames), 5)]
        with patch.object(p, "call", side_effect=batches):
            self.observe(p.movement_samples(self.log, {}, self.capture, time.monotonic()))
        self.assertEqual(self.log["maxBatch"], 5)
        self.assertEqual(self.log["maxSampleGap"], 1)
        self.assertEqual(self.log["landings"][0]["peakHeight"], 1.2522)
        self.assertEqual(self.log["landings"][0]["airborneTicks"], 11)
        self.assertEqual([r["tick"] for r in self.log["hold"]], list(range(18, 27)))

    def test_missing_one_sample_or_duplicate_cannot_pass(self):
        with self.assertRaisesRegex(RuntimeError, "longest observed 7"):
            self.observe(self.frames[:-1] + [self.frames[-2]])
        self.assertNotIn("hold", self.log)

    def test_native_gaps_fail_even_if_more_samples_arrive(self):
        with self.assertRaisesRegex(RuntimeError, "missing game ticks"):
            self.observe(self.frames[:13]+self.frames[14:] + [sample(i) for i in range(27, 40)])

    def test_older_rendered_state_does_not_interpolate(self):
        self.log["sampleSource"] = "control_state"
        with self.assertRaisesRegex(RuntimeError, "largest gap 5"):
            self.observe(self.frames[:12] + [sample(i) for i in range(23, 244, 5)])

    def test_after_gap_requires_fresh_nine_samples(self):
        self.log["sampleSource"] = "control_state"
        self.observe(self.frames[:14]+[sample(i) for i in range(25, 34)])
        self.assertEqual(self.log["hold"][0]["tick"], 25)

    def test_session_change_and_overflow_never_fall_back(self):
        for change in (dict(epoch="other"), dict(course=None), dict(inWorld=False)):
            with patch.object(p, "call", return_value=dict(self.capture, **change)), \
                    patch.object(p, "ctl") as ctl, self.assertRaises(RuntimeError):
                next(p.movement_samples(self.log, {}, self.capture, time.monotonic()))
            ctl.assert_not_called()

    def test_hidden_mid_batch_damage_or_jump_fails(self):
        for change in (dict(health=19), dict(effects=True), dict(on_ground=False)):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.log["landings"] = []
                rows = list(self.frames)
                rows[14] = (21, dict(rows[14][1], **change))
                self.observe(rows)


if __name__ == "__main__":
    unittest.main()
