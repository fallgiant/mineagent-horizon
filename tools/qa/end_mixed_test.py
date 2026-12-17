"""Offline cold-start mixed combat receipts, isolated from pure cycle scoring."""
import unittest
from unittest.mock import patch

import dimension_lab as lab
import dimension_lab_test as harness
import end_fallback
from end_fallback_test import evidence


def mixed_rows(later=False):
    rows = evidence()
    opening, result, trace, server = rows[0], rows[-4], rows[-3]['trace'], rows[-2]
    del opening['warmStart'], opening['elevatedRequested']
    opening['mixedFight'] = True
    trace.insert(0, dict(tick=0, hp=None, boss=None, dying=0, beds=None, phase=None))
    result.update(island=True, exitSeen=True, dragonHpRange=[0, 200])
    if later:
        # The same dragon returns after the first closed approach.
        trace[10].update(phase=3, beds=[[0, 63, 3], [1, 63, 3]])
        trace[11].update(phase=6)
        for r in trace[11:]:
            if r['hp']:
                r['hp'] = 130
        for r in rows:
            if r['event'] == 'sample' and r['seconds'] >= 3:
                r['beds'] = 4
        result['campaign']['dragonCycle']['laterPerch'] = dict(priorUses=1, priorUnfired=0, placed=1, uses=1)
        server['beds'] = 4
    return rows


class MixedFight(unittest.TestCase):
    def test_supplied_mixed_requires_separate_live_and_persisted_audits(self):
        for later in (True, False):
            rows = mixed_rows(later)
            with patch.object(lab, 'saved_cycle', return_value=dict(dragonKilled=True, seenCredits=True)) as save:
                stream = harness.DimensionTests().simulate('cycle', events=rows, iron=True, mixed=True)
            self.assertEqual([c.args[1] for c in save.call_args_list], [False, True])
            metrics, audit, verdict = stream[-3:]
            self.assertEqual(metrics['event'], 'mixed_metrics')
            self.assertEqual(metrics['laterBeds'], int(later))
            self.assertEqual(metrics['bedHitTick'], 9)
            self.assertGreater(metrics['afterClearDamage'], 0)
            self.assertEqual(audit['event'], 'mixed_audit')
            self.assertTrue(verdict['passed'] and verdict['requireMixed'])
            self.assertEqual(verdict['outcome'], 'supplied_mixed_win')
            self.assertTrue(all(r['supplied'] and not r['creditsEligible'] for r in stream))
            with self.assertRaises(RuntimeError):
                lab.verify_cycle(rows, 'session')
            with self.assertRaises(RuntimeError):
                end_fallback.measure(rows)

    def test_cloud_loss_debits_stock_without_counting_as_a_hit(self):
        rows = mixed_rows(True)
        for r in rows:
            if r["event"] == "sample" and r["dragonCycle"]["terminal"]:
                r["dragonCycle"]["placed"] = 2
                r["beds"] -= 1
        rows[-2]["beds"] -= 1
        state = rows[-4]["campaign"]["dragonCycle"]
        state["placed"] = 2
        later = state["laterPerch"]
        later["priorUnfired"] = 1
        self.assertEqual(end_fallback.measure(rows, mixed=True)["laterBeds"], 1)
        for changes in (dict(priorUnfired=0, priorUses=2), dict(priorUnfired=True),
                        dict(priorUnfired=2), dict(uses=2), dict(placed=2)):
            state["laterPerch"] = dict(later, **changes)
            with self.subTest(changes=changes), self.assertRaises(RuntimeError):
                end_fallback.measure(rows, mixed=True)

    def test_missing_receipts_fail_closed(self):
        for case in ('old_log', 'bed_only', 'boss', 'gap', 'unloaded', 'death', 'input',
                     'replenish', 'unknown_bed', 'no_exit', 'server', 'no_ammo', 'no_post_hit'):
            rows = mixed_rows(True)
            result, trace, server = rows[-4], rows[-3]['trace'], rows[-2]
            if case == 'old_log': del rows[0]['mixedFight']
            if case == 'bed_only': result['clearedCaps'] = []
            if case == 'boss': trace[1]['boss'] += 3
            if case == 'gap':
                for row in trace[3:]: row['tick'] += 6
            if case == 'unloaded': trace[3]['beds'] = None
            if case == 'death':
                for row in trace: row['dying'] = 0
            if case == 'input': result['inputSeq'] += 1
            if case == 'replenish': rows[6]['beds'] = 3
            if case == 'unknown_bed': del result['campaign']['dragonCycle']['laterPerch']
            if case == 'no_exit': result['exitSeen'] = False
            if case == 'server': server['absent'] = []
            if case == 'no_ammo': del rows[3]
            if case == 'no_post_hit': rows[8]['targetId'] = None
            with self.subTest(case=case), self.assertRaises(RuntimeError):
                metrics = end_fallback.measure(rows, mixed=True)
                lab.verify_fallback(rows, 'session', metrics, mixed=True)

    def test_preflight_and_shutdown_cannot_be_bypassed(self):
        self.assertFalse(lab.valid_duration('cycle', 1500))
        self.assertTrue(lab.valid_duration('cycle', 1500, True))
        self.assertFalse(lab.valid_duration('cycle', 1501, True))
        for key in ('warm_start', 'require_fallback', 'elevated', 'stop_failed_cycle', 'iron_kit', 'suite'):
            args = dict(suite='cycle', require_mixed=True, iron_kit=True)
            args[key] = 'end' if key == 'suite' else key != 'iron_kit'
            with self.assertRaisesRegex(RuntimeError, 'require-mixed'):
                lab.run('version', lambda: False, **args)
        with patch.object(lab, 'saved_cycle', side_effect=[{}, RuntimeError('unsaved')]), \
                self.assertRaisesRegex(RuntimeError, 'unsaved'):
            harness.DimensionTests().simulate('cycle', events=mixed_rows(), iron=True, mixed=True)
        with patch.object(lab, 'saved_cycle', return_value={}), self.assertRaisesRegex(RuntimeError, 'Unclean'):
            harness.DimensionTests().simulate('cycle', events=mixed_rows(), iron=True, mixed=True, exit_code=1)
