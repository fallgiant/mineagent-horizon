import unittest

from cast_pace import medians, reports, summarize


def trial(axis=0, passed=True):
    def pos(i, h):
        return [4, h, i] if axis else [i, h, 4]

    gate = [pos(i, h) for i in range(2) for h in range(3)]
    frame = [pos(i, h) for i in (-1, 2) for h in range(3)]
    frame.extend(pos(i, h) for i in (0, 1) for h in (-1, 3))
    supports = [pos(i, -1) for i in (-1, 2)]

    def shore(t, count, wet=True, held=False, lit=False):
        return dict(event="shore", tick=t, gate=gate if lit else [], water=[pos(0, 0)] if wet else [],
                    items={"water_bucket": int(held)}, cooled=supports+frame[:count])

    return [
        dict(event="fixture", turn=axis),
        dict(event="sample", tick=100, dim="minecraft:overworld", phase="idle"),
        dict(event="sample", tick=120, dim="minecraft:overworld", phase="speedcasting"),
        shore(140, 0), shore(160, 0, False, True),
        shore(200, 1), shore(240, 6), shore(300, 9),
        shore(320, 9, True, True), shore(360, 9, False, True),
        shore(400, 10), shore(420, 10, True, True), shore(440, 10, False, True),
        shore(460, 10, False, True, True),
        dict(event="sample", tick=560, dim="minecraft:the_nether", phase="mission"),
        dict(event="verdict", passed=passed, version="A", reason=None if passed else "route"),
    ]


class CastPace(unittest.TestCase):
    def test_frame_excludes_supports_in_both_orientations(self):
        for axis in (0, 1):
            r = summarize(trial(axis))
            self.assertTrue(r["diagnosticOnly"])
            self.assertEqual(r["phaseSeconds"], dict(
                setupAndTravel=1, initialCooling=2, scaffoldAndFirstCast=2, firstToSixth=2,
                sixthToNinth=3, lastBlock=5, drainAndIgnite=3, transit=5))
            self.assertEqual(r["detailSeconds"], dict(
                total=23, castingToIgnition=17, firstRunoff=2, finalPour=2,
                secondRunoff=1, dryToIgnition=1))

    def test_failed_crossing_never_joins_passes(self):
        r = summarize(trial(passed=False))
        self.assertIs(r["recordedPass"], False)
        self.assertEqual(r["reason"], "route")
        self.assertEqual(r["detailSeconds"]["total"], 23)
        self.assertEqual(list(medians([r])), [])

    def test_incomplete_trial_and_missing_observations_stay_unknown(self):
        r = summarize(trial()[:10])
        self.assertIsNone(r["recordedPass"])
        self.assertNotIn("lit", r["observedTicks"])
        self.assertIsNone(r["detailSeconds"]["total"])
        r = summarize([x for x in trial() if x.get("tick") not in (160, 360)])
        self.assertIsNone(r["phaseSeconds"]["initialCooling"])
        self.assertIsNone(r["detailSeconds"]["firstRunoff"])
        self.assertEqual(r["phaseSeconds"]["lastBlock"], 5)

    def test_wrong_geometry_never_establishes_ignition(self):
        for key in ("gate", "cooled"):
            rows = trial()
            rows[-3][key][-1] = [200, 15, 80]
            r = summarize(rows)
            self.assertIsNone(r["phaseSeconds"]["transit"])
            self.assertNotIn("lit", r["observedTicks"])

    def test_aggregate_by_build_and_fixture_with_per_metric_counts(self):
        approach = trial()
        approach[0]["case"] = "gully"
        other = trial()
        other[-1]["version"] = "B"
        rows = trial() + [x for x in trial(1) if x.get("tick") != 360]
        runs = list(reports(rows + approach + other + [dict(event="rotation_summary")]))
        stats = list(medians(runs))
        self.assertEqual(len(stats), 3)
        self.assertEqual(stats[0]["recordedPasses"], 2)
        self.assertEqual(stats[0]["nominalSeconds"]["firstRunoff"]["n"], 1)

    def test_malformed_or_reordered_data_is_rejected(self):
        for tick in [True, 4, "200", None]:
            rows = trial()
            rows[5]["tick"] = tick
            with self.assertRaises(ValueError):
                summarize(rows)
        with self.assertRaises(ValueError):
            summarize(trial() + trial())


if __name__ == "__main__":
    unittest.main()
