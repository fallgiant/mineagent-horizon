"""Offline checks for passive supplied-End diagnostics and cleanup ordering."""
import unittest
from unittest.mock import Mock, patch

import end_arena as arena


def damage(hits):
    return dict(ok=True,players=[dict(name='host',hurts=hits,attacks=[dict(target='private')])])


class CycleSetup(unittest.TestCase):
    def test_warm_checkpoint_stops_at_first_threshold_without_control_writes(self):
        def frame(t, n, dragon):
            return dict(dimension=arena.END, creative=False, render_distance=10, ticks=t,
                        server=dict(address='local', players=['owner'], name='owner'),
                        chunks=n, fight=dict(dragon=dragon))
        boss = dict(id=23, health=200, phase=0)
        st = dict(gamemode='survival', dimension=arena.END, screen='playing',
                  player=dict(effects=[], block_pos=[100,49,0], health=20, food=20))
        for final, seq in [(boss,12), (None,12), (boss,13)]:
            replies = [dict(last=12), frame(1,359,None), frame(4,360,final), dict(last=seq)]
            with patch.multiple(arena, ctl=Mock(side_effect=replies), verify=Mock(return_value=st),
                                cmd=Mock(), call=Mock()), patch.object(arena.time,'sleep'):
                if final and seq == 12:
                    receipt = arena.warm_platform('e')
                    self.assertEqual(receipt['inputSeq'],12)
                    self.assertEqual([r['hp'] for r in receipt['samples']], [None,200])
                else:
                    with self.assertRaises(RuntimeError):
                        arena.warm_platform('e')
                self.assertEqual([c.args[0] for c in arena.ctl.call_args_list],
                                 ['input-log','status','status','input-log'])
                arena.cmd.assert_not_called()
                arena.call.assert_not_called()
        with patch.multiple(arena, ctl=Mock(return_value=dict(last=13)), verify=Mock(), call=Mock()):
            with self.assertRaisesRegex(RuntimeError, 'warm handoff'):
                arena.score('e', 90, True, warm_seq=12)
            arena.call.assert_not_called()

    def test_iron_requires_cycle_before_any_control(self):
        with patch.object(arena, 'verify') as verify:
            with self.assertRaisesRegex(RuntimeError, 'requires --bed-cycle'):
                arena.setup('session', iron_kit=True)
            verify.assert_not_called()

    def test_minimal_setup_and_supply_receipts(self):
        with patch.object(arena, 'verify') as verify:
            with self.assertRaisesRegex(RuntimeError, 'requires ordinary End'):
                arena.setup('session', cycle=True, minimal_kit=True)
            verify.assert_not_called()
        inventory = dict(armor=[dict(part=k,item='minecraft:'+v) for k,v in arena.IRON_ARMOR.items()],
                         hotbar=[dict(item='minecraft:'+item,count=n) for item,n in arena.MINIMAL_KIT])
        stock = dict(arena.MINIMAL_KIT, arrow=24, cobblestone=64)
        stock.update(dict.fromkeys(arena.IRON_ARMOR.values(),1))
        state = dict(gamemode='survival', player=dict(health=20, food=20, effects=[], block_pos=[100,49,0]))
        def command(text):
            return dict(ok=True, chat=['The difficulty is Normal' if text=='difficulty' else 'spawn true'])
        with patch.multiple(arena, verify=Mock(return_value=state), cmd=Mock(side_effect=command),
                            expect=Mock(), until=Mock(), server_items=Mock(), emit=Mock(),
                            counts=Mock(return_value=stock), ctl=Mock(return_value=inventory)):
            arena.setup('session', minimal_kit=True)
            self.assertEqual([c.args for c in arena.server_items.call_args_list],
                             [('arrow',24), ('cooked_beef',2), ('cobblestone',64)])
            arena.cmd.assert_any_call('give @s minecraft:arrow 24')
            arena.cmd.assert_any_call('item replace entity @s hotbar.0 with minecraft:stone_axe 1')
            self.assertIs(arena.emit.call_args.kwargs['minimalKit'], True)
            self.assertIs(arena.emit.call_args.kwargs['bedCycle'], False)

    def test_cycle_equipment_and_server_receipt(self):
        for iron, material, beds in ((False, 'diamond', 8), (True, 'iron', 6)):
            armor = {slot:material+'_'+part for slot,part in
                     dict(head='helmet', chest='chestplate', legs='leggings', feet='boots').items()}
            hotbar = [(material+'_sword',1), ('bow',1), (material+'_pickaxe',1), ('water_bucket',1),
                      ('cooked_beef',48), ('cobblestone',64), ('cobblestone',64), ('white_bed',1), ('shield',1)]
            inventory = dict(armor=[dict(part=slot,item='minecraft:'+item) for slot,item in armor.items()],
                             hotbar=[dict(item='minecraft:'+item,count=n) for item,n in hotbar])
            stock = dict(hotbar, white_bed=beds, arrow=192, cobblestone=128)
            stock.update(dict.fromkeys(armor.values(),1))
            state = dict(gamemode='survival', player=dict(health=20, food=20, effects=[], block_pos=[100,49,0]))
            def command(text):
                return dict(ok=True, chat=['The difficulty is Normal' if text=='difficulty' else 'spawn true'])
            with patch.multiple(arena, verify=Mock(return_value=state), cmd=Mock(side_effect=command),
                                expect=Mock(), until=Mock(), server_items=Mock(), emit=Mock(),
                                counts=Mock(return_value=stock), ctl=Mock(return_value=inventory)):
                arena.setup('session', True, iron)
                arena.server_items.assert_called_once_with('white_bed', beds)
                arena.cmd.assert_any_call(f'give @s minecraft:white_bed {beds-1}')
                arena.cmd.assert_any_call(f'item replace entity @s hotbar.0 with minecraft:{material}_sword 1')
                arena.cmd.assert_any_call(f'item replace entity @s armor.chest with minecraft:{material}_chestplate')
                self.assertEqual(arena.emit.call_args.kwargs.get('ironKit', False), iron)
                order = []
                with patch.object(arena, 'damage_baseline', side_effect=lambda e: order.append('drain') or {'epoch':e}), \
                     patch.object(arena, 'warm_platform', side_effect=lambda e: order.append('warm') or {'inputSeq':36}):
                    prepared = arena.setup('session', True, iron, warm_start=True)
                    self.assertEqual(order, ['drain','warm'])
                    self.assertEqual(prepared, ({'inputSeq':36}, {'epoch':'session'}))
                clock = {}
                order.clear()
                speed = dict(rate=100, multiplier=5)
                with patch.object(arena, 'accelerate', side_effect=lambda native: order.append('speed') or speed), \
                     patch.object(arena, 'damage_baseline', side_effect=lambda e: order.append('drain')), \
                     patch.object(arena, 'warm_platform', side_effect=lambda e, scale: order.append(scale)):
                    arena.setup('session', True, iron, warm_start=True, clock=clock)
                    self.assertEqual(order, ['speed', 'drain', 5])
                    self.assertEqual(clock, speed)
                    self.assertEqual(arena.emit.call_args.kwargs['speed'], speed)


