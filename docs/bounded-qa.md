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

The default job limit is 2048 MiB for 15000 seconds. The wrapper verifies kernel limits and repeats admission inside the new service. Total job budgets cannot exceed 4096 MiB. It requires 6 GiB available beyond the requested budget, less than 128 MiB of slice swap use and ten-second memory pressure below 5% some and 2% full on both host and slice. Missing metrics and unmanaged slice children block launch.

Each job needs at least 4 GiB free on the disk volume containing `~/.cache/horizon-mineagent/tmp`. Temporary files and Cargo targets use a private subdirectory with two build jobs. Copy any required artifacts out before the command exits. Avoid overriding TMPDIR or the Cargo target directory. Ctrl+C stops the printed transient service and allows up to 90 seconds for shutdown. The wrapper removes its own workspace on exit. After a hard kill, confirm the printed service has stopped before removing any leftover job directory.
