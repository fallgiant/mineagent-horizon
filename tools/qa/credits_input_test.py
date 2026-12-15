"""Synthetic Horizon input traces only. No games or sockets."""
from contextlib import redirect_stdout
import io
import json
import unittest
from unittest.mock import patch

import credits


class InputAudit(unittest.TestCase):
    def poll(self, inputs=(), events=(), **kwargs):
        replies = [dict(last=2), dict(last=7), dict(last=2+len(inputs), events=inputs),
                   dict(last=7+len(events), events=events)]
        self.log = io.StringIO()
        with redirect_stdout(self.log), patch.object(credits, "control", side_effect=replies):
            trace = credits.Trace()
            trace.poll("world", **kwargs)
            return trace

    def proof(self):
        data = json.loads(self.log.getvalue())
        self.assertEqual(set(data), {"event", "seconds", "instance", "source", "kind",
                                     "origin", "seq", "tick", "observedScreen", "observedTick"})
        self.assertEqual(data["event"], "rejected_input")
        self.assertNotIn("sensitive", self.log.getvalue())
        return data

    def test_reject_all_user_inputs_even_with_expected_command(self):
        for kind in ("cursor", "mouse", "key", "pad", "wheel", "motion", "command"):
            e = dict(origin="user", kind=kind, seq=3, tick=123, x=876, y=43,
                     button="sensitive", action="sensitive", key="sensitive", line="save")
            with self.subTest(kind=kind), self.assertRaisesRegex(RuntimeError, "Unexpected user input at 3"):
                self.poll([e], expected="save", observed=dict(screen="container", ticks=127,
                                                             player="sensitive"))
            row = self.proof()
            self.assertEqual((row["seq"], row["tick"], row["origin"], row["kind"], row["source"]),
                             (3, 123, "user", kind, "input-log"))
            self.assertEqual((row["observedTick"], row["observedScreen"]), (127, "container"))

    def test_world_event_caught_between_polls(self):
        e = dict(seq=8, tick=12, event="user-input", input="cursor", key="sensitive")
        with self.assertRaisesRegex(RuntimeError, "Manual intervention"):
            self.poll(events=[e])
        row = self.proof()
        self.assertEqual((row["source"], row["seq"], row["tick"], row["kind"]),
                         ("events", 8, 12, "cursor"))
        self.assertIsNone(row["observedTick"])
        self.assertIsNone(row["observedScreen"])

    def test_unexpected_agent_command_stays_private(self):
        e = dict(seq=3, tick=114, origin="agent", kind="command", line="sensitive")
        with self.assertRaisesRegex(RuntimeError, "^Unexpected agent input at 3$"):
            self.poll([e], expected="save")
        self.assertEqual(self.proof()["kind"], "command")

    def test_untrusted_labels_and_counters_are_redacted(self):
        e = dict(seq=3, tick="sensitive", origin="sensitive", kind="sensitive")
        with self.assertRaisesRegex(RuntimeError, "^Unexpected unknown input at 3$"):
            self.poll([e], observed=dict(screen="sensitive", ticks=True))
        row = self.proof()
        self.assertEqual((row["origin"], row["kind"]), ("unknown", "unknown"))
        for name in ("tick", "observedTick", "observedScreen"):
            self.assertIsNone(row[name])

    def test_valid_input_is_silent_and_gaps_fail_first(self):
        trace = self.poll([dict(seq=3, origin="game", kind="cursor"),
                           dict(seq=4, origin="agent", kind="command", line="save")], expected="save")
        self.assertEqual(trace.inputs, 4)
        self.assertEqual(self.log.getvalue(), "")
        with self.assertRaisesRegex(RuntimeError, "Input log gap"):
            self.poll([dict(seq=4, origin="user", kind="key")])
        with self.assertRaisesRegex(RuntimeError, "World event gap"):
            self.poll(events=[dict(seq=9, event="user-input")])
        with self.assertRaisesRegex(RuntimeError, "Missing input evidence"):
            self.poll(expected="save")


if __name__ == "__main__":
    unittest.main()