class ServerEvidence(unittest.TestCase):
    def test_bounded_poststop_source(self):
        hits=[dict(t=8,source='fall',taken=5),
              dict(t=10,source='dragon_breath',amount=6,taken=6,health=14),
              dict(t=11,source='dragon_breath',amount=6,taken=0,blocked=6),
              dict(t=12,source='magic',taken=3,health=11,extra='private'),
              dict(t=13,source='magic',taken=3)]
        # Saved world age is unrelated to the owner's short damage clock.
        # The last hit also exercises a reset of that clock in the second drain.
        hits[-1]['t']=1
        with patch.object(arena,'ctl',side_effect=[dict(game_time=181871),damage(hits[:1]),
                                                   dict(game_time=183874),damage(hits[1:])]) as ctl:
            data=arena.stopped_hurts(arena.damage_baseline('e'),'e')
        self.assertEqual([c.args for c in ctl.call_args_list],[('simulation',),('hurtlog',)]*2)
        self.assertEqual(data['method'],'paired_drains')
        self.assertEqual([h['t'] for h in data['records']],[10,11,12,1])
        self.assertEqual(data['scope'],'setup_to_stop')
        self.assertEqual(data['takenByType'],dict(dragon_breath=6,magic=6))
        self.assertEqual(data['records'][1]['blocked'],6)
        self.assertNotIn('private',str(data))

    def test_integrated_damage_requires_the_exact_solo_owner_and_epoch(self):
        for case in ('ok','remote','other','multiple','bridge','epoch','instance','offline','extra_body'):
            with self.subTest(case=case):
                owner = 'PrivateFixture'
                data = damage([dict(t=15,source='zombie',taken=3)])
                data['players'][0]['name'] = owner
                server = dict(address='local',name=owner,players=[owner])
                bridge = dict(instance=arena.INSTANCE,epoch='e',player=owner,inWorld=True)
                if case=='other': data['players'][0]['name']='visitor'
                if case=='remote': server['address']='remote'
                if case=='multiple': server['players'].append('second')
                if case=='bridge': bridge['player']='visitor'
                if case=='epoch': bridge['epoch']='new'
                if case=='instance': bridge['instance']='other'
                if case=='offline': bridge['inWorld']=False
                if case=='extra_body': data['players'].append(dict(name='host',hurts=[]))
                with patch.object(arena,'ctl',side_effect=[dict(game_time=20),data,dict(server=server)]), \
                        patch.object(arena,'call',return_value=bridge):
                    result=arena.stopped_hurts(dict(worldTick=10,epoch='e',setup=dict(available=True)),'e')
                self.assertNotIn(owner,str(result))
                self.assertEqual(result['available'],case=='ok')
                if case=='ok':
                    self.assertEqual(result['takenByType'],dict(zombie=3))
                    self.assertEqual(result['scope'],'setup_to_stop')
                    self.assertFalse(result['possiblyTruncated'])
                else:
                    self.assertIn('reason',result)

    def test_missing_clock_and_truncation(self):
        hits=[dict(t=t,source='fall',taken=1) for t in range(64)]
        with patch.object(arena,'ctl',side_effect=[TimeoutError(),damage(hits)]):
            data=arena.stopped_hurts({},'e')
        self.assertEqual(data['scope'],'unbounded_host_buffer')
        self.assertTrue(data['possiblyTruncated'])

    def test_missing_baseline_or_epoch_can_never_prove_no_damage(self):
        for start in [dict(available=False), dict(available=True)]:
            with patch.object(arena,'ctl',side_effect=[dict(game_time=20),damage([])]):
                data=arena.stopped_hurts(dict(epoch='e',setup=start,worldTick=10),
                                         'other' if start['available'] else 'e')
            self.assertEqual(data['scope'],'unbounded_host_buffer')

    def test_malformed_logs_are_optional(self):
        for malformed in (TimeoutError(),{},dict(ok=True,players=[dict(name='guest')]),
                          damage([{}]),damage([dict(t=12,source='magic',taken=float('nan'))])):
            with patch.object(arena,'ctl',side_effect=[dict(game_time=20),malformed]):
                self.assertFalse(arena.stopped_hurts({},'e')['available'])

    def test_pair_of_drains_surrounds_trial_before_respawn(self):
        order=[]
        def ctl(op,**kw):
            order.append(op)
            return damage([]) if op=='hurtlog' else dict(game_time=20)
        def call(tool):
            order.append(tool)
            return dict(active=False)
        def cmd(line):
            return dict(chat=['difficulty peaceful' if line=='difficulty' else 'spawning false'])
        def trial(*args):
            order.append('trial')
            return False
        with patch('sys.argv',['end_arena.py','--epoch','e']), patch.multiple(
                arena, verify=Mock(return_value=dict(gamemode='survival',screen='dead')),
                guard=Mock(return_value=dict(screen='playing',dimension=arena.HOME)),
                ctl=ctl, cmd=cmd, expect=Mock(), setup=Mock(), score=trial, call=call,
                emit=Mock(), until=Mock()):
            self.assertFalse(arena.main())
            self.assertEqual(order,['agent.campaign_status','simulation','hurtlog','trial','agent.campaign_cancel',
                                    'agent.campaign_status','simulation','hurtlog','respawn'])
            self.assertTrue(arena.emit.call_args.kwargs['serverDamage']['available'])


