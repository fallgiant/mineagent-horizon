"""Synthetic cycle snapshots only. No game or controller imports."""
import json
from pathlib import Path
import tempfile
import unittest

from cycle_review import load, review, site


def trial():
    beds = [[-4, 63, 0], [-3, 63, 0]]
    trace = [dict(tick=t, boss=10, phase=3 if t < 10 else 6,
                  beds=beds if 3 <= t < 14 else [], hp=200 if t < 14 else 157)
             for t in range(16)]
    parts = {name:dict(id=11+i, pos=[-3.5+i,66,.5], velocity=[0,-.1,0],
                       alive=True, hostile=not i, health=200)
             for i,name in enumerate(('head','neck'))}
    samples = [dict(requestTick=t, observedByTick=t+2, boss=10, phase=trace[t]['phase'],
                    pos=[-1.5,62,.5], grounded=True, parts=parts, aimedBlock=beds[1],
                    observedBeds=trace[t]['beds']) for t in (0,6,9,11,12)]
    return dict(event='cycle_trace', trace=trace, opportunities=dict(samples=samples, readFailures=1),
                supplied=True, creditsEligible=False)


class Replay(unittest.TestCase):
    def test_phase_boundaries_and_lag(self):
        report = review(trial(), True)
        self.assertEqual(report['lagTicks'], dict(min=2, median=2, max=2))
        self.assertEqual(report['placements'][0]['hpDelta'], -43)
        self.assertEqual(report['placements'][0]['firstAbsent'], 14)
        self.assertEqual(report['exclusions'], {'phaseChangeOrGap':1, 'bedChangeOrUnseen':1})
        self.assertEqual(report['windows']['landing']['counts']['beforePlacementGeometry'], 1)
        for group in ('landing', 'perch'):
            w = report['windows'][group]
            self.assertEqual(w['counts']['useGeometry'], 1)
            self.assertEqual(w['firstUseGeometry']['playerDistance'], 2.5)
        self.assertTrue(report['diagnosticOnly'])
        self.assertFalse(report['creditsEligible'])

    def test_no_inference_on_missing_reads(self):
        e = trial()
        samples = e['opportunities']['samples']
        samples[1]['observedByTick'] = None
        samples[3]['parts'] = {}
        report = review(e)
        self.assertEqual(report['exclusions']['missingOrInvalidBracket'], 1)
        self.assertEqual(report['exclusions']['missingOrInvalidParts'], 1)
        self.assertIsNone(report['windows']['perch']['firstUseGeometry'])
        del e['opportunities']
        self.assertFalse(review(e)['opportunitiesRecorded'])

    def test_scope_and_clock(self):
        for attr in (dict(supplied=False), dict(creditsEligible=True), dict(suite='end')):
            with self.assertRaises(ValueError):
                review(dict(trial(), **attr))
        e = trial()
        e['trace'][6]['tick'] = 0
        with self.assertRaises(ValueError):
            review(e)

    def test_single_trace(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/'trial.jsonl'
            path.write_text('{}\n')
            with self.assertRaises(ValueError):
                load(path)
            path.write_text(json.dumps(trial())+'\n')
            self.assertEqual(load(path), trial())
            path.write_text(path.read_text()*2)
            with self.assertRaises(ValueError):
                load(path)

    def test_outward_corner_site_in_either_order(self):
        for dx, dz in ((1,0), (-1,0), (0,1), (0,-1)):
            for sign in (-1, 1):
                foot = [2*(dx-sign*dz), 63, 2*(dz+sign*dx)]
                head = [foot[0]+dx, 63, foot[2]+dz]
                self.assertEqual(site([foot, head]), (foot, head))
                self.assertEqual(site([head, foot]), (foot, head))

    def test_ambiguous_or_partial_beds(self):
        for beds in (None, [], [[0,1,3]], [[0,1,3],[0,2,4]], [[0,1,3],[1,1,3]]):
            self.assertIsNone(site(beds))
