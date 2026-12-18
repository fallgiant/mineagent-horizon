# Faster testing: game speed, several runs, seeds and incidents

## Game speed (fast-forward)

Speed changes fast-forward the whole game. The server ticks faster (`/tick rate`), the client ticks at the same rate (vanilla keeps a client at 20 ticks a second, so the mod paces it), and the bot's timers count game ticks. A run at 2x does the same things as a run at 1x in half the real time. One check, on the same seed and route: 308 game ticks in 15.4 s at 1x, and 313 game ticks in 7.8 s at 2x.

| In game (click into the window first) | |
|---|---|
| `]` | Faster: 20 → 40 → 60 → 100 → 200 → 400 → 1000 ticks/s |
| `[` | Slower, down to 2 ticks/s |
| `\` | Normal speed (20 ticks/s), and unfreeze |
| `/mineagent-speed 2x`, `/mineagent-speed 60`, `/mineagent-speed freeze` … | The same from chat |

All four keys can be rebound under Options › Controls › MineAgent. The action bar shows the new speed.

From the terminal:

```sh
mineagent speed 2x                 # or 40 (ticks per second), up, down, reset
mineagent speed 3x --all           # every running bot
mineagent speed freeze             # stop the world; `speed step 20` runs 20 ticks; `speed unfreeze`
mineagent speed                    # show the current speed
mineagent play --new-world --speed 2x   # start already sped up
```

Limits:
- **Single player only, unless you are an operator.** In single player the mod sends `/tick` through the game's control socket with the server's console rights, so it works without cheats. On a server, the bot needs operator rights.
- **Your machine sets the ceiling.** A bot's tick costs a few milliseconds. At 5x (100 ticks/s), a game here used about 4 ms of its 10 ms budget per tick. Past what the machine can sustain, the game slows down rather than skipping, so a run is not changed, only less fast-forwarded. `mineagent cmd tick query` shows the server's time per tick.
- `/tick sprint` (`mineagent speed sprint N`) runs the server as fast as it can, without pacing the client. Use it to skip ahead, not for runs you want to compare.
- Timestamps in the bot's events and traces follow game time while the speed is changed.

## Several runs at once, each with its own seed

```sh
mineagent play --count 3 --speed 2x --offscreen     # three bots, three new worlds, three random seeds
mineagent play --count 3 --seed 12345               # three bots on the same seed
mineagent play --new-world --seed 12345             # one bot, a known seed (numbers or text)
```

- New worlds get a **random seed** unless you give one. Without `--seed`, the game itself always uses seed 0, which is why every world used to be the same.
- `--count N` takes the first N bot instances that aren't running. Make more with `install.sh --bots N`.
- **`--offscreen`** runs without a visible window; screenshots still work. Use it when several bots run at once: a game whose window is hidden, minimised or covered (another tab, another workspace) gets no frames and stops ticking.
- Each launch writes `<instance folder>/mineagent-run.json`: seed, world, speed, build, package commit and the exact launch command. Incidents copy it.

## Incidents: the last 5 minutes before a death or failure

Every bot keeps a rolling record of the last 5 minutes of game time (6000 ticks):
- **Player:** position, motion, health, food, flags, and the bot's own inputs every tick.
- **Entities:** within 32 blocks, 4 times a second.
- **Blocks:** changes from the server, plus a block snapshot around the player every 10 seconds.
- **Bot state:** inventory, its brain events, and chat.

It costs well under 1 ms per tick and a few MB of memory (about 1.3 MB for 5 minutes in a test).

An incident is saved automatically when the bot dies, when a campaign, expedition or standalone mission fails, or when survival stalls. At most one is saved every 30 s. You can also save one yourself: **F9** in game, `/mineagent-incident`, or `mineagent incident save --note "stuck at the river"`.

```sh
mineagent incident               # list incidents (newest first) with their sizes
mineagent incident list --all    # every bot
mineagent incident show          # the newest one's README; `show 2026` or `show PATH` picks another
```

Each incident is a folder under `<instance folder>/mineagent/incidents/<UTC time>-<reason>/`, typically 100–200 KB. The newest 30 are kept per instance. It contains:

| File | |
|---|---|
| `README.md` | Start here: what happened, the build and seed, position and health at the end, the last brain events, how to read the rest |
| `incident.json` | Everything known when it was saved: port commit, Horizon commit, run manifest (seed, world, speed, launch command), world settings, final game state, campaign/mission/goal/navigation/combat/survival status, the last 200 controller decisions, and the timeline format |
| `timeline.jsonl.gz` | The 5 minutes, one JSON object per line. `zcat timeline.jsonl.gz \| jq -c 'select(.t=="ev")'` lists the events, and `select(.t=="p")` gives the player track |
| `level.dat` | The single-player world's own settings: seed, game rules, difficulty |

To reproduce a run, use the same package (its port commit is in the README), then `mineagent play --new-world --seed <seed>` with the same speed and the same goal or scenario.