class DragonContactTests(unittest.TestCase):
    def test_order_and_target_are_independent_of_plan_and_client_phase(self):
        contact = arena.DragonContact()
        boss = dict(id=226,phase=3,position=[1,60,1])
        last = dict(next=dict(uuid='227'),lastPlanSnapshot=dict(tick=150))
        rows = [dict(id=226+i,pos=[x,65,0],width=size,height=size,distance=d)
                for i,x,size,d in [(0,1,16,0),(1,3.5,1,3.00001),(2,4,3,2.5),(3,1,5,0)]]
        combat = dict(order=dict(target=dict(entity='228')),targetId=227, rangedReleases=4,
                      dragonContact=dict(tick=154,phase=6,parts=rows,crosshairId=228,reach=3))
        with patch.object(arena,'ctl') as ctl, patch.object(arena,'call') as call, \
                patch.object(arena.time,'monotonic') as clock:
            seen = contact.sample(boss,last,combat)
            self.assertEqual((seen['tick'],seen['planTick'],seen['phase']), (154,150,6))
            self.assertEqual((seen['order'],seen['target'],seen['reference'],seen['picked']),
                             ('neck','head','head','neck'))
            self.assertEqual(seen['head']['id'],227)
            self.assertFalse(seen['head']['withinReach'])
            self.assertTrue(seen['neck']['withinReach'])
            self.assertEqual(seen['neck']['distance'],2.5)
            self.assertEqual(seen['sampledOrderChange'],[None,'neck'])
            self.assertIsNone(contact.sample(boss,last,combat)['sampledOrderChange'])
            self.assertEqual(contact.sample(boss,last,{})['sampledOrderChange'],['neck',None])
            ctl.assert_not_called()
            call.assert_not_called()
            clock.assert_not_called()

    def test_missing_duplicate_wrong_or_malformed_parts_do_not_borrow_boss_geometry(self):
        contact = arena.DragonContact()
        boss = dict(id=226,phase=6,position=[0,65,0])
        row = dict(id=227,pos=[1,65,0],width=1,height=1,distance=0.5)
        for parts in [[],[row,row],[dict(row,id=226)],[dict(row,id=231)]]:
            observed = contact.sample(boss,{},dict(dragonContact=dict(parts=parts,reach=3)))
            self.assertNotIn('head',observed)
            self.assertNotIn('neck',observed)
        for parts in [[None],[dict(id=227)],[dict(row,distance=float('inf'))]]:
            self.assertIsNone(contact.sample(boss,{},dict(dragonContact=dict(parts=parts,reach=3))))
        self.assertIsNone(contact.sample({},None,{}))
        self.assertIsNone(contact.sample(dict(id=226,phase=1),{},{}))


