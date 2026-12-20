import unittest
from unittest.mock import patch

from credits import StallRecorder


class StallTests(unittest.TestCase):
    def setUp(self):
        self.recorder = StallRecorder()

    def sample(self, tick, pos=1, count=1, combat="idle", steps=1):
        return self.recorder.observe(
            dict(player=dict(block_pos=[pos, 70, 0]), dimension="nether", screen="playing"),
            dict(tick=tick, combat=combat), dict(active=True, complete=False, steps=steps),
            {"ore": count})

    @patch("credits.native", return_value={"saved": "private"})
    def test_bounded_once_per_stall(self, call):
        for i in range(5):
            self.assertIsNone(self.sample(100, i))
            self.assertIsNone(self.sample(3099, i))
            self.assertIs(self.sample(3100, i), True if i < 3 else None)
            self.assertIsNone(self.sample(8000, i))
        self.assertEqual(call.call_count, 3)
        call.assert_called_with("mineagent.incident_save", reason="stationary-campaign")

    @patch("credits.native", side_effect=RuntimeError("unavailable"))
    def test_reset_and_recorder_failure(self, call):
        for tick, kwargs in [(10, {}), (3010, {"count": 2}), (6010, {"steps": 2}),
                             (9010, {"combat": "fighting"}), (12100, {}), (100, {})]:
            self.assertIsNone(self.sample(tick, **kwargs))
        self.assertIs(self.sample(3100), False)
        self.assertIsNone(self.sample(8100))
        self.assertEqual(call.call_count, 1)
