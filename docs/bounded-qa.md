# Bounded MineAgent QA

## Six-session profile

The overnight session uses a runtime-only systemd override for the QA slice. This affects QA processes only. After restarting the user manager, start the base slice described below and reapply the override if needed.

```sh
systemctl --user set-property --runtime mineagentqa.slice MemoryHigh=infinity MemoryMax=infinity CPUQuota=1200%
python3 -B tools/qa/isolated_lane.py --mib 1950 --seconds 44100 -- python3 -B -u tools/qa/credits_streak.py VERSION --instance mineagent-credits-7
```

The wrapper checks for the exact profile before treating `--mib` as a peak estimate. New jobs have no hard RAM cap. It withholds 6 GiB of available memory for the host after accounting for pending estimates, checks pressure and retains the swap restrictions. These are admission checks. A running job can exceed its estimate. Each concurrent job reserves one of six places, including builds as a conservative allowance. The paired duel reserves two. A Horizon client outside the wrapper counts toward the limit at admission. Always use the wrapper for new QA sessions and launch one client per job except the paired duel.

New launches require low memory pressure both on the host and inside the QA slice. An active overnight lane with at least 8 GiB available stops for sustained pressure when both the 10-second and 60-second host averages exceed the same threshold. With at least 12 GiB available and both QA slice readings below 0.1% over ten seconds, the five-minute host average must also reach that threshold. It also stops immediately on a severe 10-second reading (12.5% some or 5% full). The slice always retains its original 10-second checks (5% some or 2% full). Below 8 GiB available the stricter 10-second checks apply everywhere. The host reserve for an active lane is 4 GiB.

Use one disposable desktop per lane. Each qualifying series needs a distinct credits instance. Keep checkpoint tests on disposable lab profiles and mark them ineligible for the survival streak. Avoid changing display geometry while a menu is open.

## Unattended fresh worlds

Use a free credits instance for each lane and pin one installed version. The following example reserves one session and records the private evidence paths in a new directory. Replace VERSION with the installed native identifier.

```sh
umask 077
logdir=$(mktemp -d) || exit 1
echo "$logdir"
python3 -B tools/qa/isolated_lane.py --mib 2030 --seconds 86400 -- \
  python3 -B -u tools/qa/overnight.py VERSION --instance mineagent-credits-6 \
  --seconds 14400 --attempts 3 >"$logdir/results.jsonl" 2>"$logdir/runner.log"
```

The outer 24-hour deadline covers the whole lane. Each of the three series can use up to four hours per world. Each starts at zero. Only a `credits` result with all three saves audited counts as a win streak. A recorded timeout, full inventory, exhausted attempt or respawn budget, or verified stationary route failure ends that series. The stationary check requires ten minutes, 6,000 ticks and 40 repeated attempts with unchanged game state. An interruption, unexpected failure, resource alarm or evidence mismatch stops the lane. Keep the transcript, evidence and world folders together for review.

## Base profile

Use Linux with cgroup v2, PSI, findmnt and a systemd user manager. All workers share one slice. If the slice exists only under `$XDG_RUNTIME_DIR/systemd/user`, it disappears on logout or reboot. For persistence install this unit as `~/.config/systemd/user/mineagentqa.slice` after checking for existing settings.

```ini
[Unit]
Description=Horizon MineAgent bounded tests

[Slice]
MemoryHigh=4G
MemoryMax=5G
MemorySwapMax=256M
CPUQuota=400%
TasksMax=1024
```

After installing, run `systemctl --user daemon-reload` and `systemctl --user start mineagentqa.slice`. Start the slice again after each login if inactive. From the repository root run a preflight, then a foreground command.

```sh
python3 -B tools/qa/bounded.py --mib 1536 --check
python3 -B tools/qa/bounded.py --mib 1536 --seconds 600 -- python3 -B tools/qa/bounded_test.py
```

Use the private agent desktop environment for any GUI job. Pass additional job variables with `-- env KEY=value COMMAND`. Include the entire client process tree in the foreground job. Detached services and existing clients are outside the wrapper's control.

In the base profile the default job limit is 2048 MiB for 15000 seconds. The wrapper verifies kernel limits and repeats admission inside the new service. Total job budgets cannot exceed 4096 MiB. It requires 6 GiB available beyond the requested budget and the unspent memory budgets of running jobs, less than 128 MiB of slice swap use and ten-second memory pressure below 5% some and 2% full on both host and slice. Missing metrics and unmanaged slice children block launch.

The wrapper accepts other wrapper jobs and direct `mineagent-*.service` jobs with a positive memory limit up to 4096 MiB and a swap limit up to 64 MiB. Every worker reserves its full memory limit. The wrapper checks the active working set separately, discounting only inactive file cache after withholding dirty, writeback, shared and mapped pages. It allows for growth of all running jobs and retains a 256 MiB margin below the slice hard limit. The pressure checks still apply after cache deductions.