class ClientEvidence(unittest.TestCase):
    def test_no_extra_poll_or_identity_leak(self):
        status=dict(ticks=14, player=dict(position=[0,65,0],velocity=[.5,0,.1],food=10),
                    projectiles=[dict(kind='DragonFireball',position=[0,68,4],id=9),
                                 dict(kind='minecraft:end_crystal',position=[0,65,1])])
        last=dict(lastPlanSnapshot=dict(tick=3),reply=dict(block=[30,64,5],entities=[
            dict(type='minecraft:enderman',id=42,name='private'),dict(type='minecraft:player')]))
        with patch.object(arena,'ctl') as ctl, patch.object(arena,'call') as call:
            info=arena.diagnostics(status,dict(hurt_time=5),last,None)
            ctl.assert_not_called()
            call.assert_not_called()
        self.assertEqual(info['hurtTime'],5)
        self.assertEqual(info['velocity'],[.5,0,.1])
        self.assertEqual([p['distance'] for p in info['dragonFireballs']],[5])
        self.assertEqual(info['cachedPlan']['planTick'],3)
        self.assertNotIn('private',str(info))
        self.assertIsNone(arena.diagnostics({}, {}, {}, None))

    def test_fire_evidence_includes_corner_blast_without_classifying_a_hit(self):
        cells = [[0,62+y,0,'minecraft:bedrock'] for y in range(4)]
        pos = [0.25,62.,-.9]
        self.assertEqual(arena.podium_sites(cells, pos, None)['fire'], [])
        cells += [[2,63,2,'minecraft:fire[age=1]'], [-2,63,3,'minecraft:fire'],
                  [2,63,3,'minecraft:white_bed[part=head]'], [-1,62,2,'minecraft:soul_fire']]
        self.assertEqual(arena.podium_sites(cells, pos, None)['fire'], [[-2,63,3],[2,63,2]])

    def test_podium_geometry_vs_reach(self):
        rock='minecraft:bedrock'
        cells=[[0,64+y,0,rock] for y in range(4)]+[[2,63,0,rock],[3,64,0,rock]]
        def east(pos, pick=None):
            return arena.podium_sites(cells,pos,pick)['orientations']['east']
        self.assertIsNone(arena.podium_sites(cells[1:],[0,0,0],None))
        self.assertEqual(east([-3,64,0]),'clear_out_of_reach')
        self.assertEqual(east([2,64,0]),'clear')
        self.assertEqual(east([2,64,0],[3,64,0]),'clear_aimed_at_support')
        cells.append([4,65,0,'minecraft:white_bed[part=head]'])
        self.assertEqual(east([2,64,0]),'footprint_obstructed')
        cells.append([3,65,0,'minecraft:white_bed[part=foot]'])
        self.assertEqual(east([2,64,0]),'bed_observed')
        cells.append([2,64,0,'minecraft:end_stone'])
        self.assertEqual(east([2,64,0]),'stance_obstructed')


