"""Offline streak tests. Both game launches and saved-world audits are mocked."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
import uuid
from unittest.mock import call, patch

import credits_streak as streak


class CreditsStreak(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.policy = dict(version="native-7ec3f5b-a11ce", instance="mineagent-credits-1",
                           seconds=3600, seed=None, resume=None, fast_start=True,
                           recovery=True, agent_display=True)
        self.games = [self.root/self.policy["instance"]/f"run-{n:08d}" for n in (1, 2, 3)]
        self.results = {
            game/"audit.jsonl": dict(result="credits", origin="fresh", difficulty="normal",
                                      version=self.policy["version"], seed=seed, world=f"Credits_{int(seed):020x}",
                                      recovery=True, fastStart=True, budgetSeconds=3600)
            for game, seed in zip(self.games, ("31", "11", "23"))
        }
        self.patch(streak.credits, "LAB_ROOT", self.root)
        self.patch(streak.credits, "START", 0)
        self.launch = self.patch(streak.credits_lab, "run", side_effect=self.trial)
        self.attempt = self.patch(streak.survival_report, "attempt", side_effect=self.results.__getitem__)

    def patch(self, obj, name, *args, **kwargs):
        p = patch.object(obj, name, *args, **kwargs)
        self.addCleanup(p.stop)
        return p.start()

    def trial(self, args, *, register):
        game = self.games[args.ordinal-1]
        game.mkdir(parents=True)
        register(game)
        (game/"config.json").write_text(json.dumps(dict(vars(args), inherited=None)))
        (game/"audit.jsonl").write_text('{"event":"launch"}\n')
        folder = game/"saves"/self.results[game/"audit.jsonl"]["world"]/"players/data"
        folder.mkdir(parents=True)
        (folder/streak.credits_resume.profile("CreditsQA1")).touch()
        return 0

    def run_series(self):
        with redirect_stdout(StringIO()):
            return streak.run(self.policy.copy())

    def evidence(self):
        path, = self.root.glob("streak-*/series.jsonl")
        return path, [json.loads(line) for line in path.read_text().splitlines()]

    def test_three_fresh_worlds_rechecked_in_order(self):
        self.assertEqual(self.run_series(), ["11", "23", "31"])
        path, rows = self.evidence()
        self.assertEqual(len(rows), 8)
        self.assertEqual(self.launch.call_count, 3)
        for i, invocation in enumerate(self.launch.call_args_list, 1):
            self.assertEqual(vars(invocation.args[0]), dict(self.policy, ordinal=i, series=path.parent.name))
            self.assertEqual(rows[2*i-1], dict(begin=i, game=str(self.games[i-1])))
        checks = [call(game/"audit.jsonl") for game in self.games]
        self.assertEqual(self.attempt.call_args_list, checks * 2)
        self.assertEqual(rows[-1], dict(complete=3))

    def test_partial_extra_reordered_and_mismatched_records_fail(self):
        self.run_series()
        path, rows = self.evidence()
        cases = [rows[:n] for n in range(len(rows))]
        cases.extend([rows + [rows[-1]], rows[:1] + rows[3:5] + rows[1:3] + rows[5:],
                      rows[:3] + rows[1:3] + rows[5:], rows[:-1] + [dict(complete=2)]])
        for i, delta in [(0, dict(failed=1)), (1, dict(begin=True)), (1, dict(failed=1)),
                         (2, dict(won=True)), (7, dict(complete=3.0)),
                         (3, dict(game=str(self.games[0]))), (4, dict(seed="31")),
                         (4, dict(won=1)), (3, dict(begin=3))]:
            cases.append(rows[:i] + [dict(rows[i], **delta)] + rows[i+1:])
        for i, case in enumerate(cases):
            with self.subTest(case=i), self.assertRaises(RuntimeError):
                path.write_text("".join(json.dumps(row)+"\n" for row in case))
                streak.audit(path)

    def test_reject_seeded_resumed_or_changed_config_even_if_attempt_won(self):
        self.run_series()
        path, _ = self.evidence()
        config = self.games[1]/"config.json"
        original = json.loads(config.read_text())
        for change in (dict(seed=11), dict(resume=str(self.games[1])), dict(inherited={}),
                       dict(series="streak-elsewhere"), dict(ordinal=3), dict(ordinal=2.0),
                       dict(seconds=7200), dict(recovery=1),
                       dict(fast_start=False), dict(recovery=False), dict(agent_display=False)):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                config.write_text(json.dumps(dict(original, **change)))
                streak.audit(path)

    def test_changed_series_policy_fails_before_any_world_audit(self):
        self.run_series()
        path, rows = self.evidence()
        self.attempt.reset_mock()
        for change in (dict(seed=31), dict(resume=str(self.games[0])), dict(agent_display=False),
                       dict(instance="production"), dict(recovery=False), dict(fast_start=False)):
            rows[0] = dict(policy=dict(self.policy, **change))
            path.write_text("".join(json.dumps(row)+"\n" for row in rows))
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                streak.audit(path)
        self.attempt.assert_not_called()

    def test_invalid_world_evidence_cannot_be_replaced_by_win_record(self):
        self.run_series()
        path, _ = self.evidence()
        audit = self.games[1]/"audit.jsonl"
        baseline = self.results[audit]
        for change in (dict(result="invalid"), dict(result="unverified"), dict(result="failed"),
                       dict(origin="resumed"), dict(difficulty="easy"), dict(version="other")):
            self.results[audit] = dict(baseline, **change)
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                streak.audit(path)

    def test_duplicate_keys_cannot_hide_intervention_or_chosen_seed(self):
        self.run_series()
        path, _ = self.evidence()
        for file, old, new in [
                (path, '"seed": null', '"seed": 31, "seed": null'),
                (self.games[0]/"config.json", '"resume": null', '"resume":"replay","resume":null'),
                (self.games[1]/"audit.jsonl", '"event":"launch"', '"event":"rejected_input","event":"launch"')]:
            original = file.read_text()
            self.assertIn(old, original)
            file.write_text(original.replace(old,new,1))
            with self.subTest(file=file.name), self.assertRaisesRegex(RuntimeError, "Duplicate key"):
                streak.audit(path)
            file.write_text(original)

    def test_original_only_save_requires_uuid_and_survival_abilities(self):
        self.run_series()
        path, _ = self.evidence()
        game = self.games[0]
        result = self.results[game/"audit.jsonl"]
        root = game/"saves"/result["world"]
        folder = root/"players/data"
        (folder/streak.credits_resume.profile("CreditsQA1")).unlink()
        player = streak.credits_resume.profile("Player")
        (folder/player).touch()
        ident = uuid.UUID(player[:-4]).bytes
        fight = root/"dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat"
        fight.parent.mkdir(parents=True)
        fight.touch()
        level = dict(LevelName=root.name, Time=5000, singleplayer_uuid=ident, Version={"Name":"26.3"},
                     difficulty_settings=dict(difficulty="normal"), GameType=0, allowCommands=0)
        settings = dict(seed=int(result["seed"]), bonus_chest=0,
                        dimensions={streak.credits.OVERWORLD:dict(generator=dict(type="minecraft:noise"))})
        abilities = dict(flying=0, mayfly=0, instabuild=0, invulnerable=0)
        record = dict(UUID=ident, playerGameType=0, seenCredits=1, Health=20, Inventory=[],
                      Dimension=streak.credits.END, Pos=[1,64,1], abilities=abilities, Invulnerable=0)
        data = {"level.dat": dict(Data=level), "world_gen_settings.dat": dict(data=settings),
                player: record, fight.name: dict(data=dict(dragon_killed=1))}
        self.patch(streak.credits, "read_dat", side_effect=lambda p: data[p.name])
        self.assertEqual(streak.audit(path), ["11","23","31"])
        for obj, key, value in [(record,"UUID",bytes(16)), (level,"singleplayer_uuid",bytes(16)),
                                (record,"Invulnerable",1), (level,"Version",{"Name":"other"}),
                                *((abilities, key, 1) for key in abilities)]:
            original = obj[key]
            obj[key] = value
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                streak.audit(path)
            obj[key] = original

    def test_duplicate_seed_stops_before_third_launch(self):
        self.results[self.games[1]/"audit.jsonl"]["seed"] = "31"
        with self.assertRaises(RuntimeError):
            self.run_series()
        self.assertEqual(self.launch.call_count, 2)
        path, rows = self.evidence()
        self.assertEqual([r["won"] for r in rows if "won" in r], [1])
        with self.assertRaises(RuntimeError):
            streak.audit(path)

    def test_nonzero_second_trial_breaks_series_without_audit_or_retry(self):
        def fail_second(args, *, register):
            self.trial(args, register=register)
            return 7 if args.ordinal == 2 else 0

        self.launch.side_effect = fail_second
        with self.assertRaises(RuntimeError):
            self.run_series()
        self.assertEqual(self.launch.call_count, 2)
        self.attempt.assert_called_once_with(self.games[0]/"audit.jsonl")
        path, rows = self.evidence()
        self.assertEqual(rows[-1], dict(failed=2))
        with self.assertRaises(RuntimeError):
            streak.audit(path)

    def test_invalid_policy_cannot_create_a_series_or_start_a_world(self):
        for change in (dict(seed=31), dict(resume=str(self.games[0])), dict(agent_display=False),
                       dict(seconds=True), dict(seconds=0), dict(fast_start=1), dict(ordinal=1)):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                streak.run(dict(self.policy, **change))
        self.launch.assert_not_called()
        self.assertEqual(list(self.root.iterdir()), [])

    def test_nominal_success_without_registration_has_no_winner(self):
        self.launch.side_effect = None
        self.launch.return_value = 0
        with self.assertRaises(RuntimeError):
            self.run_series()
        self.assertEqual(self.launch.call_count, 1)
        self.attempt.assert_not_called()
        _, rows = self.evidence()
        self.assertEqual(rows, [dict(policy=self.policy)])

    def test_double_registration_cannot_replace_a_world(self):
        def duplicate(args, *, register):
            self.trial(args, register=register)
            register(self.games[1])
            return 0

        self.launch.side_effect = duplicate
        with self.assertRaises(RuntimeError):
            self.run_series()
        self.assertEqual(self.launch.call_count, 1)
        self.attempt.assert_not_called()


if __name__ == "__main__":
    unittest.main()
