import unittest

import edge_pace


def run():
    frame = [[i, 0, 0] for i in range(10)]
    rows = [dict(event="shore", seconds=i, cooled=frame[:i]+[[99, 0, 0]]) for i in range(11)]
    rows.append(dict(event="verdict", passed=True, version="test", frame=frame,
                     firstWaterSeconds=.5, ignitionSeconds=12, entrySeconds=16))
    return rows


class Pace(unittest.TestCase):
    def test_counts_frame_not_extra_cooling(self):
        result = edge_pace.report(run())
        self.assertEqual(result["seconds"]["firstFrameBlock"], .5)
        self.assertEqual(result["seconds"]["blocks2to9"], 8)
        self.assertEqual(sum(result["seconds"].values()), 16)
        self.assertIsNone(result["firstLavaThroughNinthCastTicks"])

    def test_requires_success_and_complete_frame(self):
        rows = run()
        for invalid in (rows[:-1], rows[:-2]+rows[-1:], rows+rows,
                        rows[:-1]+[dict(rows[-1], passed=False)],
                        rows[:-1]+[dict(rows[-1], ignitionSeconds=8)]):
            with self.assertRaises(ValueError):
                edge_pace.report(invalid)

    def test_merges_overlapping_trace_and_detects_missing_clicks(self):
        kinds = (["water_bucket", "recoverWater", "water_bucket"] +
                 ["collectLava", "cast"]*8 + ["collectLava"]*2 +
                 ["cast", "recoverWater", "water_bucket", "cast", "recoverWater", "ignite"])
        clicks = [dict(kind=k, tick=i*10, observedTick=i*10+3,
                       confirmed=True, feet=[i, 0, 0]) for i, k in enumerate(kinds)]
        windows = [dict(compactEdgeTrace=dict(clicks=clicks[i:i+3])) for i in range(len(kinds))]
        self.assertEqual(edge_pace.click_gaps(windows),
                         dict(moved=18*7, stationary=0, confirmation=19*3))
        self.assertIsNone(edge_pace.click_gaps(windows[:7]+windows[11:]))