def observed_entity(identifier):
    return dict(type="minecraft:ender_dragon",id=identifier,player=False,alive=True,hostile=identifier==21,
                health=200,pos=[0.5,64.,identifier-19.],velocity=[0.,0.,.2],uuid="private",name="private")


class Capture(unittest.TestCase):
    def setUp(self):
        from concurrent.futures import Future
        self.pool=Mock()
        def submit(fn,tool,**kwargs):
            f=Future()
            if tool=='world.get_nearby_entities':
                f.set_result(dict(entities=[observed_entity(k) for k in range(21,29)]))
            elif tool=='inventory.find':
                f.set_result(dict(count=8,slots=[dict(inventorySlot=i) for i in range(8,16)]))
            else:
                raise AssertionError(tool)
            return f
        self.pool.submit.side_effect=submit
        self.rec=arena.OpportunityRecorder(self.pool)

    def frame(self,tick,phase):
        return dict(dimension=arena.END,creative=False,ticks=tick,selected=9,yaw=0.,pitch=47.,
                    held=dict(item='minecraft:white_bed'),target=dict(pos=[0,62,3]),
                    player=dict(position=[0.5,62,2.5],on_ground=True,velocity=[0.,0.,0.]),
                    fight=dict(dragon=dict(id=20,phase=phase,health=200)),keys=['private'])

    def test_live_pair_and_first_perch_only(self):
        with patch.object(arena.time,'monotonic',side_effect=range(50)):
            for tick,phase in enumerate([0,1,2,3,6,5,4,2,3,6]):
                self.rec.observe(self.frame(tick,phase),[],self.rec.ready())
        info=self.rec.report()
        self.assertEqual([s['phase'] for s in info['samples']],[2,3,6,5])
        self.assertTrue(info['firstWindowClosed'])
        self.assertNotIn('private',str(info))
        row=info['samples'][0]
        self.assertEqual((row['requestTick'],row['observedByTick']),(2,3))
        self.assertEqual({k:v['id'] for k,v in row['contactParts'].items()},
                         dict(body=23,wing1=27,wing2=28))
        self.assertEqual(set(row['parts']), {'head','neck','separation'})
        self.assertEqual(row['parts']['head']['id'],21)
        self.assertEqual(row['parts']['neck']['id'],22)
        self.assertEqual(row['parts']['separation'],1.)
        self.assertEqual(row['parts']['neck']['velocity'],[0.,0.,.2])
        self.assertEqual(row['selectedSlot'],8)
        self.assertEqual(row['hotbarBeds'],[8])
        self.assertEqual(row['bedCount'],8)
        self.assertEqual(row['aimedBlock'],[0,62,3])
        self.assertTrue(row['heldBed'] and row['grounded'])

    def test_missing_wing_not_replaced_by_tail_or_another_dragon(self):
        reply=dict(entities=[observed_entity(i) for i in [20,21,22,23,26,27,29]])
        result=arena.observed_parts(reply,20,contacts=True)
        self.assertEqual(set(result),{'body','wing1'})
        reply['entities'].append(observed_entity(27))
        self.assertEqual(arena.observed_parts(reply,20,contacts=True),{})
        self.assertEqual(arena.observed_parts(reply,20)['head']['id'],21)

    def test_missing_head_not_replaced(self):
        result=arena.observed_parts(dict(entities=[observed_entity(i) for i in [20,22,23]]),20)
        self.assertEqual(set(result),{'neck'})
        self.assertEqual(arena.observed_parts(dict(entities=[observed_entity(21)]*2),20),{})

    def test_limits_and_backpressure(self):
        from concurrent.futures import Future
        delayed=Future()
        self.pool.submit.side_effect=lambda *a,**kw:delayed
        with patch.object(arena.time,'monotonic',side_effect=range(2000)):
            for tick in range(100):
                self.rec.observe(self.frame(tick,3),None,self.rec.ready())
            self.assertEqual(self.pool.submit.call_count,2)
            delayed.set_exception(TimeoutError())
            for tick in range(100,110):
                self.rec.observe(self.frame(tick,3),None,self.rec.ready())
        self.assertEqual(self.pool.submit.call_count,6)
        self.assertEqual(self.rec.report()['readFailures'],3)

    def test_tracking_edge_keeps_null_rows_and_never_bridges_a_long_absence(self):
        stop = Mock()
        stop.is_set.side_effect = [False] * 5 + [True]
        frames = [self.frame(tick, 0) for tick in (584, 585, 591, 593, 594)]
        for frame in frames:
            frame['player']['position'] = [76., 60., 1.]
        for frame in frames[1:4]:
            frame['fight'] = {}
        with patch.object(arena, 'ctl', side_effect=frames):
            trace = arena.witness(stop)
        self.assertEqual([call.args[0] for call in stop.wait.call_args_list], [.025,.025,.025,.12,.025])
        self.assertEqual([r['hp'] for r in trace], [200,None,None,None,200])
        self.assertEqual(arena.classify(trace, {'dragonCycle': {'confirmed': 1}}, 5, []),
                         'observation_gap')

    def test_accelerated_witness_includes_ipc_in_delay_and_keeps_gaps(self):
        stop = Mock()
        stop.is_set.side_effect = [False,False,True]
        frames = [self.frame(t, 0) for t in (40,49)]
        for f in frames:
            f['player']['position'] = [76., 60., 1.]
        with patch.object(arena, 'ctl', side_effect=frames), \
             patch.object(arena.time, 'monotonic', side_effect=[0,.003,.010,.025]):
            trace = arena.witness(stop, Mock(scale=5))
        self.assertAlmostEqual(stop.wait.call_args_list[0].args[0], .002)
        self.assertEqual(stop.wait.call_args_list[1].args[0], 0)
        self.assertEqual(arena.classify(trace, {'dragonCycle': {'confirmed': 1}}, 5, []),
                         'observation_gap')

    def test_platform_chunk_diagnostic_preserves_nulls_and_tick_deduplication(self):
        stop = Mock()
        stop.is_set.side_effect = [False] * 3 + [True]
        frames = [self.frame(t, 0) for t in (40, 40, 41)]
        for i, frame in enumerate(frames):
            frame.update(render_distance=10, chunks=200+i, pending_chunks=22-i)
            frame['player']['position'] = [100., 49., 0.]
            frame['fight']['dragon']['position'] = [-20., 120., 50.]
        frames[-1]['fight'] = {}
        with patch.object(arena, 'ctl', side_effect=frames):
            trace = arena.witness(stop)
        self.assertEqual([s['tick'] for s in trace], [40,41])
        self.assertEqual(trace[0]['approachView'],
                         dict(horizontal=130., renderDistance=10, chunks=200, pending=22))
        self.assertIsNone(trace[1]['approachView']['horizontal'])
        self.assertIsNone(trace[1]['hp'])

    def test_long_landing_keeps_late_contact_samples_within_total_budget(self):
        with patch.object(arena.time, 'monotonic', side_effect=range(2000)):
            for tick,phase in enumerate([2]*100 + [3]*200 + [6]*200):
                self.rec.observe(self.frame(tick,phase), [], self.rec.ready())
        rows = self.rec.report()['samples']
        self.assertEqual([sum(s['phase']==p for s in rows) for p in (2,3,6)], [80,200,80])
        self.assertEqual(self.pool.submit.call_count, 2*360)
        self.assertIn('wing2',rows[279]['contactParts'])

    def test_preserves_witness_and_caps(self):
        with patch.object(arena.time,'monotonic',side_effect=range(2000)):
            for tick in range(500):
                self.rec.observe(self.frame(tick,2),None,self.rec.ready())
        self.assertEqual(len(self.rec.report()['samples']),80)
        def run(rec):
            stop=Mock()
            stop.is_set.side_effect=[False,False,True]
            cells=dict(blocks=[[0,62,0,'minecraft:bedrock']])
            with patch.object(arena,'ctl',side_effect=[self.frame(510,3),cells,self.frame(511,3),cells]):
                return arena.witness(stop,rec)
        self.assertEqual(run(None),run(self.rec))


