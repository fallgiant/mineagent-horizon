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


if __name__ == '__main__':
    unittest.main()
