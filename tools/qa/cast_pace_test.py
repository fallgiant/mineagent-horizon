import unittest

from cast_pace import medians, opening_clicks, reports, summarize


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


def opening(dx=1, dz=0):
    def pos(x,y,z):
        return [x*dx-z*dz, y, x*dz+z*dx]

    def click(kind, tick, target, support, x):
        return dict(kind=kind, tick=tick, observedTick=tick+4, target=target, support=support,
                    confirmed=True, feet=[v+.5 if i!=1 else v for i,v in enumerate(pos(x,1,-1))])

    water=click("water_bucket",246,pos(1,0,0),pos(0,0,0),1)
    water.update(normal=pos(1,0,0),crosshair=water["support"],emptyBefore=1,emptyAfter=2,
                 face={(1,0):"east",(0,1):"south",(-1,0):"west",(0,-1):"north"}[(dx,dz)])
    recover=click("recoverWater",274,pos(1,0,0),None,0)
    recover.update(emptyBefore=2,emptyAfter=1)
    clicks=[water,recover]
    for tick,x,y,z in [(282,1,1,1),(288,0,1,1),(294,0,2,1),(300,0,1,-2),
                        (306,0,2,-2),(320,1,1,-2),(337,0,3,1)]:
        clicks.append(click("cobblestone",tick,pos(x,y,z),pos(x,y-1,z),int(tick>=320)))
    return [dict(compactEdgeTrace=dict(started=205,clicks=clicks))]


class CastPace(unittest.TestCase):
    def test_receipts_use_dispatch_ticks_across_rotations_and_duplicates(self):
        for dx,dz in [(1,0),(0,1),(-1,0),(0,-1)]:
            rows=opening(dx,dz)
            clicks=rows[0]["compactEdgeTrace"]["clicks"]
            pending=dict(clicks[0],confirmed=False)
            r=opening_clicks([dict(compactEdgeTrace=dict(started=205,clicks=[pending]))]+rows*2)
            self.assertIsNone(r["missing"])
            self.assertEqual(r["sixth"]["dispatchTicks"],74)
            self.assertEqual(r["seventh"]["dispatchTicks"],91)
            self.assertEqual(r["sixth"]["stanceChanges"],2)
            self.assertEqual(r["sixth"]["horizontalLowerBound"],2)

    def test_missing_samples_never_shift_scaffold_indices(self):
        for i in range(9):
            rows=opening()
            rows[0]["compactEdgeTrace"]["clicks"][i]["confirmed"]=False
            r=opening_clicks(rows)
            self.assertTrue(r["missing"])
            self.assertEqual(r["sixth"] is None,i<8)
            self.assertIsNone(r["seventh"])
        rows=opening()
        rows[0]["compactEdgeTrace"]["clicks"][2].pop("feet")
        r=opening_clicks(rows)
        self.assertIsNone(r["sixth"]["stanceChanges"])
        self.assertIsNone(r["sixth"]["horizontalLowerBound"])
        self.assertEqual(r["sixth"]["dispatchTicks"],74)

    def test_unrelated_receipts_and_campaign_restarts_cannot_complete_a_chain(self):
        rows=opening()
        clicks=rows[0]["compactEdgeTrace"]["clicks"]
        self.assertIsNone(opening_clicks([dict(compactEdgeTrace=dict(started=1,clicks=clicks[:4])),
                                        dict(compactEdgeTrace=dict(started=2,clicks=clicks[4:]))])["sixth"])
        clicks[3]["target"]=[0,99,0]
        self.assertEqual(opening_clicks(rows)["missing"],"scaffold 2 receipt")
        clicks[1]["emptyAfter"]=2
        self.assertEqual(opening_clicks(rows)["missing"],"water bucket delta")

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
