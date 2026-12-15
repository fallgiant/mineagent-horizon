# Faster audited credits runs

The first milestone is a repeatable finish from an empty inventory in a fresh random Survival world. Optimize the fraction finishing within the time budget first. Optimize elapsed time within that constraint. These are proposed routes and test contracts. No route below establishes a successful run.

## Start with the expensive decisions

| Priority | Decision | Evidence to switch routes | Abort or fallback |
|---|---|---|---|
| P0 | Stop repeating a failed action | Same dimension, target, unmet deficit and inventory signature recur twice without progress | Repair the specific missing prerequisite, then move to a different observed site. Never let a new mission ID erase the failure. |
| P0 | Repair a ruined portal or cast its missing blocks in place | A reachable dry foundation, ordinary obsidian rim cells, safe fluid sources, ignition and blocks for a mold | Preserve completed cells. If fluid isolation fails, use the existing diamond pick and mined obsidian path. |
| P1 | Use a visible structure to skip mining and food trips | An accessible village, wreck or portal chest on the current route and room for the required drops | Stop at the first unsafe approach or empty useful inventory. Return to tree, stone, furnace and food acquisition. |
| P1 | Interleave pearl acquisition with fortress travel | Reachable adult piglin, surplus gold and a protected collection point, or an isolated Enderman with a dry escape route | Stop spending gold at a fixed cap. Resume the existing hunt without forgetting the return portal. |
| P1 | Save eyes by choosing where to throw again | Two observed flights, enough angular separation and an unobstructed pickup route | Reject unstable fixes. Move laterally and take another observation only above the frame reserve. |
| P2 | Stage the End approach around verified exits | Known landing, retreat path, food, blocks, usable bow and ammunition | Return to cover between attempts. Require current-run dragon evidence and the actual win screen. |

### P0. Give each failed attempt a price

In the observed credits run, a private two-ingot smelt spent all 2,201 ticks in a job that never placed the furnace. A full hotbar forced a swap from slot 11 into slot 7. Closing the temporary inventory cancelled the queue. The fix in `f31ccb2` and FleetLab regression in `569bc05` demonstrate why a stage timer by itself is too coarse. The regression completed in 460 job ticks, including both smelts and recovery.

Track a progress signature per operation. For smelting use the actual selected item, confirmed placement, loaded inputs, burn or cook progress when available, collected output and recovered furnace. A menu opening then closing without a changed slot does not reset the timer. Give selection and placement separate budgets from cooking. On refusal or uncertain consumption, resurvey inventory and ownership before any repeat. Suspend the timer while a survival override owns inputs. Record wall time separately so interruption still counts in the benchmark.

Score routes by estimated remaining ticks plus expected recovery ticks and a penalty for previous failures. Seed those estimates from observed action durations on the same build. Reject unsafe candidates before ranking. Require a clear gain before changing a route in progress, and keep the current route while an inventory or fluid transaction is unresolved. If the controller lacks observations, propose one short scouting leg with a return waypoint. Re-evaluate on new terrain or inventory evidence.

### P0. Build a portal around the cheapest existing cells

