"""Replay the independent verdicts of redacted supplied End trials offline."""
import json
from pathlib import Path
import unittest

import dimension_lab
import dragon_report


class EndArchive(unittest.TestCase):
    def test_supplied_kill_does_not_bridge_an_unobserved_turn(self):
        path = Path(__file__).resolve().parents[2] / 'docs/results/dragon/v140-supplied-win-gap.jsonl'
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        self.assertTrue(all(r['supplied'] and not r['creditsEligible'] for r in rows))
        win, result, evidence, server, restored, audit = rows[-6:]
        self.assertEqual((win['screen'], win['hp'], win['seconds']), ('win', 20, 118.41))
        self.assertEqual(result['initialInputSeq'], result['inputSeq'])
        self.assertTrue(audit['dragonKilled'] and audit['seenCredits'])
        self.assertEqual((server['crystals'], server['beds']), (['Test passed. Count: 10'], 1))
        self.assertEqual(restored['dimension'], dimension_lab.OVERWORLD)
        report = result['campaign']['dragonCycle']
        self.assertEqual((report['confirmed'], report['beforePerch'], report['bossDamage']), (5, 5, 212))
        tracking = dragon_report.tracking(evidence['trace'])
        self.assertEqual(tracking['gaps'], [dict(after=1340, before=1375, ticks=35)])
        self.assertTrue(any(1340 < s['tick'] < 1375 and s['hp'] is None for s in evidence['trace']))
        self.assertEqual(tracking['lethalObservation'], 'boss_zero_hp')
        self.assertEqual(dimension_lab.verify_cycle(rows[:-1], rows[0]['epoch']), audit['outcome'])
        self.assertEqual(audit['outcome'], 'observation_gap')

    def test_pre_perch_kill_observed_without_saved_verdict(self):
        path = Path(__file__).resolve().parents[2] / 'docs/results/dragon/v158-supplied-zero-observed.jsonl'
        rows = [json.loads(line) for line in path.read_text().splitlines()]
        self.assertTrue(all(r['supplied'] and not r['creditsEligible'] for r in rows))
        self.assertTrue(rows[0]['requireFallback'])
        self.assertFalse(any(r['event'] in ('verdict', 'cycle_audit', 'fallback_audit') for r in rows))
        win, result, evidence, server, restored = rows[-5:]
        self.assertEqual((win['screen'], win['hp'], win['seconds']), ('win', 20, 206.77))
        self.assertEqual(result['initialInputSeq'], result['inputSeq'])
        self.assertEqual((server['crystals'], server['beds']), (['Test passed. Count: 10'], 0))
        self.assertTrue(all(r['arrows'] == 192 for r in rows if r['event'] == 'sample'))
        self.assertEqual(restored['dimension'], dimension_lab.OVERWORLD)
        report = result['campaign']['dragonCycle']
        self.assertEqual((report['confirmed'], report['beforePerch'], report['bossDamage']), (6, 6, 213))
        tracking = dragon_report.tracking(evidence['trace'])
        self.assertEqual(tracking['gaps'], [])
        self.assertFalse(tracking['perch'])
        self.assertEqual(tracking['lethalObservation'], 'boss_zero_hp')
        self.assertEqual(dimension_lab.verify_cycle(rows, rows[0]['epoch']), 'zero_cycle')
