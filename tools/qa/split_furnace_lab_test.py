"""Offline checks for the matched private iron benchmark. No client or sockets."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import split_furnace_lab as f


class Comparison(unittest.TestCase):
    def simulate(self, split=True, fault="", stock=None, **changes):
        proof = dict(requestedOutput=8, collectedOutput=8, splitFurnace=split, cleanupComplete=True)
        proof["positions"] = [[-31,124,1], [-31,124,-1]]
        proof.update(changes)
        blocks = [[-31,124,-1,"minecraft:furnace[lit=true]"]]
        if split and fault != "one":
            blocks.append([-31,124,1,"minecraft:furnace[lit=true]"])
        if fault == "duplicate":
            blocks[1] = blocks[0]
        if fault == "extra":
            blocks.append([-32,124,0,"minecraft:furnace"])
        jobs = iter(["running", "completed"])
        commands = []
        final = False

        def call(tool, **kwargs):
            if tool == "mineagent.bridge_status":
                return dict(epoch="wrong" if fault == "epoch" else "epoch")
            self.assertEqual(tool, "agent.job_get")
            return dict(id="other" if fault == "job" else "j", tool="furnace.smelt",
                        state=next(jobs), result=proof)

        def command(text):
            commands.append(text)
            if fault and fault in text:
                return dict(chat=["Test failed"])
            if text.startswith("execute if items"):
                item = text.split(":")[-1]
                if "items block" in text:
                    n = 4 if split else 8
                elif final:
                    n = (stock or f.FINISH)[item]
                elif any("lit=true" in c for c in commands):
                    n = 1
                else:
                    n = f.START[item]
                return dict(chat=[f"Test passed. Count: {n}"])
            return dict(chat=["Test passed"])

        def final_inventory(want):
            nonlocal final
            final = True
            self.assertEqual(want, dict(stone_pickaxe=1, furnace=2, iron_ingot=8, birch_planks=2))
            return want

        guard = Mock(return_value=dict(gamemode="survival", ticks=1))
        ctl = Mock(side_effect=[dict(blocks=[]), dict(blocks=blocks), dict(screen="playing", ticks=1000)])
        final_ctl = Mock(side_effect=[dict(screen="playing"), dict(blocks=blocks if fault=="left" else [])])
        with patch.object(f.lab, "owns_control", return_value=True), patch.object(f.field_lab, "session"), \
                patch.multiple(f.field, cmd=command, guard=guard, supply=Mock(), reset=Mock(),
                               start=Mock(return_value="j"), inventory=final_inventory, ctl=final_ctl), \
                patch.multiple(f.mq, call=call, ctl=ctl), patch.object(f.time, "sleep"), patch.object(f,"emit"):
            row = f.trial(None, "epoch", lambda: False, split)
            f.field.supply.assert_called_once_with(stone_pickaxe=1, raw_iron=8, birch_planks=8, furnace=2)
            self.assertEqual(f.field.start.call_args.args[2], f.arguments(split))
        return row, commands

    def test_matching_workload_both_burning_and_recovered(self):
        self.assertEqual(dict(f.arguments(False), splitFurnace=True), f.arguments(True))
        for split in (False, True):
            row, commands = self.simulate(split)
            n = 2 if split else 1
            self.assertEqual(row["fuelConsumed"], 6)
            self.assertEqual(row["burn"]["inputEach"], 8 // n)
            self.assertEqual(sum(c.count("lit=true") == n for c in commands), 1)
            self.assertEqual(sum("items block" in c for c in commands), n)
            self.assertEqual(sum(c.endswith("minecraft:air") for c in commands), n)

    def test_missing_server_receipt_or_lost_ownership_fails(self):
        for fault in ("one", "duplicate", "extra", "lit=true", "container.0", "unless items entity @s container.* minecraft:furnace",
                      "minecraft:iron_ingot", "unless entity", "minecraft:air", "left", "job", "epoch",
                      "unless items entity @s container.* minecraft:raw_iron"):
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                self.simulate(fault=fault)

    def test_waste_short_output_or_missing_station_fails(self):
        for item, actual in (("birch_planks",1), ("iron_ingot",7), ("furnace",1)):
            with self.subTest(item=item), self.assertRaises(RuntimeError):
                self.simulate(stock={**f.FINISH, item:actual})

    def test_unverified_result_fails(self):
        for change in (dict(cleanupComplete=False), dict(splitFurnace=False), dict(collectedOutput=7),
                       dict(requestedOutput=4), dict(failure="cancelled"), dict(positions=[[0,0,0]])):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.simulate(**change)

    def test_speed_requires_both_clocks_and_separate_jobs(self):
        single = dict(job="a", split=False, ticks=1660, seconds=83)
        split = dict(job="b", split=True, ticks=910, seconds=46)
        self.assertEqual(f.compare(single, split)["ticksSaved"], 750)
        for change in (dict(job="a"), dict(split=False), dict(ticks=1660), dict(seconds=85), dict(seconds=0)):
            with self.assertRaises(RuntimeError):
                f.compare(single, dict(split, **change))

    def test_failure_disposes_client_and_restores_socket_root(self):
        with tempfile.TemporaryDirectory() as home:
            cache = Path(home)
            (cache/"horizon-resources.json").touch()
            old = f.mq.RUN
            client = Mock()
            with patch.multiple(f.lab, CACHE=cache, RESOURCES=cache, private_display=Mock(),
                                build=Mock(), copy_world=Mock(), launch=Mock(return_value=client),
                                wait_course=Mock(), shutdown=Mock()), \
                    patch.object(f.field, "INSTANCE", f.NAME), patch.object(f.mq, "INSTANCE", f.NAME), \
                    patch.object(f.field_lab, "session", return_value="epoch"), \
                    patch.object(f, "trial", side_effect=RuntimeError("no proof")):
                with self.assertRaisesRegex(RuntimeError, "no proof"):
                    f.run("version", lambda: False)
                f.lab.shutdown.assert_called_once_with(client, f.NAME)
            self.assertEqual(old, f.mq.RUN)
            self.assertFalse(list(cache.glob("smelt-*")))


if __name__ == "__main__":
    unittest.main()