`progression.rs::Survey::portal` already recognizes a complete rim. The current `portal/casting.rs` makes obsidian for later mining and the progression branch requires tier 4. A direct-frame route could avoid the diamond search. [Mojang describes ruined portal loot and incomplete frames](https://www.minecraft.net/en-us/article/ruined-portal) and [water over lava producing obsidian](https://www.minecraft.net/en-us/article/spawning-and-dying). The mold and placement sequence below need version-specific trials.

1. Enumerate both orientations of the existing ten-cell `portal.rs::RIM` around exposed obsidian, then freestanding alternatives. Reject crying obsidian on required cells, blocked interiors, unsupported access, unknown drainage and any site whose failure would flood the player's exit. Compare missing rim cells, reachable independent lava sources, bucket trips, safe standing positions and temporary support cost.
2. Prefer repairs with carried obsidian. Otherwise use a nonflammable mold beside the pool. Require an isolated water supply and enough reachable source blocks for the remaining cells. Start with two buckets to separate water recovery from lava transport. A single-bucket sequence is a later optimization.
3. Prove the mold on the lowest missing cell. Verify the empty cavity, adjacent flowing water, target face and retreat lane before each pour. Confirm both the bucket transition and ordinary obsidian at the exact coordinate. A cobblestone plug, a lost water source or a stale pick ends that attempt. Never pour again based on a timeout alone.
4. Repeat bottom-up with a dry escape after every layer. Drain the aperture, recover the water and delegate ignition to the existing portal builder. Count only observed portal blocks followed by actual dimension change. Record both ends of the link.

### P1. Make exploration pay for several deficits

Use a short loop around the next useful visible landmark. A surface chest can save a furnace cycle, a ruined frame can reduce the bucket budget, and a food stop can remove a later detour. Only inspect containers in the dedicated fresh solo campaign. Walk to a verified interaction face, read a real menu, take only useful stacks and verify transfer by inventory delta. Skip a submerged wreck without a tested air return path. Do not infer contents from structure type. Keep ordinary gathering as the baseline. The [community speedrun guide](https://minecraft.wiki/w/Tutorial%3ASpeedrun) describes coastal openings, but its historical routes and loot assumptions need testing on the pinned build.

In the Nether, retain a breadcrumb chain of dry, reversible stands back to the entry portal. Score detours relative to that chain. A visible Nether brick corridor is a search cue, never proof of a blaze spawner. Count rods and pearls only after pickup. Combine surplus gold barters with safe pauses during the fortress search. [Mojang's Java Nether update](https://www.minecraft.net/en-us/article/nether-update-java) describes piglin bartering and aggression around gold and chests. Require an adult, non-hostile, non-brute target with a stable ID and no nearby threat. Offer one ingot, wait for the observed exchange and collect actual drops. Stop after four offers per encounter initially, on lost sight, or on a hostile transition. Do not include hypothetical pearls in the eye budget.

### P1. Spend distance before spending another eye

Extend `endgame.rs::Bearing` with an uncertainty estimate. Fit each direction from several observed points on the same flight. Reject crossing tracks, stationary observations and backward intersections. Perturb each bearing by its observed spread and intersect again. If the candidate locations disagree widely, choose a dry lateral waypoint that maximizes expected crossing angle per travel tick. Reuse a recovered eye only after inventory confirmation. Keep twelve eyes available until the observed portal room establishes the number of empty sockets. [Mojang documents eye breakage and portal activation](https://www.minecraft.net/en-us/article/stronghold).

Near the estimate, prefer visible stone-brick entrances and traverse connected rooms with a visited-door ledger. Record blocked branches and the last safe landing before descending. A bearing indicates the structure, so require actual frames before dispatching socket interactions. If a frame is unloaded, approach for a fresh view before deciding how many eyes to use.

### P2. Preserve a way home through the End

Budget arrival scaffolding separately from tower materials and keep a route back from each firing position. Use the existing island landing and crystal arc checks. Track a crystal as unresolved until observations confirm removal while its area remains loaded. Use a second angle after repeated blocked shots. Reassess food and ammunition before every move. Track the dragon separately from the exit portal. After verified defeat, direct the bot to the active exit, then require the same run's win screen and audit evidence. A vanished entity, disconnect, or old advancement is insufficient.

## Integration contract

Keep the existing public entry point `agent.campaign_start({"goal":"credits"})`. Route hints below are proposed **internal** `next` objects. Coordinates are illustrative. They must come from normal observations in that run.

```json
[
  {"kind":"repair_rim","observedAt":[12,68,-7],"axis":"x","missing":[[13,71,-7]],"mode":"place"},
  {"kind":"cast_frame_cell","observedAt":[13,71,-7],"source":[18,67,-9],"stand":[12,70,-6],"expected":"minecraft:obsidian"},
  {"kind":"collect_supplies","observedAt":[5,66,9],"want":{"minecraft:iron_ingot":3,"minecraft:bread":4}},
  {"kind":"barter_once","targetUuid":"observed-uuid","maxSpend":1,"returnTo":[9,61,2]},
  {"kind":"bearing_baseline","stand":[95,72,52],"reserve":12}
]
```

- `progression.rs` emits a hint with prerequisites and verification evidence. `brain/mission.rs` continues to own ordinary gathering, crafting, smelting and eating. Use carried totals in planning and additional output counts for workshop jobs.
- `brain/campaign.rs` handles each tool-less hint at the existing handoff beside `cast_obsidian`, `build_portal` and `Endgame::next`. Reuse the `Option<(String, Json)>` interface. Return one action per tick, `walk` for movement, `game.get_state` for an intentional wait, and `None` only to hand control back for replanning. Pass the stage's actual terrain permissions. Keep pending receipts ahead of new planner actions and behind emergency overrides.
- Bind each pending action to the campaign, stage, dimension, observed coordinate or entity, inventory baseline and expiry. On cancellation, dimension change or target loss, discard unresolved intent and resurvey before repeating. Log the before and after evidence, elapsed ticks, reason for abandoning a route and the chosen fallback.
- Use existing verified movement, building, menu and interaction operations. If a requisite interaction lacks an adapter path, return an explicit unsupported reason and choose the fallback. Do not send invented tool names through the bridge.

## Parallel work and live gates

| Owner and isolated file area | First test | Live gate and failure injection |
|---|---|---|
| Route selection in a new `brain/routes.rs` | Replay repeated menu loops, valid long smelts and interrupted selection | Repeat guarded FleetLab `full_hotbar` and occupied furnace cases. Reject duplicate clicks and preserve stations on interrupted cleanup. |
| Frame construction in `portal/frame.rs` | Enumerate rotated partial rims, blocked cells, source loss and ambiguous bucket transitions | In disposable fixtures check two orientations, repaired and freestanding frames, losing a source mid-route and a blocked exit. Check actual portal cells, drained interior and inventory deltas. |
| Structure collection in `brain/supplies.rs` | Replay empty, full, changed and mismatched menus | Verify partial transfers, a full inventory and a closed menu. No second transfer after a lost receipt. |
| Nether routes in `endgame/nether.rs` | Test adult and baby distinction, interrupted barter, disappearing drops and an obstructed return | Measure verified pearls per ingot and ticks per recovered rod. Require safe exit even on zero useful drops. |
| Stronghold work in `endgame/bearings.rs` | Feed noisy, duplicate, parallel and crossed flight tracks | Use manually validated flight observations from completed trials and fresh blind runs. Record eyes lost, distance walked and rooms revisited. |
| Independent evaluator under `tools/qa` | Reject stale wins, incomplete logs, missing stages and world changes | Use `credits.py` on dedicated profiles with fresh random worlds, baseline and candidate builds interleaved. Retain failed worlds and raw logs. |

One integrator owns shared declarations, planner, campaign dispatch and cancellation. Run offline tests first, then isolated fixtures. Fixture setup belongs exclusively to disposable labs. During scored Survival runs, use no commands, seed or map lookups, save-derived directions, teleports, grants, external world inspection or human intervention. Post-run audit data must never feed planning.

Predeclare a time budget, concurrency and build hashes. Start with five fresh runs per build to expose blockers. Follow with at least 30 independent candidate runs for reliability reporting. Preserve every timeout, death, crash and incomplete audit in the denominator. Report a confidence interval, milestones reached, time to each milestone, deaths, repeated failures, and elapsed wall time including setup interruptions. Publish finish times alongside completion rates. Track frame-route eligibility separately to avoid crediting a fallback win to an untested shortcut. Stop increasing concurrent clients if tick rate or input acknowledgments degrade. A successful fixture proves only that specific operation.