class FailedCycle(unittest.TestCase):
    def test_only_definitive_failure_latches_and_observer_must_finish(self):
        rec = Mock(closed=False)
        gate = arena.CycleStop(rec)
        for report in [None, {}, dict(status='unsafe', failures=0), dict(status='avoiding_hazard'),
                       dict(status='window_closed', confirmed=4, bossDamage=195),
                       dict(status='exhausted', confirmed=4, bossDamage=199),
                       dict(status='verified_hit', confirmed=1, bossDamage=50)]:
            self.assertFalse(gate.update(1, set(), report))
            self.assertIsNone(gate.reason)
        self.assertFalse(gate.update(2, {7}, None))
        self.assertFalse(gate.update(32, set(), None))
        rec.closed = True
        self.assertTrue(gate.update(33, set(), None))
        self.assertEqual(gate.reason, 'crystal_clearance')

    def test_terminal_report_fallback_and_window(self):
        for report in [dict(status='blocked', failures=1),
                       dict(status='window_closed', confirmed=0),
                       dict(status='exhausted', confirmed=5, bossDamage=193)]:
            gate = arena.CycleStop(Mock(closed=False))
            self.assertFalse(gate.update(3, set(), report))
            self.assertFalse(gate.update(12.99, set(), None))
            self.assertTrue(gate.update(13, set(), None))
            self.assertTrue(arena.CycleStop(Mock(closed=True)).update(3, set(), report))

    def test_pure_cycle_rejects_a_missed_release_or_ammo_loss(self):
        for report in (dict(hybrid=dict(releaseRequests=1)), dict(arrowsSpent=1)):
            self.assertEqual(arena.classify([], dict(dragonCycle=report), 6, set()), 'bow_fallback')
            gate = arena.CycleStop(Mock(closed=False))
            self.assertFalse(gate.update(150, set(), report))
            self.assertEqual(gate.reason, 'bow_fallback')
            self.assertTrue(gate.update(180, set(), dict(failures=1, status="landing_timeout"))
                            or gate.update(191, set(), {}))
        self.assertFalse(arena.bow_used(dict(hybrid=dict(cancelled=1, releaseRequests=0))))

    def test_failed_cycle_returns_nonzero_even_on_win(self):
        state = dict(screen='win', dimension=arena.END, gamemode='survival',
                     player=dict(block_pos=[25,65,0], health=20, on_ground=True))
        def ctl(op, *args):
            if op == 'events' and args:
                return dict(events=[dict(event='screen', to='win', seq=1)], last=1)
            return dict(last=0, events=[], blocks=[], fight=dict(crystal_list=[]))
        def call(tool, **kwargs):
            return dict(active=True, complete=True, visitedEnd=True, creditsSeen=True,
                        dragonCycle=dict(status='blocked',failures=1))
        with patch.multiple(arena, verify=Mock(return_value=state), ctl=ctl, counts=Mock(return_value={}),
                            emit=Mock(), call=call, diagnostics=Mock()):
            self.assertTrue(arena.score('e', 90, True))
            self.assertNotIn('cycleFailure', arena.emit.call_args.kwargs)
            self.assertFalse(arena.score('e', 90, True, arena.CycleStop(Mock(closed=False))))
            receipt = arena.emit.call_args.kwargs
            self.assertFalse(receipt['ok'] or receipt['stoppedEarly'])
            self.assertEqual(receipt['cycleFailure'], 'blocked')

    def test_warm_handoff_never_redrains_the_server_before_start(self):
        baseline = dict(epoch='e')
        def command(line):
            return dict(chat=['difficulty peaceful' if line=='difficulty' else 'spawning false'])
        with patch('sys.argv',['end_arena.py','--epoch','e','--bed-cycle','--warm-start']), patch.multiple(
                arena, verify=Mock(return_value=dict(gamemode='survival',screen='playing')),
                guard=Mock(return_value=dict(screen='playing',dimension=arena.HOME)),
                cmd=command, expect=Mock(), setup=Mock(return_value=({'inputSeq':36},baseline)),
                score=Mock(return_value=False), call=Mock(return_value=dict(active=False)),
                emit=Mock(), until=Mock(), witness=Mock(return_value=[]), damage_baseline=Mock(),
                stopped_hurts=Mock(), verify_crystals=Mock()):
            self.assertFalse(arena.main())
            arena.damage_baseline.assert_not_called()
            arena.score.assert_called_once_with('e',90,True,elevated=False,warm_seq=36)
            arena.stopped_hurts.assert_called_once_with(baseline, 'e')

    def test_early_failure_keeps_trace_and_restore(self):
        observed = arena.threading.Event()
        def trial(epoch, seconds, cycle, gate, *, elevated):
            self.assertFalse(elevated)
            self.assertTrue(observed.wait(2))
            self.assertTrue(cycle)
            self.assertTrue(gate.update(10, {4}, None))
            return False
        def observe(stop, recorder):
            recorder.samples.append(dict(requestTick=4))
            recorder.closed = True
            observed.set()
            return [dict(tick=4)]
        def command(line):
            return dict(chat=['difficulty peaceful' if line=='difficulty' else 'spawning false'])
        with patch('sys.argv',['end_arena.py','--epoch','e','--bed-cycle','--stop-failed-cycle']), patch.multiple(
                arena, verify=Mock(return_value=dict(gamemode='survival',screen='playing')),
                guard=Mock(return_value=dict(screen='playing',dimension=arena.HOME)),
                cmd=command, expect=Mock(), setup=Mock(), score=trial, call=Mock(return_value=dict(active=False)),
                emit=Mock(), until=Mock(), witness=observe, damage_baseline=Mock(), stopped_hurts=Mock(),
                verify_crystals=Mock()):
            self.assertFalse(arena.main())
            self.assertEqual([c.args[0] for c in arena.emit.call_args_list], ['cycle_trace','restored'])
            trace = arena.emit.call_args_list[0].kwargs
            self.assertEqual(trace['trace'], [dict(tick=4)])
            self.assertEqual(trace['opportunities']['samples'], [dict(requestTick=4)])
            arena.call.assert_any_call('agent.campaign_cancel')
            arena.verify_crystals.assert_not_called()
