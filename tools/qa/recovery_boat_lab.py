"""Short, disposable supplied boat pickup trial. No credits or stronghold entry claim.

python3 -B -u tools/qa/recovery_boat_lab.py VERSION --agent-display --seconds 150
Each invocation starts a new 72-block course. The normal dragon campaign owns
all controls after setup. A landing without a collected boat fails the trial.
"""
import argparse
import os
import signal
import sys
import time

import boat_course as course
import eye_lab as eye
from field import check

OAK = "minecraft:oak_boat"
OBJECTIVE = "scoreboard objectives add recovered minecraft.picked_up:minecraft.oak_boat"
PICKUP = "execute if score @s recovered matches 1"


def boat_stock(state):
    stacks = [s["count"] for s in state["inventory"] if s["item"] == OAK]
    check(all(type(n) is int and n == 1 for n in stacks) and len(stacks) <= 1,
          "Unexpected boat stack")
    return len(stacks)


class Pickup:
    def __init__(self):
        self.course = course.Crossing()
        self.launch = self.last = self.ident = None
        self.empty = 0

    def observe(self, row):
        t, b = row["elapsed"], row["boat"]
        check(self.last is None or t > self.last, "Reordered recovery samples")
        self.last = t
        landed = self.course.observe(row)
        launch = b.get("lastLaunch") or {}
        if self.course.ride.last:
            check(type(launch.get("tick")) is int and launch["tick"] >= 0
                  and self.launch in (None, launch["tick"])
                  and self.ident in (None, row["vehicleId"]), "Changed launch")
            self.launch, self.ident = launch["tick"], row["vehicleId"]
            if row["oakBoats"] == 0:
                self.empty += 1
        if not landed:
            return False
        # Require a real controller receipt plus inventory observations on
        # both sides of the recovery. A requested click alone proves nothing.
        receipt = b.get("lastRecovery") or {}
        exit = launch.get("dismount") or {}
        check(self.empty >= 2 and row["oakBoats"] == 1 and row["vehicleYaw"] is None
              and b.get("recovery") == "collected" and launch.get("result") == "landed"
              and launch.get("tick") == self.launch and exit.get("reason") == "intermediate_bank"
              and receipt.get("item") == OAK
              and all(type(receipt.get(k)) is int for k in ("launchTick","tick","vehicleId","before","after"))
              and receipt["vehicleId"] == self.ident == self.course.crossed["vehicleId"]
              and receipt["before"] == 0 and receipt["after"] == 1
              and type(exit.get("tick")) is int
              and self.launch == receipt["launchTick"] < exit["tick"] < receipt["tick"],
              f"Dry landing without verified collection: {b.get('recovery')}, stock={row['oakBoats']}")
        return True


class RecoveryCourse(course.Course):
    proof_type = Pickup
    recovery_interval = .15
    policy = dict(course.Course.policy, allowBreak=True, allowPlace=True, freshWorld=True)
    header = dict(course.Course.header, case="recovery", fixture="boat_pickup", campaign=policy)

    def setup(self):
        super().setup()
        self.guard()
        chat = self.control("command", OBJECTIVE)["chat"]
        check(chat and "Created" in chat[-1], "Cannot observe authoritative boat pickups")
        self.guard()
        self.control("command", "scoreboard players set @s recovered 0")
        self.guard()
        check(self.control("command", "execute if score @s recovered matches 0")["chat"][-1:]
              == ["Test passed"], "Missing zero pickup baseline")
        eye.emit("pickup_baseline", criterion=OBJECTIVE, count=0)

    def reach(self, target, start, seconds, cursors):
        check(all(v % 16 == 0 for v in target), "Expected a predicted chunk corner")
        self.proof = proof = self.proof_type()
        audit_at = start
        while time.monotonic() - start < seconds:
            if time.monotonic() >= audit_at:
                check(self.guard()["gamemode"] == "survival", "Left survival")
                self.audit(cursors)
                audit_at = time.monotonic() + 1
            state = self.native("game.get_state", entities=False)
            status = self.native("agent.campaign_status")
            bridge = self.native("mineagent.bridge_status")
            check(bridge["instance"] == state["instance"] == eye.NAME and bridge["epoch"] == self.epoch
                  and bridge["inWorld"] and state["inWorld"] and state["dimension"] == eye.OVERWORLD
                  and not state["creative"] and not state["dead"] and state["health"] > 0
                  and status["active"] is True and status["creativeSeen"] is False
                  and status["respawns"] == 0, "Invalid recovery session")
            a = bridge["adapter"]
            water = [v for v in a["motion"].split() if v.startswith("water=")]
            check(water in (["water=true"], ["water=false"]), "Missing water observation")
            elapsed = time.monotonic()-start
            row = dict(elapsed=elapsed, player=state["position"], health=state["health"],
                       onGround=state["onGround"], air=state.get("air"),
                       inWater=water == ["water=true"],
                       oakBoats=boat_stock(state), boat=status["boat"], phase=status.get("phase"),
                       **{k: a[k] for k in ("vehicleObserved", "vehicle","vehicleId","vehicleYaw")})
            eye.emit("water", **row)
            if proof.observe(row):
                observed = eye.verified_player(self.guard())
                check(course.far_bank(observed) and time.monotonic()-start <= seconds, "Unverified landing")
                self.landing = (cursors, target, observed, proof.course.crossed, elapsed)
                raise course.Landed
            time.sleep(self.recovery_interval if status["boat"]["phase"] == "Recover" else .15)
        raise RuntimeError("No verified boat pickup at the far bank within the time limit")

    def measure(self, seconds, reach=False):
        # Parent cancels, drains both traces, verifies save, far bank and
        # prediction. Only then may we read the authoritative pickup score.
        error = super().measure(seconds, reach)
        check(self.native("agent.campaign_status")["active"] is False, "Campaign resumed")
        check(course.far_bank(eye.verified_player(self.guard())), "Left the far bank")
        inventory = self.control("inventory")
        count = boat_stock(dict(inventory=[dict(item=OAK, count=n) for k,n in inventory["counts"].items()
                                           if k in (OAK, "oak_boat")]))
        check(inventory["carried"] is None and count == 1,
              "No recovered boat in the stopped player's inventory")
        chat = self.control("command", PICKUP)["chat"]
        eye.emit("pickup_check", command=PICKUP, chat=chat, inventory=count)
        check(chat[-1:] == ["Test passed"], "Server did not record exactly one boat pickup")
        return error


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("--seconds", default=150, type=int)
    parser.add_argument("--agent-display", action="store_true")
    parser.set_defaults(seed=course.SEED, reach=True, max_error=32)
    signal.signal(signal.SIGTERM, eye.interrupt)
    error = eye.run(parser.parse_args(), trial_type=RecoveryCourse)
    eye.emit("verdict", passed=True, outcome="far_bank_boat_collected",
             supplied=True, creditsEligible=False, errorBlocks=error)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as exc:
        eye.emit("verdict", passed=False, reason=str(exc), supplied=True, creditsEligible=False)
        sys.exit(1)
