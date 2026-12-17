"""Run bounded.py on a fresh visible agentdesk, one desktop per QA lane.

python3 -B tools/qa/isolated_lane.py --mib 1536 --seconds 15000 -- \
    python3 -B -u tools/qa/credits_streak.py VERSION --instance mineagent-credits-7 --seconds 4800

The desk number is reported on stderr. No changes to the calling desktop,
input audit, resource limits, or agentdesk's persistent resolution settings.
"""
from contextlib import contextmanager
import fcntl
import json
import os
import subprocess
import sys
import threading
import time

import bounded
from qa_display import USER_RUNTIME, check, private_display


def cli(*args):
    return json.loads(subprocess.check_output(
        ["agentdesk", "--target", "headless", "--json", *args], text=True, timeout=55))


def allocate():
    # agentdesk new chooses the next unused number. Serialize simultaneous
    # QA launches until each compositor has its own socket and metadata.
    with (USER_RUNTIME / "mineagent-lane.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        began = time.time()
        name = cli("new")["desk"]
        check(isinstance(name, str) and name.isdecimal() and 2 <= int(name) < 1000,
              "Expected an extra private agentdesk")
        directory = USER_RUNTIME / "agentdesk" / name
        info = json.loads((directory / "env.json").read_text())
        check(info["desk"] == name and info["started"] >= began
              and info["SWAYSOCK"] == str(directory / "sway.sock")
              and not (directory.parent / "leases" / f"{name}.json").exists(),
              "Refusing an existing agent desktop")
        return directory, info


def same(directory, info):
    try:
        return ((directory / "sway.sock").is_socket()
                and not (directory.parent / "leases" / f"{directory.name}.json").exists()
                and json.loads((directory / "env.json").read_text()) == info)
    except (OSError, ValueError):
        return False


def keep_active(stop, directory, info):
    # A long survival trial can exceed the compositor's idle timeout.
    # Status refreshes the lease without touching the keyboard or pointer.
    while not stop.wait(180):
        if not same(directory, info):
            return
        try:
            cli("--desk", directory.name, "status")
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            print(f"Lane status failed, {exc}", file=sys.stderr, flush=True)


@contextmanager
def display_env(info):
    keys = ("SWAYSOCK", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY")
    prior = {key: os.environ.get(key) for key in keys}
    try:
        os.environ.pop("XAUTHORITY", None)
        os.environ.update({key: info[key] for key in keys[:-1]})
        private_display(USER_RUNTIME)
        yield
    finally:
        for key, value in prior.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value


@contextmanager
def lane():
    directory, info = allocate()
    target = ("--desk", directory.name)
    try:
        with display_env(info):
            check(same(directory, info) and not cli(*target, "windows"),
                  "Expected an empty dedicated desktop")
            # Runtime resize before launch only. 'new --resolution' would
            # persist a setting for the next occupant of this desk number.
            cli(*target, "resize", "960x540")
            state = cli(*target, "status")
            check(state["env"] == info and state["size"] == "960x540" and not state["windows"],
                  "Failed to isolate a fixed display")
            print(f"QA agentdesk {directory.name} at 960x540", file=sys.stderr, flush=True)
            stop = threading.Event()
            worker = threading.Thread(target=keep_active, args=(stop, directory, info), daemon=True)
            worker.start()
            try:
                yield
            finally:
                stop.set()
                worker.join()
    finally:
        # bounded.run has already waited for client shutdown and saving.
        # Never stop a recycled desk or a desk with a remaining application.
        if same(directory, info) and not cli(*target, "windows") and same(directory, info):
            cli(*target, "stop")
        else:
            print(f"Desk {directory.name} changed or busy, left untouched", file=sys.stderr)


def main():
    options = sys.argv[1:]
    if "--" not in options or "--check" in options[:options.index("--")]:
        return bounded.main()
    with lane():
        return bounded.main()


if __name__ == "__main__":
    sys.exit(main())
