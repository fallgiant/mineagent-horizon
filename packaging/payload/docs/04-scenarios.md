# Scenarios

A scenario puts the bot into a particular situation, then starts a goal:
- **where**: a fresh world, or the world it is in now;
- **setup**: game commands for a kit, the time of day, mobs or a teleport;
- **goal**: the tool call to start.

The bundled ones are in `scenarios/*.json`.

```sh
mineagent scenario --list
mineagent scenario end-fight            # opens a fresh world, sets up, starts the goal
mineagent scenario zombie-defense       # uses the world the running bot is in
mineagent scenario nether-run --no-goal # set up only, then start it yourself
mineagent scenario iron-age --here      # use the current world even if the scenario wants a fresh one
```

| Scenario | World | What happens |
|---|---|---|
| `fresh-credits` | new | Empty inventory, Normal: beat the game unassisted |
| `wood-and-tools` | new | Gather 8 oak logs, then craft a tool set |
| `iron-age` | new | Stone tools and bread: mine and smelt iron |
| `nether-run` | new | Iron kit, 10 obsidian, flint and steel: build a portal, enter the Nether, collect eyes of ender |
| `stronghold` | new | Iron kit, bow, 12 eyes of ender: find the stronghold, go through the End portal, beat the dragon |
| `end-fight` | new | Diamond kit and 192 arrows, dropped onto the End platform: fight the dragon, then take the exit portal (the hardest test; kills are not yet reliable) |
| `zombie-defense` | current | Iron gear, night, four zombies around it; self-defense on. In testing it killed all four in about 15 s but ended on low health: self-defense alone does not eat afterwards, so give it a `goal` or `mineagent cmd effect give @s instant_health` |
| `night-shelter` | current | Clears a 7x7 pad where it stands, gives cobblestone, sets dusk: it walls itself in (and roofs over when there is something to hang the roof from) |

Scenarios with a **new** world quit nothing for you. If the bot is already running, `mineagent quit` it first, or pass `--here`.

## Where scenarios can run

Setup commands run as the bot through Horizon's control socket, so they need command permission:
- **Single-player worlds** made by `mineagent play` allow commands. All scenarios work there.
- **Servers** need the bot to be an operator. Run `op BotName` in the server console, or on a server from `mineagent server`, `mineagent server cmd op BotName`. Without it, setup commands fail, but the goal still starts.

## Writing your own

Copy one of the bundled files into `scenarios/` in the installed package (`~/.local/share/mineagent-horizon/package/scenarios/`), or keep it anywhere and pass its path:

```json
{
  "description": "Diamond hunt from a stone-age kit",
  "world": "new",
  "setup": [
    "difficulty normal",
    "clear @s",
    "give @s minecraft:iron_pickaxe",
    "give @s minecraft:bread 32",
    "give @s minecraft:torch 64"
  ],
  "wait": 2,
  "overlay": true,
  "objective": "Find 5 diamonds",
  "goal": {
    "tool": "agent.campaign_start",
    "arguments": {"stages": [{"goal": "resource", "item": "diamond", "count": 5, "allowBreak": true, "allowPlace": true}],
                  "autoShelter": true, "autoRespawn": true, "seconds": 3600}
  }
}
```

```sh
mineagent scenario ./diamond-hunt.json
```

| Field | Meaning |
|---|---|
| `world` | `"new"` makes a fresh uniquely named world. `"current"` uses the running bot's world |
| `setup` | Commands, without the slash, run in order as the bot. `@s` is the bot. `execute at @s run …` places things relative to it |
| `wait` | Seconds to wait after setup, e.g. after a dimension change |
| `overlay` | Turn the debug overlay on (default true) |
| `objective` | Goal text for the overlay and checklist |
| `goal` | `{"tool": …, "arguments": {…}}`, any MineAgent tool (03-goals.md) |

Handy setup commands:
- `time set 13000`, `weather clear`, `difficulty hard`, `gamerule minecraft:spawn_mobs false`
- `item replace entity @s armor.chest with minecraft:diamond_chestplate`
- `execute at @s run summon minecraft:skeleton ~8 ~ ~`
- `execute in minecraft:the_nether run tp @s 0 80 0`. This lands inside rock, so prefer giving a portal kit and the `portal` goal.
- `execute at @s run setblock ~ ~ ~ minecraft:end_portal`. This sends the bot to the End platform at once; `end-fight` uses it.
- `effect give @s minecraft:regeneration 30 2`
