"""Opt-in synchronized local fast-forward before the trial handoff."""
import math
import os
import time


def accelerate(native):
    value = os.environ.get("MINEAGENT_QA_TPS")
    if not value:
        return None
    if value not in {"40", "60", "100", "200", "400", "1000"}:
        raise ValueError("Expected a supported MineAgent fast-forward rate")
    rate = int(value)
    tool = "mineagent.game_speed"
    before = native(tool, action="query")
    if not (before.get("integrated") is True and before.get("inWorld") is True
            and before.get("frozen") is False and before.get("confirmedFrozen") is False
            and before.get("awaitingConfirmation") is False):
        raise RuntimeError("Speed needs a running local single-player game")
    reply = native(tool, rate=rate)
    if reply.get("sent") != [f"/tick rate {rate}"]:
        raise RuntimeError("Unexpected speed command")
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        status = native(tool, action="query")
        if (status.get("integrated") is True and status.get("inWorld") is True
                and status.get("awaitingConfirmation") is False
                and status.get("confirmedFrozen") is False
                and status.get("confirmedRate") == status.get("rate") == rate
                and status.get("botClockScale") == rate / 20
                and math.isclose(status.get("clientTickMillis") or 0, 1000 / rate, rel_tol=.001)):
            return dict(rate=rate, multiplier=rate // 20)
        time.sleep(.025)
    raise RuntimeError("No synchronized tick-rate confirmation")
