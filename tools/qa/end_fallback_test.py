"""Offline fallback evidence and full disposable-wrapper simulations."""
import unittest
from unittest.mock import patch

import dimension_lab as lab
import dimension_lab_test as harness
import end_fallback


def evidence(melee=False):
    opening, win, result, witness, server, restored = harness.iron_rows()
    opening.update(elevatedRequested=True, warmStart=dict(inputSeq=36, seconds=5, samples=[
        dict(boss=51, hp=200, phase=0, tick=1, chunks=370)]))
    state = dict(terminal=True, status='budget', uses=1, placed=1, confirmed=1, arrowsSpent=1 if melee else 2)
    request = dict(tick=29, stock=192, cap=[-34,85,24], entityId=291)
    loc = [-33.5,86.,24.5]
    def sample(tick, arrows, target=None):
        return dict(event='sample', screen='playing', dimension=lab.end_arena.END, seconds=tick/20,
                    dragonCycle=dict(state, crystalRequest=request if tick>29 else None),
                    dragon=dict(id=51,health=160), arrows=arrows, beds=5,
                    attacks=int(target is not None), targetId=target,
                    crystals={'291':loc} if tick<61 else {}, observations=dict(clientTick=tick))
    loss = lambda t,n: dict(event='cycle_ammo_loss',seconds=t/20,lost=1,arrowsSpent=n)
    clear = dict(event='cleared_cap',seconds=61/20,crystal=291,pos=loc)
    samples = [sample(8,192),sample(21,192),loss(41,1),sample(41,191),clear,sample(61,191)]
    samples[0]['dragonCycle'].update(terminal=False, status='placed')
    if melee:
        samples.append(sample(81,191,52))
    else:
        samples.extend([loss(81,2),sample(81,190,52)])
    arrows = samples[-1]['arrows']
    win.update(sample(101,arrows))
    win.update(screen='win', dragon={})
    witness['trace'] = [dict(tick=t,boss=51,hp=200 if t<9 else 160 if t<77 else 0,
        phase=3 if t<9 else 0 if t<77 else 9,dying=int(t>=77),y=64,
        beds=[[-1,66,0],[0,66,0]] if t<9 else []) for t in range(1,82,4)]
    result.update(initialInputSeq=36,inputSeq=36,clearedCaps=[291])
    result['campaign']['dragonCycle']=state
    server.update(spectatorProbe=True,crystals=['Test passed. Count: 9'],beds=5)
    return [opening,*samples,win,result,witness,server,restored]


