"""Isolated filesystem and simulated control tests. No client or real save."""
from argparse import Namespace
from contextlib import redirect_stdout
from copy import deepcopy
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import uuid

import credits
import credits_lab as lab
import credits_report as report
import credits_resume as resume


class ResumeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.name = credits.ISOLATED[1]
        self.root = self.base/"lab"
        self.game = self.root/self.name/"run-abcdefgh"
        self.world = "Credits_"+"a"*20
        self.save = self.game/"saves"/self.world
        self.owner = resume.profile("CreditsQA2")
        self.player = resume.profile("Player")
        self.players = self.save/"players/data"
        self.old = "native-7ec3f5b-001"
        self.new = "native-7ec3f5b-002"
        for path in (self.root, self.game.parent, self.game, self.save.parent, self.save,
                     self.save/"data", self.save/"data/minecraft", self.save/"players", self.players):
            path.mkdir(mode=0o700)
        for path in (self.save/"level.dat", self.save/"session.lock", self.save/"data/minecraft/world_gen_settings.dat",
                     self.players/self.owner, self.players/self.player, self.game/"client.log"):
            path.write_text("original")
        (self.game/"config.json").write_text(json.dumps(dict(instance=self.name, version=self.old,
                                                            seed=None, fast_start=True, recovery=True)))
        self.events = [
            dict(event="launch", directory=str(self.game), version=self.old),
            dict(event="creating", world=self.world, seed="123", recovery=True, fastStart=True),
            dict(event="spawn", world=self.world, ticks=40, inventoryStacks=0, playerFile=self.player,
                 commands=False, bonusChest=False, seenCredits=False, dragonKilled=False, difficulty="normal"),
            dict(event="campaign", phase="smelting", respawns=2),
            dict(event="shutdown", exitCode=0),
            dict(event="failed", ok=False, reason="KeyboardInterrupt: SIGTERM"),
        ]
        self.write()
        self.args = Namespace(instance=self.name, version=self.new, recovery=False, fast_start=False,
                              seconds=60, seed=None, resume=str(self.game))
        self.level = dict(allowCommands=0, GameType=0, LevelName=self.world, Time=12345,
                          singleplayer_uuid=uuid.UUID(self.owner[:-4]).bytes, Version={"Name":"26.3"},
                          difficulty_settings={"difficulty":"normal"})
        self.gen = dict(seed=123, bonus_chest=0, dimensions={credits.OVERWORLD:{"generator":{"type":"minecraft:noise"}}})
        self.data = {p: dict(UUID=uuid.UUID(p[:-4]).bytes, playerGameType=0, Health=20, Pos=[1,64,3],
                             Dimension=credits.OVERWORLD, seenCredits=0, Inventory=[{"id":"stick"}],
                             abilities=dict(flying=0, mayfly=0, instabuild=0, invulnerable=0)) for p in (self.owner,self.player)}
        self.startPatch(credits, "LAB_ROOT", self.root)
        self.startPatch(credits, "read_dat", self.dat)
        self.startPatch(credits, "INSTANCE", self.name)

    def startPatch(self, obj, name, value):
        p = patch.object(obj, name, value)
        self.addCleanup(p.stop)
        p.start()

    def write(self):
        (self.game/"audit.jsonl").write_text("".join(json.dumps(dict(instance=self.name, **e))+"\n" for e in self.events))

    def dat(self, p):
        if p.name == "level.dat":
            return dict(Data=self.level)
        if p.name == "world_gen_settings.dat":
            return dict(data=self.gen)
        return self.data[p.name]

    def search_history(self, key):
        self.data[self.owner]["Inventory"] = [dict(id="minecraft:bucket",count=2)]
        self.data[self.owner]["equipment"] = dict(offhand=dict(id="minecraft:flint_and_steel",count=1))
        pair = (48, 0) if key == "spent48" else (0, 8)
        base = dict(event="campaign", active=True, respawns=0, screen="playing",
                    dimension=credits.OVERWORLD, position=[1, 64, 3], onGround=True, inWater=False,
                    lakeLegs=pair[0], lakeStalls=pair[1],
                    inventory={"minecraft:bucket": 2, "minecraft:flint_and_steel": 1})
        plan = dict(block=[1, 64, 3], tick=920, onGround=True, inWater=False, surveyLakes=False)
        return [dict(base, lakeLegs=47 if pair[0] else 0, lakeStalls=7 if pair[1] else 0),
                dict(base, observedTick=930, planSnapshot=plan),
                dict(base, observedTick=981, planSnapshot=None, previousPlanSnapshot=dict(plan, tick=966))]

    def test_only_validated_stops_reach_a_matching_capable_client(self):
        for key in ("spent48", "stalled8"):
            rows = self.search_history(key)
            self.events[3:-2] = rows
            self.write()
            self.assertNotIn("searchReceipt", resume.history(self.game, self.name))
            info = resume.history(self.game, self.name, continuation=True)
            self.assertEqual(info["searchReceipt"]["marker"], key)
            inv = dict(counts=rows[-1]["inventory"], carried=None)
            state = dict(dimension=credits.OVERWORLD, screen="playing", player=dict(block_pos=[1,64,3]))
            status = dict(resumeLakeCapability=key)
            self.assertEqual(resume.search_args(info, status, state, inv), {"resumeLake":key})
            for which, replacement in [(0, {}), (1, {}), (1, dict(resumeLakeCapability=True)),
                    (2, dict(state, dimension=credits.END)), (2, dict(state, player=dict(block_pos=[1,65,3]))),
                    (3, dict(inv, counts={})), (3, dict(inv, carried="stone"))]:
                inputs = [info, status, state, inv]
                inputs[which] = replacement
                self.assertEqual(resume.search_args(*inputs), {})
            for field, changed in [("lakeLegs", False), ("lakeStalls", 3), ("respawns", 1),
                    ("lakeLegs", 49), ("observedTick", 2048), ("inWater", True),
                    ("position", [2,64,3]), ("inventory", {}), ("onGround", False),
                    ("planSnapshot", dict(rows[-1]["previousPlanSnapshot"], surveyLakes=True)),
                    ("previousPlanSnapshot", dict(rows[-1]["previousPlanSnapshot"], tick=920))]:
                self.assertIsNone(resume.search_receipt([*rows[:-1], dict(rows[-1], **{field: changed})]),field)
            self.assertIsNone(resume.search_receipt(rows+[dict(event="death")]))
            self.assertIsNone(resume.search_receipt(rows+[dict(event="campaign")]))

    def test_campaign_start_requires_capability_and_verified_native_echo(self):
        self.events[3:-2] = self.search_history("stalled8")
        self.write()
        _, info = resume.prepare(self.game, self.name)
        state = dict(dimension=credits.OVERWORLD, screen="playing",
                     player=dict(position=[1,64,3], block_pos=[1,64,3], health=20, food=19))
        def ctl(tool,*args,**kwargs):
            if tool == "state":
                return dict(screen="title", world=None)
            if tool == "worlds":
                return dict(worlds=[dict(folder=self.world)])
            if tool == "inventory":
                return dict(counts=info["searchReceipt"]["counts"], carried=None)
            return {}
        for capability in ("stalled8", "old", "bad_echo"):
            calls = []
            def native(tool, **kw):
                calls.append((tool, kw))
                if tool == "mineagent.bridge_status":
                    return dict(epoch=1)
                if tool == "agent.campaign_status":
                    return dict(active=any(k=="agent.campaign_start" for k,_ in calls),
                                resumeLakeCapability=None if capability=="old" else "stalled8")
                if tool == "agent.campaign_start":
                    if capability == "old":
                        self.assertNotIn("resumeLake",kw)
                    else:
                        self.assertEqual(kw["resumeLake"],"stalled8")
                    self.assertNotIn("lakeSearchLegs",kw)
                    self.assertNotIn("surveyLakes",kw)
                    return dict(resumeLake="stalled8",lakeLegs=0,lakeStalls=7 if capability=="bad_echo" else 8)
                return {}
            def guarded(*args):
                if calls[-1][0]=="agent.campaign_start" and capability!="bad_echo":
                    calls.append(("stop_test",{}))
                    raise RuntimeError("stop after verified start")
                return state
            reason = "receipt mismatch" if capability == "bad_echo" else "stop after verified start"
            with patch.object(credits,"control",side_effect=ctl), patch.object(credits,"native",side_effect=native), \
                    patch.object(credits,"Trace") as trace, patch.object(credits,"guard",side_effect=guarded), \
                    redirect_stdout(io.StringIO()), self.assertRaisesRegex(RuntimeError,reason):
                trace.return_value.opened = True
                credits.run(10,lab_game_dir=self.game,resume=info)
            self.assertEqual(calls[-1][0],"agent.campaign_cancel")

    def test_changed_equipment_discards_marker_before_launch(self):
        self.events[3:-2] = self.search_history("stalled8")
        self.write()
        self.data[self.owner]["equipment"] = {}
        _, info = resume.prepare(self.game, self.name)
        self.assertNotIn("searchReceipt", info)

    def test_relocated_checkpoint_discards_marker_before_launch(self):
        self.events[3:-2] = self.search_history("spent48")
        self.write()
        self.data[self.owner]["Pos"] = [2,64,3]
        _, info = resume.prepare(self.game, self.name)
        self.assertNotIn("searchReceipt", info)

    def test_eligible_resume_launch_keeps_replay_marker_private(self):
        self.events[3:-2] = self.search_history("stalled8")
        self.write()
        folder, info = resume.prepare(self.game, self.name)
        with patch.object(lab.subprocess, "Popen") as proc:
            lab.launch(self.base, self.game, self.name, Path("/tmp"), folder, info)
            self.assertEqual(proc.call_args.kwargs["env"]["MINEAGENT_RESUME_LAKE"], "stalled8")
            fresh = lab.trial_directory(self.name)
            with patch.dict("os.environ", MINEAGENT_RESUME_LAKE="spent48"):
                lab.launch(self.base, fresh, self.name, Path("/tmp"), fresh, None)
            self.assertNotIn("MINEAGENT_RESUME_LAKE", proc.call_args.kwargs["env"])

    def test_passive_surveys_preserve_history_but_cannot_replace_or_hide_gameplay(self):
        trace = dict(event="lava_survey", seconds=8, trace=dict(sequence=1, outcome="no_sampled_source"))
        self.events[4:4] = [trace, dict(trace,event="water_survey"),
                            dict(trace,event="compact_cast",trace={"phase":"cooling"})]
        self.write()
        self.assertEqual(resume.history(self.game,self.name)["used"],2)
        for bad in (dict(trace,event="rejected_input"), dict(trace,screen="creative"),
                    dict(trace,trace={}), dict(trace,trace={"sequence":0,"outcome":"missing"})):
            self.events[4] = bad
            self.write()
            with self.assertRaises(RuntimeError):
                resume.history(self.game,self.name)
        self.events[4] = trace
        del self.events[3]
        self.write()
        with self.assertRaises(RuntimeError):
            resume.history(self.game,self.name)

    def test_privacy_symlinks_nested_lock_and_cross_instance(self):
        for p in (self.base, self.game/"..", self.game/"nested", self.game.parent/"run-../x"):
            with self.assertRaises(RuntimeError):
                resume.history(p, self.name)
        with self.assertRaises(RuntimeError):
            resume.history(self.game, credits.ISOLATED[0])
        with resume.exclusive(self.game, self.name), self.assertRaises(BlockingIOError):
            with resume.exclusive(self.game, self.name):
                self.fail()
        link = self.game.parent/"run-symlink1"
        link.symlink_to(self.game)
        with self.assertRaises(RuntimeError):
            resume.history(link, self.name)
        (self.players/"external").symlink_to(self.base)
        with self.assertRaises(RuntimeError):
            resume.prepare(self.game, self.name)
        self.assertFalse((self.game/"resumes").exists())

    def test_reject_unverified_unsafe_or_finished_attempt(self):
        for i, changes in [(0,dict(directory="outside")), (0,dict(version=self.new)), (1,dict(world="../escape")),
                           (2,dict(inventoryStacks=1)), (2,dict(commands=True)), (2,dict(seenCredits=True)),
                           (3,dict(event="credits")), (3,dict(complete=True)), (3,dict(respawns=4)),
                           (4,dict(exitCode=9)), (5,dict(reason="RuntimeError: Unexpected agent input"))]:
            with self.subTest(changes=changes):
                old = self.events[i]
                self.events[i] = dict(old, **changes)
                self.write()
                with self.assertRaises(RuntimeError):
                    resume.history(self.game, self.name)
                self.events[i] = old
        self.events.pop()
        self.write()
        with self.assertRaises(RuntimeError):
            resume.history(self.game, self.name)

    def test_bad_identity_cheats_changed_seed_and_extra_saves(self):
        info = resume.history(self.game, self.name)
        for obj, key, value in [
            (self.level, "allowCommands", 1), (self.level, "GameType", 1), (self.level, "Time", 1),
            (self.level, "singleplayer_uuid", uuid.uuid4().bytes),
            (self.data[self.owner], "UUID", uuid.uuid4().bytes),
            (self.data[self.player], "playerGameType", 1), (self.data[self.owner], "seenCredits", 1),
            (self.data[self.owner]["abilities"], "mayfly", 1), (self.gen, "seed", 11), (self.gen, "bonus_chest", 1),
        ]:
            with self.subTest(key=key), patch.dict(obj, {key:value}), self.assertRaises(RuntimeError):
                resume.checkpoint(self.game, self.name, info)
        with self.assertRaises(RuntimeError):
            credits.persisted(self.save, 123)
        extra = self.players/"other.dat"
        extra.touch()
        with self.assertRaises(RuntimeError):
            resume.checkpoint(self.game, self.name, info)
        extra.unlink()
        (self.save.parent/"other").mkdir()
        with self.assertRaises(RuntimeError):
            resume.checkpoint(self.game, self.name, info)

    def test_reloaded_save_uses_named_profile_and_rejects_stale_generic_player(self):
        info = resume.history(self.game, self.name)
        self.data[self.player]["Pos"] = [17, 72, 49]
        saved = credits.persisted(self.save, 123, resume=info)
        self.assertEqual((saved["profile"], saved["position"]), (self.owner, [1, 64, 3]))
        self.level["singleplayer_uuid"] = uuid.UUID(self.player[:-4]).bytes
        with self.assertRaisesRegex(RuntimeError, "Unexpected saved profile"):
            credits.persisted(self.save, 123, resume=info)

    def test_pre_campaign_retry_requires_identical_save_and_keeps_previous_evidence(self):
        folder, info = resume.prepare(self.game, self.name)
        (folder/"config.json").write_text(json.dumps(vars(self.args)))
        (folder/"client.log").write_text("prior startup")
        events = [
            dict(event="resume_launch", directory=str(self.game), version=self.new,
                 evidence=str(folder), attempt=1, previous=info["previous"]),
            dict(event="resuming", world=self.world, seed="123", fastStart=True,
                 recovery=True, priorRespawns=2, checkpoint=info["checkpoint"]),
            dict(event="shutdown", exitCode=0),
            dict(event="failed", ok=False, reason="RuntimeError: Unexpected saved profile or version"),
        ]
        text = "".join(json.dumps(dict(instance=self.name, **e))+"\n" for e in events)
        audit = folder/"audit.jsonl"
        archived = {p.name:deepcopy(self.dat(p)) for p in folder.glob("*.dat")}

        def snapshot(path):
            return deepcopy(archived[path.name] if path.parent == folder else self.dat(path))

        with patch.object(credits, "read_dat", side_effect=snapshot):
            audit.write_text(text.replace("Unexpected saved profile or version", "Unexpected agent input"))
            with self.assertRaisesRegex(RuntimeError, "Not a clean"):
                resume.history(self.game, self.name)
            audit.write_text(text)
            self.level["Time"] += 23
            self.data[self.owner]["warden_spawn_tracker"] = {"cooldown": 1}
            with patch.dict(self.data[self.owner], Inventory=[]), self.assertRaisesRegex(RuntimeError, "changed"):
                resume.history(self.game, self.name)
            retry, meta = resume.prepare(self.game, self.name)
            self.assertEqual((retry.name, meta["attempt"], meta["used"]), ("0002", 2, 2))
            self.assertEqual(meta["previous"]["audit.jsonl"], resume.digest(audit))
            self.assertEqual(audit.read_text(), text)

    def test_unlisted_world_is_never_opened_or_created(self):
        _, info = resume.prepare(self.game, self.name)
        with patch.object(credits, "control", side_effect=[dict(screen="title",world=None),dict(worlds=[])]) as ctl:
            with self.assertRaisesRegex(RuntimeError, "Missing original"):
                credits.run(10,lab_game_dir=self.game,resume=info)
            self.assertEqual(ctl.call_count,2)

    def test_resume_uses_same_directory_preserves_proof_and_carries_policy(self):
        prior = {p:p.read_bytes() for p in self.game.iterdir() if p.is_file()}
        (self.base/"horizon-resources.json").touch()
        calls = []
        def ctl(*args, **kwargs):
            calls.append(args)
            if args[0]=="state":
                return dict(screen="title",world=None)
            if args[0]=="worlds":
                return dict(worlds=[dict(folder=self.world)])
            if args[0]=="inventory":
                return dict(counts={})
            return {}
        def native(tool, **kw):
            if tool=="mineagent.bridge_status":
                return dict(epoch=1)
            if tool=="agent.campaign_start":
                self.assertTrue(kw["autoRespawn"] and kw["fastStart"])
                self.assertEqual(kw["maxRespawns"],1)
                self.assertIs(kw["portalCamp"], False)
                return {}
            if tool=="agent.campaign_status":
                return dict(active=False,creativeSeen=False,complete=False,phase="failed",attempts=1,steps=0)
            return {}
        state = dict(dimension=credits.OVERWORLD,screen="playing",player=dict(position=[1,64,3],health=20,food=19))
        with patch.object(lab,"build",return_value=self.base), patch.object(lab,"RESOURCES",self.base), \
                patch.object(lab,"wait_title"), patch.object(lab,"shutdown"), patch.object(lab.subprocess,"Popen") as proc, \
                patch.object(credits,"native",side_effect=native), patch.object(credits,"control",side_effect=ctl), \
                patch.object(credits,"Trace") as trace, patch.object(credits,"guard",return_value=state), redirect_stdout(io.StringIO()):
            proc.return_value.returncode=0
            trace.return_value.opened=True
            self.assertEqual(lab.run(self.args),1)
            self.assertEqual(proc.call_args.kwargs["cwd"],self.game)
            self.assertEqual(proc.call_args.kwargs["env"]["HOME"],str(self.game))
            trace.return_value.poll.assert_any_call(self.world,"open "+self.world)
        self.assertIn(("open",self.world),calls)
        self.assertEqual(prior,{p:p.read_bytes() for p in prior})
        folder=self.game/"resumes/0001"
        self.assertEqual((folder/"level.dat").read_text(),"original")
        row=report.summarize(folder/"audit.jsonl")
        self.assertEqual((row["version"],row["result"],row["resumeAttempt"]),(self.new,"failed","0001"))
        self.assertEqual(resume.history(self.game,self.name)["attempt"],2)
        (folder/"level.dat").write_text("changed")
        with self.assertRaisesRegex(RuntimeError,"Archived checkpoint"):
            resume.history(self.game,self.name)
        (self.game/"client.log").write_text("changed")
        with self.assertRaisesRegex(RuntimeError,"Broken resume"):
            resume.history(self.game,self.name)

    def test_resumed_win_cannot_score_as_fresh_even_with_version_filter(self):
        folder, info = resume.prepare(self.game, self.name)
        path = folder/"audit.jsonl"
        events = [
            dict(event="resume_launch", instance=self.name, directory=str(self.game), version=self.new,
                 previous=info["previous"], attempt=1),
            dict(event="resuming", seed="123", world=self.world),
            dict(event="resume_start", world=self.world, playerFile=self.player, dimension=credits.END,
                 inventoryStacks=4, seenCredits=False, dragonKilled=False),
            dict(event="resumed_credits", seed="123", world=self.world, playerFile=self.player,
                 screen="win", dragonKilled=True, seenCredits=True, ok=True),
            dict(event="shutdown", exitCode=0),
        ]
        path.write_text("".join(json.dumps(e)+"\n" for e in events))
        out=io.StringIO()
        with patch("sys.argv",["credits_report.py","--version",self.new]), redirect_stdout(out):
            self.assertEqual(report.main(),1)
        row=json.loads(out.getvalue())
        self.assertEqual(row["trials"],0)
        self.assertEqual(row["resumed"]["results"],{"resumed_credits":1})
        self.assertEqual(report.summarize(self.game/"audit.jsonl")["result"],"interrupted")
        with (self.game/"audit.jsonl").open("a") as original:
            original.write(path.read_text())
        self.assertEqual(report.summarize(self.game/"audit.jsonl")["result"],"invalid")
        path.write_text(path.read_text().replace("resumed_credits","credits"))
        self.assertEqual(report.summarize(path)["result"],"invalid")

    def test_wrong_loaded_position_aborts_before_starting_the_campaign(self):
        _, info = resume.prepare(self.game, self.name)
        with patch.object(credits, "control", side_effect=[dict(screen="title",world=None),
                           dict(worlds=[dict(folder=self.world)]),{},{}]), patch.object(credits, "Trace"), \
                patch.object(credits,"native",return_value=dict(epoch=1)) as native, redirect_stdout(io.StringIO()), \
                patch.object(credits,"guard",return_value=dict(dimension=credits.OVERWORLD,
                             screen="playing",player=dict(position=[50,64,3]))):
            with self.assertRaisesRegex(RuntimeError,"Unexpected saved player position"):
                credits.run(10,lab_game_dir=self.game,resume=info)
            native.assert_called_once_with("mineagent.bridge_status")


if __name__ == "__main__":
    unittest.main()
