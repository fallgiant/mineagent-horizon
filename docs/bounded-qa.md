# Bounded MineAgent QA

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

The default job limit is 2048 MiB for 15000 seconds. The wrapper verifies kernel limits and repeats admission inside the new service. Total job budgets cannot exceed 4096 MiB. It requires 6 GiB available beyond the requested budget and the unspent memory budgets of running jobs, less than 128 MiB of slice swap use and ten-second memory pressure below 5% some and 2% full on both host and slice. Missing metrics and unmanaged slice children block launch.

The wrapper accepts other wrapper jobs and direct `mineagent-*.service` jobs with a positive memory limit up to 4096 MiB and a swap limit up to 64 MiB. Every worker reserves its full memory limit. The wrapper checks the active working set separately, discounting only inactive file cache after withholding dirty, writeback, shared and mapped pages. It allows for growth of all running jobs and retains a 256 MiB margin below the slice hard limit. The pressure checks still apply after cache deductions.

For example, one 2336 MiB visible trial and one 1536 MiB headless trial leave only 224 MiB, below the 256 MiB minimum. Wait for a job to finish before rotating in a replacement. Confirm the next reservation with `--check`. A preflight is a snapshot and holds no reservation.

Each job needs at least 4 GiB free on the disk volume containing `~/.cache/horizon-mineagent/tmp`. Temporary files and Cargo targets use a private subdirectory with two build jobs. Copy any required artifacts out before the command exits. Avoid overriding TMPDIR or the Cargo target directory. Ctrl+C, SIGTERM and SIGHUP revoke the launch permit and stop only the printed transient service, retrying if registration is still pending. The main process receives SIGTERM first and has up to 90 seconds for shutdown. Save-aware runners need their own SIGTERM handler. The wrapper removes its own workspace on exit. After a hard kill, confirm the printed service has stopped before removing any leftover job directory.