For example, one 2336 MiB visible trial and one 1536 MiB headless trial leave only 224 MiB, below the 256 MiB minimum. Wait for a job to finish before rotating in a replacement. Confirm the next reservation with `--check`. A preflight is a snapshot and holds no reservation.

Each job needs at least 4 GiB free on the disk volume containing `~/.cache/horizon-mineagent/tmp`. Temporary files and Cargo targets use a private subdirectory with two build jobs. Copy any required artifacts out before the command exits. Avoid overriding TMPDIR or the Cargo target directory. Ctrl+C, SIGTERM and SIGHUP revoke the launch permit and stop only the printed transient service, retrying if registration is still pending. The main process receives SIGTERM first and has up to 90 seconds for shutdown. Save-aware runners need their own SIGTERM handler. The wrapper removes its own workspace on exit. After a hard kill, confirm the printed service has stopped before removing any leftover job directory.

## Legacy shared display for non-qualifying trials

Use one private agentdesk for the windows you want to watch together. In each launching shell for that session, run `eval "$(agentdesk env)"` before starting the wrapper. Give each trial its own disposable game directory, runtime sockets and instance identity. Check the actual budget of each new job after the preceding service starts. If two 2336 MiB jobs are required, run them in sequence. Tiling cannot increase the 4096 MiB reservation limit.

Once both windows exist, inspect the private desk and tile the focused container horizontally.

```sh
agentdesk windows
agentdesk sway 'layout splith'
agentdesk screenshot
```

Check that both clients appear side by side on the visible workspace. A tabbed parent, fullscreen window or different workspace may still hide a client. Keep hands off the game during audited trials. After changing the layout, check each runner's timestamps, tick progression and control timeouts independently.

In the pinned Horizon source, `game/interface/pointer_capture.rs` checks `--no-pause` when deciding whether to open the pause menu on focus loss. A compositor can still withhold redraws for covered windows. In `game/runtime/window_handler.rs`, the idle loop polls control requests and can synthesize missed frames for ordinary windows. This fallback requires the loop to keep running. MineAgent drains its own requests in `client_tick_pre` in `mod/mineagent/src/lib.rs`. A stalled render or event loop can delay replies even while the socket exists. A timeout alone cannot identify the cause. If tiling fails to restore progress, inspect the runner's stderr, save activity, CPU contention, slice pressure and memory events. Preserve timeout failures in the results.

## Rotate jobs and inspect residual file cache

Let the runner save and exit. If a job needs to stop, interrupt its wrapper and wait for shutdown. For an orphan, verify the exact service name printed at launch and its process tree with `systemctl --user status "$unit"` before using `systemctl --user stop "$unit"`. Check `systemctl --user status mineagentqa.slice` for remaining workers. Leave other services, saved trials and their logs intact.

The wrapper already discounts cold file cache. Reclaim is optional and cannot free a reservation or repair an oversized working set. When all workers have exited and excess file cache remains charged to the slice, pause new launches and inspect the following from the repository root. This example defaults to inspection only. Set `reclaim = True` for one targeted request once the estimate justifies it.

```sh
PYTHONPATH=tools/qa python3 -B - <<'PY'
import os
import bounded as qa

reclaim = False
group = qa.group_path()
qa.limits(group)
def idle():
    events = dict(line.split() for line in (group / "cgroup.events").read_text().splitlines())
    return events["populated"] == "0" and not any(p.is_dir() for p in group.iterdir())

qa.require(idle(), "Wait for QA services to finish")
for name in ("memory.events", "memory.pressure", "memory.swap.current"):
    print(name, (group / name).read_text().strip())
current = int((group / "memory.current").read_text())
cold = max(0, current - qa.working_set(group))
print(group, "charged MiB", current // qa.MIB, "estimated cold file MiB", cold // qa.MIB)
if reclaim:
    qa.require(cold >= 512 * qa.MIB and idle(), "Skip reclaim")
    fd = os.open(group / "memory.reclaim", os.O_WRONLY)
    try:
        os.write(fd, b"268435456 swappiness=0\n")
    finally:
        os.close(fd)
PY
```

This requests 256 MiB from `mineagentqa.slice` with a per-request preference for file cache. The thresholds are conservative examples. The kernel chooses pages and can reclaim more or less than requested. See the [kernel cgroup v2 memory controller documentation](https://docs.kernel.org/admin-guide/cgroup-v2.html#memory-interface-files). If the file is absent, permission is denied, the kernel rejects the option or returns `EAGAIN`, stop and recheck the counters. Avoid global cache drops, system-wide swap changes, and retries without the option. Repeat the wrapper's `--check` for the next job's actual budget before launching.
