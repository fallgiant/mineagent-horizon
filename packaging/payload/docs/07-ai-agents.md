# Driving the bot from an AI agent (MCP)

`mineagent-horizon-mcp` is a stdio MCP server. It exposes every MineAgent tool to an agent such as Claude Code. Tool names use `_` where MineAgent uses `.`, so `baritone.goto` becomes `baritone_goto`.

```sh
claude mcp add -s user mineagent-horizon -- ~/.local/bin/mineagent-horizon-mcp
# or: ./install.sh --register-mcp
```

Give the agent the skill file `source/skills/minecraft-agent-horizon/SKILL.md`, for example by copying it to `~/.claude/skills/minecraft-agent-horizon/SKILL.md`. It explains the listen loop, trust and combat consent rules, and the main tools. A few paths in it refer to the original developer's machine. On this computer:
- start games with `mineagent play` instead of `horizon-multi`;
- the port's notes are in `~/.local/share/mineagent-horizon/package/source/`.

Key points:
- Every tool takes `instance` (e.g. `mineagent-bot-2`) or `account` (the bot's player name). With one game running, both can be left out.
- `mineagent_instances` lists running bots. `horizon_control` sends one raw horizon-ctl command (`state`, `inventory`, `screenshot`, …) to the same game.
- `agent_wait` long-polls the bot's events, such as trusted chat, finished jobs and deaths. The agent loops on it and acts on what arrives.
- `game_take_screenshot` returns a PNG of the bot's view.
- `mineagent.debug_overlay` is available through `agent_call`: `{"tool":"mineagent.debug_overlay","arguments":{"enabled":true}}`.

Example prompts once it's connected:
- "Start the end-fight scenario on bot 1 and tell me when the dragon dies."
- "Bot 2 is on my server; follow me and guard me. Listen to chat for further orders."

## Recording runs for later analysis

```sh
mineagent record --background      # a systemd user service; records every running bot, including ones started later
journalctl --user -u mineagent-recorder -f
systemctl --user stop mineagent-recorder
```

Each game session gets its own folder in `~/.local/state/mineagent-horizon/recordings/<instance>/<start>-<epoch>/`:

| File | What |
|---|---|
| `events.jsonl` | Every MineAgent event (`agent.wait`). A `recorder_gap` line marks events lost because the buffer overflowed. |
| `trace.jsonl` | Every controller decision (`agent.trace_tail`, de-duplicated): mission steps, recoveries, mining, combat techniques. |
| `game-events.jsonl` | Horizon's own events: damage and its cause, deaths, items gained and lost, screens, dimensions, chat. |
| `snapshots.jsonl` | Full state every 10 s: `game.get_state`, `agent.campaign_status`, goal, navigation, combat, survival, inventory. |
| `game.log` | The game's log, copied as it grows. |
| `screenshots/` | A JPEG every 2 minutes. |
| `meta.json` | Instance, native build, Horizon version, port commit, package pins, start, end and end reason. |

Options: `--only INSTANCE`, `--status-every SECONDS`, `--screenshot-every SECONDS` (0 = off), `--poll SECONDS`. Expect roughly 10–15 MB per bot per hour. For a session it attaches to late, the decision trace only goes back 200 entries, while `game.log` and the game events go back further.

When handing a run to an AI to debug, point it at the folder. Start with `meta.json`, then the `campaign_recovery` and `mission_ended` lines in `trace.jsonl`, then the snapshots around that time.
