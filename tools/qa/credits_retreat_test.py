import unittest

import credits


class CampaignBudget(unittest.TestCase):
    def test_long_trials_allow_time_for_short_endgame_handoffs(self):
        self.assertEqual(credits.campaign_attempts(190), 2048)
        self.assertEqual(credits.campaign_attempts(14400), 7200)
        self.assertEqual(credits.campaign_attempts(21600), 10000)


class RetreatEvidence(unittest.TestCase):
    def test_distant_shooters_are_separate_and_bounded(self):
        observed = dict(entities=[dict(type="minecraft:skeleton", distance=d, hostile=True,
                                       customName="hidden") for d in (25, 24, 19, 16, None)]
                        + [dict(type="zombie", distance=18, hostile=True)])
        self.assertEqual(credits.retreat_telemetry(observed, {}), {})
        row = credits.retreat_telemetry(observed, dict(retreat=dict(index=2, debug="hidden")))
        self.assertEqual(row["retreat"], dict(index=2))
        self.assertEqual([e["distance"] for e in row["distantShooters"]], [19, 24])
        self.assertNotIn("hidden", str(row))
        observed["entities"] *= 10
        self.assertEqual(len(credits.retreat_telemetry(observed, dict(retreat={}))["distantShooters"]), 8)
