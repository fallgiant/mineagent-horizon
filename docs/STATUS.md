# Horizon MineAgent verification

The reference is the December 15 fleet bridge with SHA-256 `ef0e9f4296d986a369d4a38588bd7550b93840ea9dbd46f924f2dff1ecab8ff8`. Horizon targets nightly `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`, Minecraft 26.3. The original Fabric fleet remains available. The Rust build uses native equivalents and its own performance settings. Fabric jars do not load into it.

## Running the installed build

Run `horizon-multi 5` to open five independent profiles at their title screens. Use `horizon-multi --status` to list responding instances. Each instance has separate saves, trust settings, goals and sockets. Pass `instance` explicitly to tools whenever multiple games are running. A shared online server needs a separate account per player. The launcher reads its build ID from `~/.local/state/horizon-mineagent/native-version`.

## What the tests establish

| Area | Observed result |
|---|---|
| Launcher and MCP | Five installed profiles opened together and reported distinct epochs alongside two QA worlds. All five were verified at title. An ambiguous call was rejected. Screenshot capture wrote a PNG. |
| Catalog | All 102 pinned bridge names and four adapter names resolve in the Horizon MCP. This checks names only. The six Meteor calls manage native auto-eat, auto-armor and auto-totem policies. They start disabled and last one session. Screenshot and multiplayer disconnect are adapter calls. Disconnect requires explicit configuration. |
| Differential tests | 1,345 discovery responses, 4,759 excavation decisions and 6,000 recovery and evidence events matched the pinned implementation. |
| Local survival fixtures | All 15 field cases passed in one lane. These include crafting, borrowed tables, smelting, occupied furnaces, hunger, air, inventory, drops, rollback and cancellation. All six inventory and interaction cases, four builder cases, nine mission cases, and three elytra checks passed. |
| Movement | 12 navigation and seven parkour and ladder courses passed. The 45° back-strafe straight bridge averaged 3.04 placements/s over nine runs versus 2.35 originally. Ten longer runs covered split stacks, forced resupply, straight and diagonal paths. All 208 placements were checked with zero falls. These courses used a catch floor. |
| Rescue | 20- and 30-block water saves and a slime landing retained full health. Lava escape succeeded at 4 HP. Small timing changes and unfamiliar terrain still need testing. |
| Farming | Wheat and carrot checks exposed random growth. The fixture now restores random tick speed after a controlled run. A separate wheat receipt failed intermittently before three successful repetitions. |
| Combat | 13 controlled mob trials per mode exercised sword, axe, shield, mace, bow, crossbow, trident, web, fire, drop, wind, elytra and crystal actions. Separate loopback duels used two fighting clients and vanilla server scores. After earlier stalemates, all eight mirrored sword and axe/shield bouts finished with a registered kill. A mirror match does not measure skill against human opponents. |
| Campaign | A four-stage guarded chain gathered birch, skipped a conditional step, crafted planks and returned home. The end-to-end credits runner has started multiple fresh worlds. It has not verified a full game completion. |

Results span successive builds. Individual passes do not establish parity across arbitrary worlds or all original Baritone commands. Boat transitions, complete dimensions and advanced PvP against skilled humans remain open.

## Running a campaign

Call `agent_campaign_start` with a goal or ordered stages. A campaign is bounded by time and attempts. Check `agent_campaign_status` for observed progress and use `agent_campaign_cancel` to stop. A simple conditional example follows.

```json
{
  "instance": "horizon-2",
  "seconds": 900,
  "maxAttempts": 20,
  "stages": [
    {"goal": "resource", "item": "birch_log", "count": 2},
    {"goal": "resource", "item": "birch_planks", "count": 8,
     "when": [{"kind": "inventory", "item": "birch_log", "count": 2}]},
    {"goal": "tools", "allowBreak": true}
  ]
}
```

Choose up to 128 stages from `resource`, `food`, `tools`, `iron`, `portal`, `eyes`, `dragon`, `route` and `credits`. Routes accept up to 64 waypoints. Ordinary stages support `when`, `unless`, `retryLimit` and `failurePolicy` (`recover`, `retry` or `stop`). Credits must be unconditional and last. Use campaign-level `autoShelter` and `autoRespawn` to opt into those behaviors. With respawning enabled, `maxRespawns` accepts 1–5 and defaults to two.

For the full survival objective use `{"instance":"horizon-2","goal":"credits"}`. The independent test creates a new save and refuses creative mode, starting items, unauthorized input and missing audit evidence. It requires the End, a win screen and persistent dragon and credits records. A timeout or partial milestone is a failure. Saved worlds remain available for debugging. The audit assumes a trusted client and exclusive access to its native socket.

```sh
V=$(cat ~/.local/state/horizon-mineagent/native-version)
python3 -B tools/qa/credits_lab.py "$V" --instance mineagent-credits-1 --seconds 14400
```

The optional `--seed` reproduces terrain in a fresh save. See [private duel protocol](duel.md) for independent server scoring. All other destructive regression fixtures require solo local FleetLab worlds. Never point them at personal saves.
