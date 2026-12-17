# Debug overlay

A panel on the right side of the game window that shows what the bot thinks it is doing, updated four times a second.

## Turning it on and off

| How | |
|---|---|
| **F8** in the game | After clicking into the window once. Rebind it under Options → Controls → MineAgent → "MineAgent debug overlay" |
| `/mineagent-overlay` in chat | Works on any keyboard layout; handled locally, never sent to the server |
| `mineagent overlay on` / `off` / `toggle` | From a terminal |
| `{"tool":"mineagent.debug_overlay","arguments":{"enabled":true}}` | On the bot's socket. With no argument it toggles |

The overlay starts hidden each time the game starts, and scenarios turn it on. It hides with F1 like the rest of the HUD. It only reads the bot's state, so drawing it never changes what the bot does.

## Reading it

```
MineAgent debug
bot       mineagent-bot-1 · mineagent-horizon 0.1.0 · overworld
self      hp 18.0/20  food 17  air 300  xyz 102.3 64.0 -40.5
campaign  gathering · stage 2/5 (iron) · steps 41 · attempts 1
mission   iron · mining · step 12/400 · next {"kind":"mine",...}
goal      Beat the game on the test server · next assess
job       baritone.clear_area · {...progress...}
nav       moving · task goto · goal 120 ~ -35 · path 14/52 · replans 1
combat    swing / strafe · target 4211 · attacks 6 crits 2
reflex    lava · target 101 63 -41
keys      forward sprint attack
trace     12:03:55 navigation_started {"goal":...}
trace     12:03:58 tool {"ok":true,"tool":"agent.campaign_start"}
```

Only lines with something to say appear: no campaign line without a campaign, no combat line while idle.

| Line | Meaning |
|---|---|
| `bot` | Instance, mod version, dimension |
| `self` | Health, food, air, position. `airborne` while falling or jumping, `DEAD` on the death screen |
| `campaign` | Campaign phase (`gathering`, `resting`, `preparing_bed`, `evading_mobs`, `awaiting_respawn`, …), current stage and its goal, planning steps, attempts. After it ends: `ended: <phase> · <reason>` |
| `mission` | The bounded objective the campaign is running: goal, phase, step / max steps, next planned action |
| `goal` | The human-readable goal (`agent.goal_set`) and its next checklist step |
| `job` | A detached job such as area clearing, with progress |
| `nav` | Pathfinder state (`idle`, `moving`, `arrived`, `failed:<reason>`), task (goto / follow / mine), target, path index / length, replans. Many replans mean it keeps getting blocked |
| `combat` | Attack and movement states, target entity id, attacks and critical hits |
| `reflex` | An active survival reflex: `lava`, `fire`, `suffocation`, `drowning`, `falling`, and where it is escaping to. Reflexes override everything else |
| `keys` | Keys the mod is holding right now |
| `trace` | The last five controller decisions (time, kind, data). `mineagent trace` shows more |

## When the bot looks stuck

- `nav failed:…`: it couldn't path there. Try `allowBreak=true allowPlace=true`, or a nearer target.
- `nav moving` with replans climbing and position not changing: blocked terrain. `mineagent trace` shows the replan reasons.
- `campaign` steps not increasing: the planner is waiting on something. `mineagent call agent.campaign_status` shows `lastResult`.
- No `keys` and nothing active: it's idle. Give it a goal.
