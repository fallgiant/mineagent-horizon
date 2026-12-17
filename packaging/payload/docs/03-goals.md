# Giving the bot goals

There are four ways to give the bot work, from simplest to most flexible:

1. **Presets**: `mineagent goal <preset>`
2. **Campaigns**: ordered stages with conditions, from a JSON file
3. **Any tool**: `mineagent call <tool> key=value …`
4. **In-game chat** from a trusted player: `!mineagent <BotName> <tool> key=value …`

The bot does one piece of top-level work at a time. If it is busy, a new goal is refused with `busy` or `campaign_busy`. Add `--replace`, or run `mineagent stop` first.

## 1. Presets

```sh
mineagent goal --list
```

| Preset | Does |
|---|---|
| `credits [--fresh]` | The whole game: wood → tools → food → iron → portal → Nether (blaze rods, pearls) → eyes → stronghold → dragon → credits. Use `--fresh` in a new world so it uses its fresh-world strategies |
| `iron [count=N]` | Get to (smelted) iron |
| `tools` | Craft a tool set |
| `food` | Gather food |
| `portal` | Build and light a Nether portal |
| `eyes [count=N]` | Nether trip for blaze rods and pearls, then craft eyes of ender |
| `dragon` | Fight the dragon. Start it in the End with gear; see the `end-fight` scenario |
| `resource ITEM [COUNT]` | Collect an item, e.g. `resource oak_log 16`, `resource cobblestone 64` |
| `route X,Z X,Z …` | Walk waypoints in order (`X,Y,Z` also works) |
| `goto X Y Z` / `goto X Z` / `goto Y` | Pathfind to a block, a column or a height. It may dig, pillar, bridge and swim on the way |
| `follow PLAYER [DIST]` | Follow a player |
| `guard PLAYER` | Stay near a player and fight what attacks them |
| `mine BLOCK [COUNT]` | Mine nearby blocks, e.g. `mine iron_ore 8` |
| `shelter` | Wall in where it stands (roof too when something overhead can hold it). Needs a clear spot, not a corner of trees |

Useful flags:
- `--seconds N` caps a campaign's run time.
- `--note "text"` records the goal text, which shows on the overlay.
- `--dry-run` prints the tool call instead of sending it, a good way to learn the JSON.

## 2. Campaigns

A campaign is a list of up to 128 **stages**, run in order. Each stage has a `goal` (`resource`, `food`, `tools`, `iron`, `portal`, `eyes`, `dragon`, `route` or `credits`) plus that goal's options.

```json
{
  "seconds": 1800,
  "maxAttempts": 20,
  "autoShelter": true,
  "autoRespawn": true,
  "maxRespawns": 2,
  "stages": [
    {"goal": "resource", "item": "birch_log", "count": 4},
    {"goal": "resource", "item": "birch_planks", "count": 8,
     "when": [{"kind": "inventory", "item": "birch_log", "count": 2}]},
    {"goal": "tools", "allowBreak": true},
    {"goal": "iron", "count": 3, "retryLimit": 3, "failurePolicy": "recover"},
    {"goal": "route", "waypoints": [{"x": 0, "z": 0}]}
  ]
}
```

```sh
mineagent campaign my-campaign.json
mineagent call agent.campaign_status      # phase, stage, steps, attempts, last result
mineagent call agent.campaign_cancel
```

Stage options:
- `when` / `unless`: conditions on inventory, health, food, block, position or entity_defeated. A stage is skipped unless they hold.
- `retryLimit`.
- `failurePolicy`: `recover`, `retry` or `stop`.
- `allowBreak` / `allowPlace`: may it dig and build.

Campaign options:
- `seconds`, `maxAttempts`.
- `autoShelter`: build a shelter at night or when in danger.
- `autoRespawn` and `maxRespawns` (1–5).
- `credits` must be the last stage and unconditional.

Single-stage shortcut: `{"goal": "iron", "count": 3}` without `stages`.

## 3. Any tool

```sh
mineagent call agent.tools                  # list every tool with its arguments
mineagent call baritone.goto x=100 y=64 z=-20 allowBreak=true
mineagent call baritone.mine 'blocks=["minecraft:coal_ore"]' quantity=16
mineagent call crafting.craft item=minecraft:crafting_table count=1
mineagent call combat.start player=Steve mode=legit   # consent rules apply, see below
mineagent call agent.job_start '{"tool":"baritone.clear_area","requestId":"dig1","arguments":{"from":{"x":0,"y":60,"z":0},"to":{"x":4,"y":63,"z":4}}}'
mineagent call agent.survival_status        # reflexes: lava, fire, drowning, falls
```

Values are parsed as JSON where they look like JSON (`true`, numbers, `[...]`, `{...}`). A single `{...}` argument is taken as the whole argument object.

Main tool families:
- `baritone.*`: navigation, mining, building, farming, exploring, elytra.
- `combat.*`: fights, guard, self-defense.
- `inventory.*`, `crafting.*`, `furnace.*`, `station.*`: items and crafting.
- `agent.*`: goals, campaigns, missions, jobs, watches, events, trace.
- `world.*`: blocks, entities, players.
- `player.*`: look, eat, respawn, use items.
- `chat.*`: read and send chat.

## 4. From in-game chat

Players in the bot's trust list can type in chat (server or LAN):

```
!mineagent BotName status
!mineagent BotName stop
!mineagent BotName baritone.goto x=10 y=64 z=-5
!mineagent BotName agent.campaign_start goal=iron count=3
!mineagent BotName baritone.follow player=YourName distance=3
!mineagent allow-combat BotName        # consent: lets the bot fight YOU (trusted players need it)
```

A `/msg BotName <command>` whisper works without the `!mineagent BotName` prefix. Manage the trust list:

```sh
mineagent trust add YourName           # all bots; -i for one
mineagent trust list
```

Then restart the bot (`mineagent quit`, `mineagent play …`). Trust is stored in `<instance>/config/mineagent.json`.

## Goal text (the checklist)

`agent.goal_set objective="…"` records a human-readable goal with a checklist. It doesn't make the bot act by itself. AI agents use it to track their plan, and the overlay shows it.

## Combat rules

- The bot never attacks a **trusted** player unless that player has granted consent (`!mineagent allow-combat BotName`).
- It fights untrusted players and mobs when told to. With `combat.self_defense enabled=true` it fights back on its own.
- Continuous fight orders survive deaths until cancelled with `combat.stop cancelContinuous=true`.