class Fallback(unittest.TestCase):
    def test_full_recovery_requires_clean_disposal_and_separate_verdict(self):
        for melee in (False,True):
            rows=evidence(melee)
            with patch.object(lab,'saved_cycle',return_value=dict(dragonKilled=True,seenCredits=True)) as save:
                stream=harness.DimensionTests().simulate('cycle',events=rows,iron=True,elevated=True,
                                                         warm=True,fallback=True)
                self.assertEqual([c.args[1] for c in save.call_args_list],[False,True])
                metrics,audit,verdict=stream[-3:]
                self.assertEqual(metrics['event'],'fallback_metrics')
                self.assertEqual(metrics['afterClearDamage'],160)
                self.assertEqual(metrics['evidence'],'dragon_melee' if melee else 'dragon_ammo_loss')
                self.assertEqual(audit['event'],'fallback_audit')
                self.assertTrue(verdict['requireFallback'] and verdict['passed'])
                self.assertEqual(verdict['outcome'],'supplied_fallback_win')
                self.assertTrue(all(r['supplied'] and not r['creditsEligible'] for r in stream))
            with self.assertRaises(RuntimeError):
                lab.verify_cycle(rows,'session')

    def test_unexpected_bed_win_saved_but_fails_fallback(self):
        rows=harness.iron_rows(True)
        rows[0].update(elevatedRequested=True, warmStart=evidence()[0]["warmStart"])
        for r in rows[-3]["trace"]:
            r["tick"]+=1
        rows[-4].update(initialInputSeq=36,inputSeq=36)
        state=dict(rows[-4]["campaign"]["dragonCycle"],terminal=True,status="window_closed")
        rows[1].update(observations=dict(clientTick=48),dragonCycle=state,
                       seconds=2.4,arrows=192,dragon=dict(id=51,health=0))
        with patch.object(lab,"saved_cycle",return_value=dict(dragonKilled=True,seenCredits=True)) as save, \
                patch.object(lab,"emit") as emit:
            with self.assertRaisesRegex(RuntimeError,"Fallback not verified: zero_cycle"):
                harness.DimensionTests().simulate("cycle",events=rows,iron=True,elevated=True,
                                                  warm=True,fallback=True)
            self.assertEqual([c.args[1] for c in save.call_args_list],[False,True])
            self.assertEqual(emit.call_args.args[0]["event"],"fallback_audit")
            self.assertEqual(emit.call_args.args[0]["outcome"],"zero_cycle")
            self.assertFalse(any(c.args[0]["event"]=="verdict" for c in emit.call_args_list))

    def test_no_early_stop_or_wrong_kit(self):
        with patch.object(lab.course,'build') as build:
            for arg in ('warm_start','iron_kit','elevated','stop_failed_cycle','suite'):
                args=dict(suite='cycle',warm_start=True,iron_kit=True,elevated=True,require_fallback=True)
                args[arg]='end' if arg=='suite' else arg=='stop_failed_cycle'
                with self.assertRaisesRegex(RuntimeError,'require-fallback'):
                    lab.run('version',lambda:False,**args)
            build.assert_not_called()

    def test_reject_requests_without_confirmed_damage_or_clearance(self):
        for case in ('no_beds','bad_pair','resume','no_terminal','no_loss','old','wrong_cap','stale',
                     'visible','wrong_drop','no_clear','server','boss','gap','no_damage','other_mob','unrelated_arrow',
                     'no_win','no_save','no_warm','deadline'):
            rows=evidence(case=='other_mob')
            trace=rows[-3]['trace']
            if case=='no_beds':
                for r in trace: r['beds']=[]
            if case=='bad_pair':
                for r in trace:
                    if r['beds']: r['beds'][0][1]+=1
            if case=='resume':rows[6]['dragonCycle']['uses']=2
            if case=='no_terminal':
                for r in rows:
                    if r['event']=='sample':r['dragonCycle']['terminal']=False
            if case=='no_loss':del rows[3]
            if case=='old':rows[4]['dragonCycle']['crystalRequest']['tick']=20
            if case=='wrong_cap':rows[4]['dragonCycle']['crystalRequest']['cap'][0]=0
            if case=='stale':rows[6]['observations']['clientTick']=180
            if case=='visible':rows[6]['crystals']=rows[4]['crystals']
            if case=='wrong_drop':rows[5]['crystal']=222
            if case=='no_clear':rows[-4]['clearedCaps']=[]
            if case=='server':rows[-2]['crystals']=['Test passed. Count: 10']
            if case=='boss':trace[-1]['boss']=61
            if case=='gap':trace[-2]['tick']+=8;trace[-1]['tick']+=8
            if case=='no_damage':
                for r in trace[2:]:r['hp']=160
            if case=='other_mob':rows[7]['targetId']=99
            if case=='unrelated_arrow':rows[8]['targetId']=99
            if case=='no_win':rows[-5]['screen']='playing'
            if case=='no_save':rows[-2]['absent']=['Test failed']
            if case=='no_warm':del rows[0]['warmStart']
            if case=='deadline':rows[-4]['cycleFailure']='budget'
            with self.subTest(case=case),self.assertRaises(RuntimeError):
                lab.verify_fallback(rows,'session',end_fallback.measure(rows))
