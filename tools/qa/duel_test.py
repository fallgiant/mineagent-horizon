"""Offline checks, no game or server needed."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import duel


class DuelTest(unittest.TestCase):
    def test_private_launch(self):
        props = dict(line.split('=', 1) for line in duel.PROPERTIES.splitlines())
        self.assertEqual(props['server-ip'], '127.0.0.1')
        for key in ['enable-query', 'enable-rcon', 'management-server-enabled']:
            self.assertEqual(props[key], 'false')
        self.assertEqual(len({p['uuid'] for p in duel.whitelist()}), 2)
        with tempfile.TemporaryDirectory() as tmp, patch('duel.subprocess.Popen') as spawn:
            for name in duel.NAMES:
                duel.launch(Path(tmp), name, Path('/fake-build'))
                argv = spawn.call_args.args[0]
                self.assertEqual(argv[argv.index('--server') + 1], '127.0.0.1:29563')
                env = spawn.call_args.kwargs['env']
                self.assertNotIn('HORIZON_SESSION_FILE', env)
                self.assertEqual(Path(env['HOME']), Path(tmp) / name)

    def test_eula_gate(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(duel, 'ROOT', Path(tmp)), \
                patch('duel.build'), patch('duel.subprocess.Popen') as spawn:
            with self.assertRaisesRegex(RuntimeError, 'EULA'):
                duel.run(Mock())
            self.assertEqual(list(Path(tmp).iterdir()), [])
            spawn.assert_not_called()

    def test_opening_keeps_vertical_and_horizontal_distance_separate(self):
        a, b = duel.NAMES
        row = duel.opening_sample(.1264, [
            dict(position=[0, 105, 1], onGround=False, health=19),
            dict(position=[3, 100, -3], onGround=True, health=20)])
        self.assertEqual(row['horizontal_gap'], 5)
        self.assertEqual(row['players'][a], dict(height=5, grounded=False, hp=19))
        self.assertEqual(row['players'][b], dict(height=0, grounded=True, hp=20))

    def test_scores(self):
        a, b = duel.NAMES
        lines = '\n'.join(f'[Server thread/INFO]: {n} has 0 [{k}]'
                          for n in duel.NAMES for k in duel.STATS)
        for invalid in ['', lines + '\n' + lines]:
            with self.assertRaises(RuntimeError):
                duel.parse_scores(invalid)
        rows = duel.parse_scores(lines)
        self.assertEqual(duel.outcome(rows), 'timeout')
        rows[a]['deaths'] = 1
        with self.assertRaises(RuntimeError):
            duel.outcome(rows)
        rows[b]['kills'] = 1
        self.assertEqual(duel.outcome(rows), b)
        rows[a]['kills'] = rows[b]['deaths'] = 1
        self.assertEqual(duel.outcome(rows), 'double_ko')

    def test_both_clients_ordered_and_stopped(self):
        a, b = duel.NAMES
        server = Mock()
        server.scores.return_value = {
            a: dict(kills=1, deaths=0, dealt=200),
            b: dict(kills=0, deaths=1, dealt=80)}
        with patch('duel.fixture'), patch('duel.time.sleep'), \
                patch('duel.state', side_effect=lambda n: dict(
                    position=[0, 100, .5], health=12 if n == a else 0, dead=n == b)), \
                patch('duel.call', return_value=dict(active=True, attacks=3)) as call:
            row = duel.bout(server, 'sword', [-4.5, 5.5], 45)
        self.assertEqual(row['outcome'], a)
        self.assertEqual(row['players'][b]['damage_hp'], 8)
        for name, target in [(a, b), (b, a)]:
            call.assert_any_call(name, 'combat.start', player=target, mode='legit',
                                 style='sword', continuous=False, seconds=45)
            call.assert_any_call(name, 'agent.stop')
        self.assertEqual(server.method_calls, [unittest.mock.call.scores()])

    def test_counterbalanced_schedule_preserves_legacy_defaults(self):
        args = Mock(pairs=1, kits=None, scenarios=None)
        self.assertEqual([(t.scenario, side) for _, t, side in duel.schedule(args)],
                         [(k, s) for k in ['sword', 'auto']
                          for s in [(-4.5, 5.5), (5.5, -4.5)]])
        for name, trial in duel.SCENARIOS.items():
            args.scenarios = [name]
            plan = list(duel.schedule(args))
            self.assertEqual(plan, list(duel.schedule(args)))
            self.assertEqual(len(plan), 4)
            for client in range(2):
                seen = {(t.kits[client], t.offsets[client], pos[client] < 0)
                        for _, t, pos in plan}
                self.assertEqual(len(seen), 4)
            for _, t, sides in plan:
                self.assertEqual(abs(sides[0] - sides[1]), trial.gap)
                self.assertTrue(all(-14 < x < 14 for x in sides))
                for yaw, offset, x in zip(t.yaws(sides), t.offsets, sides):
                    self.assertEqual((yaw - offset) % 360, 270 if x < 0 else 90)

    def test_fixture_validates_aim_and_ammo_before_a_bout(self):
        trial = duel.SCENARIOS['bow-rush']
        _, _, sides = next(duel.schedule(Mock(pairs=1, kits=None, scenarios=['bow-rush'])))
        server = Mock()
        server.scores.return_value = {n: dict.fromkeys(duel.STATS, 0) for n in duel.NAMES}
        clients = {}
        for i, n in enumerate(duel.NAMES):
            inv = [dict(slot=duel.SLOTS[slot], item='minecraft:' + item,
                        count=duel.STACKS.get(item, 1))
                   for slot, item in duel.KITS[trial.kits[i]].items()]
            clients[n] = dict(dead=False, health=20, food=20, onGround=True,
                              selected=0, inventory=inv, position=[sides[i], 100, .5],
                              yaw=trial.yaws(sides)[i] + 360, pitch=0,
                              entities=[dict(player=True, name=duel.NAMES[1-i])])
        a = clients[duel.NAMES[0]]
        with patch('duel.call', return_value={'permittedByTrust': True}), \
                patch('duel.time.sleep'), patch('duel.mq.ctl'), \
                patch('duel.state', side_effect=clients.__getitem__):
            duel.fixture(server, trial, sides)
            commands = server.batch.call_args_list[0].args[0]
            self.assertIn('item replace entity DuelQA_A hotbar.2 with minecraft:arrow 24', commands)
            self.assertIn('fill -14 100 -14 14 104 14 air', commands)
            a['yaw'] += 45
            with self.assertRaisesRegex(RuntimeError, 'Invalid starting state'):
                duel.fixture(server, trial, sides)
            a['yaw'] -= 45
            next(item for item in a['inventory'] if item['slot'] == 2)['count'] -= 1
            with self.assertRaisesRegex(RuntimeError, 'Invalid starting state'):
                duel.fixture(server, trial, sides)

    def test_asymmetric_modes_keep_referee_read_only_during_fight(self):
        a, b = duel.NAMES
        server = Mock()
        server.scores.return_value = {
            a: dict(kills=1, deaths=0, dealt=200),
            b: dict(kills=0, deaths=1, dealt=75)}
        trial = duel.SCENARIOS['shield-break']
        with patch('duel.fixture'), patch('duel.time.sleep'), \
                patch('duel.state', side_effect=lambda n: dict(
                    combat='attack', position=[0, 100, .5], health=13 if n == a else 0,
                    dead=n == b)), patch('duel.call', return_value=dict(active=True, attacks=3)) as call:
            row = duel.bout(server, trial, (-3., 4.), 25, ['insane', 'legit'])
        self.assertEqual(row['gap'], 7)
        self.assertEqual(row['players'][a]['samples'][0][1], 'attack')
        for n, target, mode, kit in [(a, b, 'insane', 'axe'), (b, a, 'legit', 'shield')]:
            call.assert_any_call(n, 'combat.start', player=target, mode=mode,
                                 style=kit, continuous=False, seconds=25)
            self.assertEqual(row['players'][n]['kit'], kit)
        self.assertEqual(server.method_calls, [unittest.mock.call.scores()])
        self.assertEqual({c.args[1] for c in call.call_args_list},
                         {'combat.start', 'combat.get_status', 'agent.stop'})

    def test_summary_keeps_draws_and_reports_partial_runs(self):
        a, b = duel.NAMES
        group = {n: dict(mode='legit', kit='sword', yaw_offset=0, damage_hp=10, attacks=3)
                 for n in duel.NAMES}
        rows = [dict(scenario='sword', outcome=winner, seconds=seconds, players=group,
                     start_skew_ms=.5)
                for winner, seconds in [(a, 3), (b, 4), ('timeout', 30), ('double_ko', 8)]]
        self.assertFalse(duel.summarize(rows[:1], 4)['complete'])
        report = duel.summarize(rows, 4)
        self.assertTrue(report['complete'])
        self.assertEqual(len(report['matchups']), 1)
        stats = report['overall']
        self.assertEqual(stats['timeouts'], 1)
        self.assertEqual(stats['double_ko'], 1)
        self.assertEqual(stats['median_seconds'], 6)
        for n in duel.NAMES:
            self.assertEqual(stats['clients'][n]['win_fraction'], .25)
            self.assertEqual(stats['clients'][n]['wins'], 1)


if __name__ == '__main__':
    unittest.main()
