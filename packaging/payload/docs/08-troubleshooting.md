# Troubleshooting

**`install.sh`: "Sign-in did not finish" / play says it needs an account.**
Run `horizon-launcher account sign-in` and complete the browser step. The account must own Minecraft: Java Edition. Game Pass PC accounts work if they include Java.

**`prepare` fails.**
It needs either a local Minecraft install with 26.3 files, or the signed-in account to download them. Run `horizon-launcher prepare --version nightly-2026-12-13-7ec3f5b --download`.

**The mod build fails.**
Run `horizon-launcher native-build ~/.local/share/mineagent-horizon/package/source/mod/mineagent --instance mineagent-bot-1 --trust-native-code` to see the full error.
- The usual cause is that the pinned Horizon version was pruned or replaced. Run `horizon-launcher install nightly-2026-12-13-7ec3f5b` and retry. The installer turns pruning off unless you used `--no-pin`.
- The first build needs internet to fetch Horizon's mod SDK and Rust.

**`mineagent play` times out.**
Read `~/.local/state/mineagent-horizon/logs/<instance>.log`.
- No display: you need a running desktop session, and `DISPLAY` or `WAYLAND_DISPLAY` must be set.
- Not enough memory.
- The server refused the connection: wrong version, whitelist, or the account is already online.

**"is already running" but no window.**
A crashed game can leave a stale socket. `mineagent instances` shows the truth. Delete stale files in `$XDG_RUNTIME_DIR/horizon-mineagent/` if needed.

**F8 does nothing.**
- Click inside the game window once first. Windows started by `mineagent play` ignore input until clicked.
- Some keyboards or desktops capture F8. Rebind it under Options → Controls → MineAgent, or use `/mineagent-overlay`, or `mineagent overlay on`.

**Scenario setup prints "command failed".**
The bot lacks command permission. On a server, `op BotName`. In single-player, use a world made by `mineagent play` (cheats allowed).

**The bot ignores my chat commands.**
- Check that your name is trusted: `mineagent trust list`. Restart the bot after changing it.
- Use the bot's in-game name: `!mineagent BotName status`.

**The bot fights me / won't fight.**
Trusted players are protected until they grant consent (`!mineagent allow-combat BotName`). See 03-goals.md.

**The bot is stuck or loops.**
- Read the overlay's `nav`, `campaign` and `trace` lines (06-debug-overlay.md) and `mineagent trace`.
- `mineagent stop`, move it somewhere easier (`mineagent goal goto X Z`), and restart the goal.
- Long campaigns recover from many failures on their own: deaths (with `autoRespawn`), lost paths, night.

**Reporting a problem.**
Include:
- `mineagent status --json`
- `mineagent trace --limit 100`
- the launch log
- `VERSION.env` from the package

`horizon-ctl --socket $XDG_RUNTIME_DIR/horizon-mineagent/<instance>.control.sock repro-export` zips a recording, logs and status for Horizon-level bugs.

## The game closes by itself, with nothing in its log

Something killed the process from outside. AI agent sessions and some terminals do this to everything they started when they end. `mineagent play` and `mineagent scenario` start each game in its own systemd user scope (`mineagent-<instance>-<time>.scope`), so this only happens without systemd or with `MINEAGENT_NO_SCOPE=1` set. If you launch games another way, start them with `systemd-run --user --scope -- …`.
