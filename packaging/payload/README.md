# MineAgent for Horizon

MineAgent is an autonomous Minecraft bot. This package runs it inside **Horizon**, a Rust rewrite of the Minecraft Java Edition 26.3 client. The bot is a native client mod: it watches the world through the client and plays with ordinary key presses, mouse turns and inventory clicks, so servers see a normal player.

The package contains everything needed on a fresh Linux PC. The install script downloads the rest: the Horizon launcher, the pinned Horizon build, the Minecraft 26.3 files for your account, and Rust for the one-time mod build.

## Quick start

```sh
unzip mineagent-horizon-*.zip && cd mineagent-horizon-*/
./install.sh --trust YourMinecraftName     # 5–15 min the first time; asks you to sign in once
mineagent play --new-world                 # a game window opens with the bot in a fresh world
mineagent goal credits --fresh             # tell it to beat the game
mineagent watch                            # follow its decisions in the terminal
```

In the game window, **click once inside it, then press F8** to toggle the debug overlay. You can also type `/mineagent-overlay` in chat or run `mineagent overlay on`.

To test faster, press `]` in game (or run `mineagent speed 2x`): the whole game fast-forwards and the bot behaves as it does at 1x. `mineagent play --count 3 --offscreen` starts three bots in three new worlds, each with its own random seed. When a bot dies or a campaign fails, the last 5 minutes are saved for diagnosis; `mineagent incident show` opens the newest. See [docs/09-speed-and-incidents.md](docs/09-speed-and-incidents.md).

To keep a full record of every run (events, decisions, state snapshots, screenshots, game logs) for later analysis, run `mineagent record --background`. See [docs/07-ai-agents.md](docs/07-ai-agents.md).

## What you need

- Linux on x86_64 with a desktop session (X11 or Wayland), and `curl`, `tar`, `python3` (3.8 or newer), `unzip`.
- A Microsoft account that owns **Minecraft: Java Edition**. The bot plays as this account.
  - To spectate the bot on an online server from your own client, you need a second account. Watching the bot's own window works with one account.
- About 4 GB of disk space, plus about 1.5 GB of free RAM per running bot (measured: 8 bots used about 9 GB).
- A GPU is optional.

## Documentation

| | |
|---|---|
| [docs/01-install.md](docs/01-install.md) | Install, update, uninstall, more bots |
| [docs/02-running.md](docs/02-running.md) | Start and stop games, the `mineagent` command, several bots |
| [docs/03-goals.md](docs/03-goals.md) | Give the bot goals: presets, campaigns, any tool, in-game chat |
| [docs/04-scenarios.md](docs/04-scenarios.md) | Ready-made scenarios (End fight, Nether run, …) and writing your own |
| [docs/05-server-and-spectate.md](docs/05-server-and-spectate.md) | Join a server, give it a goal, and spectate it |
| [docs/06-debug-overlay.md](docs/06-debug-overlay.md) | The in-game overlay and what each line means |
| [docs/07-ai-agents.md](docs/07-ai-agents.md) | Drive the bot from Claude or another MCP-capable agent |
| [docs/08-troubleshooting.md](docs/08-troubleshooting.md) | When something goes wrong |
| [docs/09-speed-and-incidents.md](docs/09-speed-and-incidents.md) | Fast-forward (`]` `[` `\` keys, `mineagent speed 2x`), several runs with random seeds, and the 5-minute incident recordings |

`source/` holds the full source of this build: the mod (`source/mod/mineagent`), the MCP server (`source/mcp`) and the agent skill. The port's own notes are in `source/PORT-README.md` and `source/docs/`. `VERSION.env` and `CHANGES.txt` identify the exact commit.

## Status, honestly

The bot can walk, mine, bridge, pillar, swim, fight, eat, craft, smelt, and run long multi-stage campaigns.
- Fresh-world runs have unassisted reached iron, ten obsidian from natural lava, flint and steel, and a lit portal into the Nether.
- In supplied End fights the bot has destroyed crystal cages and taken the dragon from 174 to 24 HP across attempts. No recorded attempt has finished the dragon and reached the credits.
- An unassisted fresh-world run to the credits has not been verified. Expect long runs to stall or die sometimes. The overlay and `mineagent trace` show why.
- Boats, PvP against skilled humans, and unusual terrain are the weakest areas.
