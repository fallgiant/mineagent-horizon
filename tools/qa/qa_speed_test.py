import os
from unittest import TestCase
from unittest.mock import Mock, patch

import qa_speed


@patch.dict(os.environ, {"MINEAGENT_QA_TPS": "100"})
class SpeedTest(TestCase):
    state = dict(integrated=True, inWorld=True, frozen=False, confirmedFrozen=False,
                 awaitingConfirmation=False, rate=100, confirmedRate=100,
                 botClockScale=5, clientTickMillis=10)

    def test_disabled(self):
        del os.environ["MINEAGENT_QA_TPS"]
        native = Mock()
        self.assertIsNone(qa_speed.accelerate(native))
        native.assert_not_called()

    def test_confirm_both_clocks(self):
        native = Mock(side_effect=[self.state, dict(sent=["/tick rate 100"]), self.state])
        self.assertEqual(qa_speed.accelerate(native), dict(rate=100, multiplier=5))
        self.assertEqual(native.call_args_list[1].kwargs, dict(rate=100))

    def test_refuse_bad_setup(self):
        for change in [dict(integrated=False), dict(inWorld=False), dict(frozen=True)]:
            native = Mock(return_value=dict(self.state, **change))
            self.assertRaises(RuntimeError, qa_speed.accelerate, native)
            self.assertEqual(native.call_count, 1)
        native = Mock(side_effect=[self.state, dict(sent=["/tick rate 100", "/tick sprint 100"])])
        self.assertRaises(RuntimeError, qa_speed.accelerate, native)

    def test_stale_clock(self):
        for change in [dict(confirmedRate=20), dict(botClockScale=1), dict(clientTickMillis=50)]:
            native = Mock(side_effect=[self.state, dict(sent=["/tick rate 100"]), dict(self.state, **change)])
            with patch("qa_speed.time.monotonic", side_effect=[0,1,9]):
                self.assertRaises(RuntimeError, qa_speed.accelerate, native)
