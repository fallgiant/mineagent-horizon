# Horizon MineAgent verification

## December 20 accelerated trials

**Fresh survival streak remains at 0/3.** Three unassisted starts reached the Nether. One lost equipment to an Enderman and later fell in lava. The second exhausted its search on a Nether shelf. On replay the bot left the corner, circled the shelf and died to a ghast fireball. The third reached the Nether after 486 wall seconds and stalled on a warped canopy for over 13,000 ticks. Replays and supplied fixtures are excluded from the streak.

* [Supplied Nether trials](results/dec20/nether-v233.jsonl) on build 233 passed both orientations of the eight-step descent and horizontal tunnel, with 19 and 14 verified cuts respectively. The first attempts exceeded the 25-tick sample gap and were rejected. Concurrent telemetry kept the repeat trials within that limit. In a separate test, the bot blocked a ghast shot and stayed on the ledge with 19.58 health. These trials isolate traversal and defense. Fortress discovery and bartering remain unproven on random seeds.
* [Parkour](results/dec20/parkour-v229.jsonl) on build 229 crossed the shallow trench in 35 ticks with a jump and 47 with jumping disabled. It routed around the deeper trench in 44 ticks. Each result is a single trial at a requested 100 TPS.
* [Shovel-free portals](results/dec20/edge-v238.jsonl) on build 238 passed all four orientations on the standard bank at 100 TPS. The bot entered the Nether in 905–935 game ticks (9.15–9.36 wall seconds). All four fan trials failed independent verification of the lava pickups. The records omit coordinates and session identifiers.
* [Fan layout rerun](results/dec20/fan-v240.jsonl) on build 240 passed four orientations at 100 TPS in 851–956 ticks. Each trial recorded ten distinct lava pickups. Faster sampling preserved transient bucket evidence. Repeated reports of one click count once and must agree apart from the native observation clock. These trials used supplied kits.
* [Two-deep lava](results/dec20/lava-v229.jsonl) on the same build used one support block, mined and collected one obsidian, recovered water and took no damage. This verifies one pickup on a prepared bank. A full portal requires additional steps.
* [Supplied End](results/dec20/end-mixed-v220.jsonl) on build 220 reached credits in 190.01 wall seconds at 99.99 TPS. One bed dealt 19.99 damage before the bot switched to crystal removal and conventional combat. The input sequence stayed at 37, and the save recorded both the kill and credits. A subsequent cycle-only trial on build 229 dealt 32.76 damage with one bed and missed the cycle.

The [eleven supplied End reports](results/dec20/cycles-13-23.jsonl) cover runs 13 through 23 in order across successive development builds. Trial 1 is the mixed victory above. None of the ten subsequent cycle tests demonstrated a one-cycle kill. Trial 11 recorded three bed hits for 120.591 damage. Earlier bow use disqualified the attempt, and the controller later stopped after detecting an unsafe position.

The [next cycle trial](results/dec20/cycle-24.jsonl) on build 244 confirmed one inbound hit for 28.027 damage before the next action was blocked. The dragon recovered that health. Across runs 13–24, no trial confirmed a one-cycle kill.

[Six checkpoint replays](results/dec20/replays.jsonl) showed specific recoveries. All six later timed out before credits. The exit codes in this file describe clean client shutdown.

* The miner escaped a side-fed shaft from Y=27 and entered the Nether 23.34 seconds after replay launch.
* Two full inventories produced cooked chicken and a diamond pickaxe respectively, with the furnace or crafting table back in inventory.
* The mangrove crossing ended with the boat recovered after 40.48 blocks of displacement. The food search subsequently stalled.
* The two Nether replays escaped a canopy and a separate ledge. The latter visited 57 sampled positions but repeatedly rejected routes and failed to find a fortress.

Build 244 uses source `65fbed8` and development selector `native-7ec3f5b-7f4ef2b602a1`. Its integrated run passed 2,235 core tests and 1,157 Python tests. The 18 native adapter tests passed separately on build 242. The installed fleet remains on build 209.

The lab requests 200 TPS for fresh trials and 100 TPS for focused replays and fixtures. The client confirms simulation speed before handoff. Actual throughput varies with load. Trial clocks, inventory checks, the input audit and saved-world checks remain separate. Development builds use the isolated test selector.

## Installed fleet

The December 18 fleet selector was updated to `native-7ec3f5b-f1857ad38446` with bridge SHA-256 `95bed7e30cf567ed39a38b59b38f719a75eb59ce9f9a53c32088fe2307f5edb0`. Horizon targets nightly `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`, Minecraft 26.3. The original Fabric fleet remains available. The Rust build uses native equivalents and its own performance settings. Fabric jars do not load into it.

Build 209 comes from `f4ae895`. The integrated suite passed 2,066 Rust core tests, 15 native adapter tests and 1,087 Python tests. This version protects named inventory stacks, reserves cooking space and remembers the route back to unfinished End portal frames.

The [supplied portal-room trial](results/dec18/portal-room-v216.jsonl) on build 216 (`dc22c2b`) reached the End in 76.19 seconds with 20 health. After silverfish interrupted the last eye, the bot returned and finished the ring. The independent audit confirmed 12 eyes consumed, nine active portal cells, one dimension transition and a clean shutdown. This checkpoint starts near the ring and excludes stronghold discovery and the fresh-world streak.

The [supplied mixed End trial](results/dec18/end-mixed-v205.jsonl) on build 205 reached credits in 1,399.4 seconds. One bed hit dealt 36.05 damage. The bot cleared the crystals and finished the fight after the bed setup failed. The input sequence remained at 36. The saved-world audit confirmed the dragon kill and credits. This is a fallback win with a supplied iron kit and contributes zero fresh wins.

The [sulfur recovery replay](results/dec18/sulfur-recovery-v205.jsonl) on build 205 climbed from Y −12 to Y 65 at full health in 163.13 seconds. The original run failed after 229 retries without movement. The replay reached its time limit while scouting. Neither counts toward the streak.

The [low-ceiling lava trial](results/dec18/shelf-v201.jsonl) passed in 285.849 seconds on build 201. The server recorded ten obsidian mined and zero damage. MineAgent lit the portal and entered the Nether without mining the roof or floor. This supplied test is ineligible for the streak.

The [supplied conventional End finish](results/dec18/end-conventional-v197.jsonl) on build 197 reached the win screen at 1,117.31 seconds with 20 health. All ten crystal caps cleared, the server confirmed the boss absent and the player input sequence stayed at 36. The agent spent 67 arrows and kept all six beds. The mixed-fight verifier rejected this run because it lacked bed damage. The persisted-save check did not run. This checkpoint contributes zero fresh wins.

Build 197 comes from `d65ad8e`. The integrated suite passed 1,981 Rust and 1,072 Python tests. It includes shielded End defense, a bounded extension for verified beds on late dragon approaches, and escape checks before exposed crystal shots. Neither a reliable one-cycle nor a fresh credits win is established.

The supplied Nether chain on build 196 repeated the first empty blaze drop, collected a rod at 67.832 seconds and held ten nuggets at 111.983 seconds. After crafting an ingot, the player died under renewed fire before trading. This failed trial cannot establish barter or eye production. The setup and independent checks live in [portal_barter_lab.py](../tools/qa/portal_barter_lab.py).

Build 193 comes from `f091832`. The integrated suite passed 1,951 Rust and 1,065 Python tests. This build adds a temporary refuge during prolonged unarmed pursuit, recognizes lower doorways in strongholds and keeps funded diamond searches underground. Fresh runs have yet to demonstrate three consecutive wins.

Build 189 comes from `4bd8545`. The integrated suite passed 1,929 Rust and 1,064 Python tests. After 605 seconds of repeated trips over the same narrow bank on the older client, the [island replay](results/dec18/island-v189.jsonl) recorded a crossing at 99.39 seconds, a landing at 102.06 seconds and gathering on the mainland at 107.73 seconds. It retained full health and air in these observations. This resumed trial is ineligible for the streak.

The [interrupted portal test](results/dec18/interrupted-cast-v188.jsonl) on build 188 added a stationary zombie after seven casts. The controller paused and retained the original seven blocks. It resumed progress 72 ticks after the fixture removed the threat, ignited the ten-block frame after 136.246 seconds and entered the Nether after 144.963 seconds at full health. The kit, lava pool and mob were supplied. The fresh streak excludes this result.

The [packed inventory trial](results/dec18/full-pack-v184.jsonl) on build 184 started with every slot occupied. The bot crossed a supplied bastion bridge and moved the sole ingot from storage to its selected hand before payment. The trade returned two leather in 13.091 seconds. This verifies collection with a full pack, without establishing pearl supply or a natural bastion route.

Build 183 comes from `d39c831`. All 1,895 Rust and 1,044 Python tests passed. A fresh run on build 181 failed after 232 unchanged retries over 630 seconds. The [gravel replay](results/dec18/gravel-v183.jsonl) reached a solid foothold within 30 observed ticks and moved 83 blocks horizontally by 43.59 seconds with full health. The replay began with a water survey. Iron acquisition and an unaided win remain unverified by this test.

The [Nether emergency meal trial](results/dec18/nether-meal-v182.jsonl) on build 182 started with 1.78 health and 10 hunger. In 540 ticks the bot cooked and ate two chickens, recovered its furnace, reached 20 hunger and healed to 2.78 health. This supplied scenario is ineligible for the fresh streak.

Build 179 comes from `42b0657`. The integrated suite reported 1,864 Rust and 1,024 Python tests passing. The stranded desert run had spent 616 seconds on 227 retries. Replaying its food search on this build consumed one sandstone and climbed from Y55 to the surface at Y63 in 8.77 seconds at full health. Separately, the Nether shelf replay ascended from Y66 to Y73 in 31.64 seconds. Both used existing saves and are ineligible for the fresh streak.

The [iron pocket trial](results/dec18/iron-pocket-v176.jsonl) on build 176 reproduced the armor-stage iron survey in 1,875 translated blocks. The bot rejoined the open shaft, placed five server-confirmed cobblestone supports and stepped onto the landing in 110 ticks without taking damage. The surrounding terrain and kit were supplied. The original save replay switched objectives to water on restart and cannot verify the iron fix.

The supplied build 173 iron-kit ground-cycle trial exhausted 1,200 seconds with the dragon at 22.5 health and all six beds unused. The first approach arrived about 49 seconds after the landing timeout. All ten crystals were gone. This trial did not reach credits.

Build 174 comes from `5a460a1`. All 1,835 Rust tests and 1,018 Python tests passed. The [basalt island replay](results/dec18/basalt-v174.jsonl) reached the mainland at 78.07 seconds using 82 cobblestone. It climbed a 27-block spiral and shifted the bridge nine blocks to reach a stepped shore. All 56 campaign samples through landing recorded full health and hunger. The trace uses positions relative to the first sample. This proves one outward crossing on a resumed save. The return and fortress search still need verification.

Build 173 comes from `992a59b`. All 1,828 Rust tests and 1,017 Python tests passed. A village path above water held a fresh run at the same position for 603 seconds across 223 retries. On replay, the new build moved over 16 horizontal blocks by 9.55 seconds without breaking or placing blocks. This replay is ineligible for the streak.

Build 172 stepped off the active Nether portal onto the sheltered basalt apron by 4.99 seconds in a resumed world. A distant neutral strider rider had previously blocked the exit. Reaching the apron still left the bot stranded over lava. Build 171 passed the previously blocked stronghold stair door but timed out before finding the portal room.

Build 164 comes from `00b16f4`. Its 1,770 Rust and 999 Python tests passed. The replay of the stranded riverbank save left the bank after a single dirt cut and moved over 60 blocks within 94 seconds. It was a resumed game. The fresh streak remains unverified.

The [supplied End fallback trial](results/dragon/v161-supplied-fallback-timeout.jsonl) on build 161 exhausted its bed budget, cleared all ten observed crystal caps and timed out at 1,200 seconds with the dragon at 94.75 health. This is separate from the earlier successful supplied bed trial.

## Completion requires three consecutive unassisted wins

Run [credits_streak.py](../tools/qa/credits_streak.py) on the same pinned build for three consecutive fresh Normal survival worlds. The runner draws each seed independently in the credits lab, registers the new world before launch and rejects duplicate seeds. Each player starts with an empty inventory, commands disabled and no bonus chest. Native survival respawns are permitted. Human input, supplied gear, a selected seed, a resumed world, a timeout, a crash or a failed audit breaks the series. Begin a new series at zero. Never combine wins across series.

Each win requires End entry, observed credits, a matching saved world and player, and clean shutdown. The runner rechecks all three saves after the third win. Retain the full evidence folder and all three world directories. The general survival report counts individual wins and cannot certify a streak. Movement and combat benchmarks remain separate requirements.

Use a bounded visible lab on the private agent desktop. The time limit applies per world. The runner stops at the first failure. Replay evidence with the second command.

```bash
python3 -B tools/qa/credits_streak.py VERSION --instance mineagent-credits-7 --seconds 14400
python3 -B tools/qa/credits_streak.py --audit /absolute/path/to/streak-xxxxxxxx/series.jsonl
```

Keep qualifying games at normal speed. On this build the local server and client have separate clocks. A higher server tick rate changes the number of client decisions per server tick, and mission deadlines use elapsed wall time.

## December 18 checkpoint results

These trials used supplied items or resumed worlds. None counts toward the fresh streak.

* In the [supplied End trial](results/dragon/v158-supplied-zero-observed.jsonl), six beds dealt 213 damage before the first perch. The bot reached credits at 206.77 seconds with all ten crystals intact and no missed tracking intervals. The harness expected a switch to normal combat and stopped before inspecting the save. [Timing and audit details](dragon-timing.md) explain the limits of this result.
* In a mixed Nether checkpoint the bot collected one pearl from an Enderman between three verified trades. The same piglin retained all 16 health. The trial took 804 server ticks. It tests the handoff between hunting and bartering.
* The fourth stronghold gallery checkpoint reversed the blind staircase and observed seven open doorways. It stalled at a fountain and timed out after 360 seconds with all 12 eyes.
* A Nether checkpoint recorded 128 trades, three pearls, five free slots and no damage over 850.70 seconds. The 12-eye objective failed.
* A stronghold checkpoint passed the iron door at 66 seconds and stalled at a dead end after a spiral ascent. The End checkpoint on the same build placed a bed but lost position before detonation.
* In the [return and triangulation trial](results/dec17/return-eye-v142.jsonl), the bot crossed back from the Nether in 7.60 seconds, crafted 14 eyes and kept 12 after two throws. It committed to the target at 42.55 seconds. After cancellation the independent location check matched both horizontal coordinates exactly. The trial ended before travel to the stronghold.
* In a [longer supplied trial](results/dec18/return-eye-v145.jsonl) on build `6e547977aa9f`, the server confirmed arrival above the stronghold at 399.25 seconds. Two throws gave zero horizontal prediction error. The bot stopped aboard a boat with 13 eyes, 5.11 blocks from the start in the horizontal plane. No room entry was tested.
* In the [supplied dragon trial](results/dragon/v140-supplied-win-gap.jsonl), the bot reached credits in 118.41 seconds. A gap in observations prevents certification of the cycle timing.
* The first replay of world 35 climbed out through sandstone by 99.81 seconds. The subsequent surface search still encountered repeated route failures.

Replay either return trial with `python3 -B tools/qa/return_eye_lab.py --audit PATH`. The longer run included a 548.63-block acacia boat crossing in 70.89 seconds. It lost its first boat.

## December 18 inventory recovery

World 36 stopped after 2,889 seconds with a full pack. A first replay discarded stone but another pickup filled its slot during the cooldown. The next build waits out the cooldown after a confirmed discard. On a second replay the bot kept the wool, started smelting at 6.42 seconds, cooked mutton and had two free slots by 40.95 seconds. The second replay continued the same save, so it verifies recovery from a full pack without proving the exact timing of the first pickup. A regression test covers the immediate refill.

World 33 ended after 3,203 seconds with no empty slots. A skeleton at 10.21 blocks prevented safe sorting. On a diagnostic replay with build `ec9c2b34b659`, the bot evaded the skeleton, made space and resumed smelting by 29.83 seconds. The inventory showed two free slots, 192 cobblestone and the diamond pickaxe. This replay verifies recovery from the saved situation only.

## December 18 fresh survival trials

The qualifying streak is **0/3**. World 37 reached a diamond pickaxe, then spent 83 retries standing still on a snowy ridge. A replay descended from Y141 to Y124 and then cycled around a lower shelf. Worlds 38–40 ended after prolonged food searches. World 42 made 175 attempts without a single item in the first nine minutes. A replay found sheep and acacia farther inland and crafted a wooden pickaxe. It did not exercise an ocean crossing.

## December 17 fresh survival trials

No three-win streak has been verified. The table uses first observed inventory and dimension events in seconds since launch. A dash means the item or dimension was never recorded.

| Trial | Stone pick | Diamond pick | First obsidian | Ten obsidian | Nether | Reason stopped |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| 26 | 53.70 | 1429.86 | — | — | — | Over an hour elapsed with no obsidian |
| 28 | 81.74 | 1460.33 | 1636.36 | 1730.46 | 1748.79 | 307 retries at a suspended Nether portal |
| 29 | 122.91 | — | — | — | — | 96 retries above a flooded cave |
| 30 | 92.77 | — | — | — | — | Stalled in the inventory screen after gathering iron |

All listed trials were stopped by the test coordinator and recorded as failures. Trial 28 reached the Nether on `e3f29839af80` with full iron armor, full health and no respawns. Its portal opened above a drop against a canopy of Nether wart blocks. Diagnostic continuations cannot contribute to the streak.

## December 17 replay evidence

On `39b86ebd5b1d`, [packed gallery](results/dec17/fortress_stock2.jsonl) started with two free inventory slots and four supplied pearls. Four blaze kills yielded two collected rods, four powder and four eyes in 88.515 seconds. Both drops were on open floor. The [pursuit test](results/dec17/pursuit5.jsonl) started with a stone axe equipped and 12.72 health. The bot hit a zombie and retreated 8.94 blocks without taking damage. Earlier runs with an empty selected slot escaped without hitting. Both scenarios use supplied equipment and are excluded from credits.

Trial 30 resumed on `1fa936a1f807` for an eight-minute diagnostic. Within ten seconds the bot ate, climbed the supported gravel and cut a return step. It reached the surface, collected wool, obtained water and made flint and steel before returning to mining. The replay timed out while crafting. Reloading closed the original screen, so this replay only verifies terrain recovery. The unattended inventory close is covered by a separate regression test.

The supplied [fortress hunt](../tools/qa/fortress_hunt_lab.py) on `1fa936a1f807` reached a real spawner and recorded a kill on both rise (78.926 seconds) and bend (73.432 seconds). Minimum health was 17.5 in each trial. Neither kill dropped a rod.

Two [precharged](results/dec17/canopy_gate6.jsonl) and [linked](results/dec17/canopy_gate7.jsonl) canopy trials on `b4ed85bc2f33` reproduced the floating portal obstruction from trial 28. Both reached the lower ledge after three confirmed cuts without damage, in 18.00 and 17.56 seconds. The precharged case first returned to the Overworld, waited outside the gate and crossed again. Both used supplied terrain and gear.

The [hungry dune replay](results/dec17/dune-v131-hungry-1.jsonl) recovered from hunger 9 to 15 before descending and retrieved a stone pick and table in 2,671 ticks without damage. The separate [bastion bridge replay](results/dec17/bastion_checkpoint7.jsonl) completed the crossing and four verified pickups in 36.77 seconds, including the previously missed potion. Both used `83e04889a35b`. No pearls dropped.

The [linked portal replay](results/dec17/portal_barter9.jsonl) on `83e04889a35b` ran three supplied starts without ingots or nuggets. After crossing and mining, the west and east traders yielded leather and a fire charge in 39.86 and 41.66 seconds respectively. With no trader the agent kept its ingot. These cases check recovery of payment and loot. Neither trade produced pearls.

The [healthy desert replay](results/dec17/dune-v131-healthy-1.jsonl) on `83e04889a35b` reached stone beneath four layers of sand and twelve of sandstone. Starting with a wooden pick, it made the first descent in 42 ticks and completed the stone pickaxe and table recovery in 1,566 ticks without damage.

The [mountain gravel replay](results/dec17/litter_gravel3.jsonl) on `9234cdefeff9` confirmed an order on the original natural seam, 28 verified gravel recycling breaks, server-confirmed flint pickup and one verified flint-and-steel craft in 2,743 ticks. The terrain and kit were supplied.

The [housing checkpoint](results/dec17/bastion_checkpoint6.jsonl) on `9234cdefeff9` confirmed the crossing and four receipts in 34.30 seconds. The first offer took 7.10 seconds. No pearls dropped. Two other attempts failed the route audit, one with a missing bridge pickup and one where a moving trader came to the player before the stable crossing.

The [buried dirt replay](results/dec17/deep_lake4.jsonl) on `922bb422f3f0` crossed two dirt cuts in a sealed staircase, reached the negative-Y lava bank, cooled and collected one obsidian with zero damage. The walls stayed intact. This supplied trial tests a four-step descent, not discovery from the surface.

The [raised End checkpoint](results/dec17/end-checkpoint-B5Vi7sTR.jsonl) on `0bd37be803aa` failed the bed-only audit. After five explosions, the dragon had zero health at 84.66 seconds and the player had 20. The client spent an arrow during the death animation by 86.73 seconds. The trial stopped before credits and does not count as a win.

The [supplied Nether trials](results/dec17/bastion_checkpoint2.jsonl) on `dd69abbe952f` confirmed server pickup for all ten trades and no damage. Housing and bridge spent four ingots each without pearls. Stable received three pearls from two trades, crafted one eye using supplied powder and retained two pearls. These nearby bastion layouts do not test finding a distant bastion.

Fresh run 25 on `130ece309f74` was stopped after 1,877 seconds to rotate in the End checkpoint while the older two-game limit was in force. It never obtained ignition and counts as a loss.

The [deep vein replay](results/dec17/deep_lake3.jsonl) on `ab406154def8` cooled and collected ten obsidian at Y −55 with zero damage. The [first full inventory trial](results/dec17/diamond_pack1.jsonl) passed the gallery but exceeded 240 ticks in the shaft despite a diamond pickup after 44 ticks. The controller kept pursuing discarded cobblestone. On `dd69abbe952f` the [repeat](results/dec17/diamond_pack2.jsonl) passed both gallery and shaft in 51 and 59 ticks respectively. Both retained 192 cobblestone with one diamond and no damage. Only counts and pick wear reproduce the failed fresh run. Terrain and remaining slot assignments are synthetic. Integrated checks passed 1,565 Rust tests and 898 Python tests.

Fresh run 23 on `fec74e88ebf4` ended after 2,003 seconds with a full pack at Y −17. Fresh run 24 on `0c333a098ba3` failed its cursor audit at 325.5 seconds with a container open. The other client closed in the same second. Causation is unknown. Both clients exited cleanly and neither world earned credits. The [isolated launcher](../tools/qa/isolated_lane.py) assigns a separate visible desktop per run and preserves the input checks.

The [supported and suspended beach controls](results/dec17/beach_water1.jsonl) on candidate `130ece309f74` recorded a single successful water pickup in 103 ticks on supported sand and zero bucket uses on suspended sand.

The [quarter-turn rerun](results/dec17/edge_cast27.jsonl) on `0c333a098ba3` passed in 45.007 seconds after synchronizing the two observations. The original failed audit is retained. All four orientations now have at least one verified Nether entry. The [uneven-bank run](results/dec17/edge_cast26.jsonl) took 47.502 seconds with both cuts and all 22 protected cells verified. These tests supply gear and a lake. They do not measure the probability of locating one in fresh survival.

The [first isolated approach](results/dec17/oak_start3.jsonl) failed on an inventory screen. The [settled inventory replay](results/dec17/oak_start4.jsonl) on `0c333a098ba3` accounted for all twelve boards including crafting expenses and completed the wooden pick in 576 ticks.

The same build entered the Nether in all four supplied fan orientations. Three audits passed at [43.236](results/dec17/edge_cast22.jsonl), [43.821](results/dec17/edge_cast24.jsonl) and [45.552 seconds](results/dec17/edge_cast25.jsonl). The [quarter turn](results/dec17/edge_cast23.jsonl) failed independent source and bucket verification. None count toward the fresh survival streak.

The [first fan shortcut](results/dec17/edge_cast17.jsonl) left the dirt plug intact. On `31aa262796e4` the [fan retry](results/dec17/edge_cast19.jsonl) entered the Nether in 49.947 seconds and the [grade retry](results/dec17/edge_cast20.jsonl) in 46.529 seconds. The fan opening saved nine ticks but the later bucket route took longer. On `396c39931f45` the [next fan trial](results/dec17/edge_cast21.jsonl) converted the plug to cobblestone. I stopped that failed trial once the controller had abandoned the site.

The [tall grass contact](results/dec17/oak_start1.jsonl) replay on `31aa262796e4` verified three logs and boards in 283 ticks. The [spawn approach](results/dec17/oak_start2.jsonl) timed out after 90 seconds with competing trees beyond the test platform.

After 69 retries in 188 seconds without moving or gaining items, I stopped the next fresh series on `141ddc2e52f3`. This counts as a loss. A [reconstructed canopy](results/dec17/swamp_tree1.jsonl) on candidate `fec74e88ebf4` reached the bank in 68 ticks and verified oak pickup, boards, a wooden pick and table recovery by tick 304 of the replay.

The candidate's [uneven bank](results/dec17/edge_cast16.jsonl) reached scaffold six in 67 ticks after the opening water click with no stance change, down from 75 ticks with two changes. Nether entry took 45.978 seconds. This single supplied run does not establish an average speed improvement.

On `141ddc2e52f3` the [dry shaft](results/dec17/shaft_rejoin1.jsonl) replay returned from off-axis crafting and descended four steps. A [sealed water source](results/dec17/shaft_rejoin2.jsonl) triggered ascent instead. At 14 hunger the [chicken and steak](results/dec17/probe_ration1.jsonl) case kept the steak and made twelve confirmed cuts. With [bread and steak](results/dec17/probe_ration2.jsonl) it ate the steak and skipped the descent. All four trials supplied equipment.

On `141ddc2e52f3` both [bottom repairs](results/dec17/ruined_portal2.jsonl) and a [rotated side repair](results/dec17/ruined_portal3.jsonl) used precisely the supplied obsidian and reached the Nether. The first audit rejected the transition. The revised audit requires one native dimension change stop during transit and retains the event history. The original attempt remains a failure.

The preceding fresh survival trial on `d9a4f49bee32` lost its Wayland connection after 2,264 seconds during a lava search. It counts as a failed series. No credits were observed.

On `9d349f95093b` the [beach exit](results/dec17/beach_forage1.jsonl) covered 9.22 blocks in 44 ticks without swimming or damage. [Paired forty-block runs](results/dec17/sprint_pair1.jsonl) measured 5.61 blocks per second sprinting and 4.32 walking, saving 1.71 seconds at 20 TPS. The [funded batch](results/dec17/bank_meal1.jsonl) cooked two mutton and recovered the furnace. [Insufficient fuel](results/dec17/bank_meal2.jsonl) and [insufficient food](results/dec17/bank_meal3.jsonl) both skipped cooking. All five are supplied replays.

On `cf16a1098d5c` the [valley replay](results/dec17/horizon_lake2.jsonl) sampled 1,860 distant columns, found a casting site on the first survey and reached the bank in 343 ticks. The pool began 63 blocks from the ridge. With the [same pool hidden](results/dec17/horizon_lake3.jsonl), the scan sampled three sources but rejected all three for lack of visibility. These fixtures stop before construction. The first setup failed its initial terrain check due to inherited gravel, which is now cleared before the test.

On `b08302bb9d36` the [uneven bank](results/dec17/edge_cast14.jsonl) verified two ordered soil removals, 22 protected cells, ignition and Nether arrival in 46.881 seconds. The [obstructed shoreline](results/dec17/edge_cast15.jsonl) confirmed four angled pickups among ten sources and arrival in 44.336 seconds. The earlier attempts failed verification when events shared a poll or terrain reads crossed a dimension change. Reruns require both authorized swings, source and inventory changes, and an audited dimension transition. Both start with equipment beside a supplied pool.

On `5b2941e50f2c` the [shallow course](results/dec17/surface_parkour4.jsonl) took 35 ticks with a jump, compared with 47 for the [walking control](results/dec17/surface_parkour6.jsonl). The [deeper course](results/dec17/surface_parkour5.jsonl) took 44 ticks along a dry detour. These are single supplied crossings.

The [full inventory replay](results/dec17/probe_pack4.jsonl) on `5b2941e50f2c` verified 24 cuts, a single dropped stack of 64 on the return stair, 333 cobblestone still carried, one slot free on landing and zero damage. Earlier tests found immediate pickup, an unconfirmed drop counter and a second unnecessary throw. The final verifier counts the matching server item entity and the carried inventory directly. The [fortress stairs replay](results/dec17/dimension36.jsonl) confirmed ascent, intact terrain and a server-credited kill of a stationary blaze. This isolates pursuit geometry. Moving blaze combat is tested separately.

Three supplied trials on `d9a4f49bee32` checked recovery around trees. The [rooted canopy](results/dec17/canopy_table1.jsonl) produced a wooden pick and one cobblestone in 352 ticks after a failed crafting site. The [plank control](results/dec17/canopy_table2.jsonl) refused four times over 101 ticks without cutting through planks. The [poplar bank replay](results/dec17/poplar_bank1.jsonl) moved 14.43 blocks from the trapped position in 74 ticks with the kit intact. It started with a fresh search history, centered stance, no live enemy and a reconstructed perimeter.

Fresh series 19 and 20 failed before entering the Nether. I stopped both after [72 additional attempts each](results/dec17/stalls19-20.json) without changes in sampled position, inventory or verified steps. The first stalled beneath poplar trees. The second crafted two buckets and ignition but abandoned its water search at Y39 before any surface leg. A [supplied gravel pocket reconstruction](results/dec17/gravel_egress1.jsonl) on `d9a4f49bee32` verified an autonomous 24-level ascent in 704 ticks, all 83 water cells intact, zero damage and a continued water search on the surface. It does not test lake discovery or count as a win.

The [dry obsidian pickup](results/dec17/obsidian_fringe1.jsonl) on `bcdb1241cd99` used a supplied diamond pick to reach the first safe block 13 blocks away. The server recorded one mined block, one obsidian in inventory, a sealed nearby lava source and no damage in 294 ticks. A [second nine-donor portal](results/dec17/edge_cast10.jsonl) on `9f02921defa4` took 882 ticks to enter, compared with 877 previously. These trials show successful transit but no demonstrated speed gain.

The [paired shaft replay](results/dec17/shaft_return2.jsonl) failed its baseline checks. Candidate `9f02921defa4` ascended 28 levels in 858 ticks using one lateral offset (0.994 blocks measured), preserving all 12 cap blocks. Baseline `6e70971be453` made four iron mining requests and changed four cap blocks. The baseline took a different task, so the time difference cannot establish a speedup. The replay uses a scaled terrain reconstruction.

The [nine-donor bank](results/dec17/compact_salvage.jsonl) on `eacff7bb7c8d` recovered the center lava bucket before placing water and entered the Nether in 43.865 seconds. The [rotated deep bank](results/dec17/compact_deep.jsonl) verified conversion below the second drain and entered in 45.163 seconds. Each supplied trial required ten distinct lava pickups. The timings include transit but exclude discovery and gathering. Neither trial measures the success rate on natural lakes.

On `3b0707006c37`, two supplied trials verified post-diamond cooking. The [mine trial](results/dec17/deep_meal3.jsonl) converted one log, cooked a steak, recovered its furnace and descended four levels below the starting position with 15 confirmed cuts. The first two attempts were rejected by checks that mistook a pickup jump for climbing out and required a single compass direction. The verifier now checks the mined route against the original terrain and server state. The [surface trial](results/dec17/deep_meal5.jsonl) visited 12 distinct dry survey points before cooking one steak, keeping seven coal and one raw iron, and descending four levels. Its first attempt left the prepared area, which was expanded for the rerun.

On `6e70971be453`, the supplied [bank recall trial](results/dec17/bank_memory3.jsonl) confirmed bread at 16.653 seconds and first rim obsidian at 53.344 seconds after returning downhill. It stopped before ignition and entry. The [packed poultry trial](results/dec17/poultry7.jsonl) confirmed one kill and two cooked portions from one batch in the carried furnace over 514 ticks.

Three supplied single-blaze trials on `6c0036cea237` verified kills at full health but no rod drop. [Trial 31](results/dec17/dimension31.jsonl), [trial 32](results/dec17/dimension32.jsonl) and [trial 33](results/dec17/dimension33.jsonl) therefore failed the pickup objective. An initial multi-wave run was rejected because the harness issued a wait command during the audit. After replacing that command with read-only observation, the [three-wave trial](results/dec17/dimension35.jsonl) on `42b3c37f8230` confirmed three player kills and one rod in inventory. The [one-plank control](results/dec17/poultry6.jsonl) on that version cooked one piece of chicken without hunting or crafting a second furnace.

Series 18 on `dd0d950ea750` failed. The runner died once, rebuilt its equipment and crafted a diamond pick at 3,550.54 seconds. After ascending from Y−16 it stopped on a riverbank, reporting no dry route for over 191 seconds and 71 more attempts. I stopped the test at 3,902 seconds. The [supplied bank replay](results/dec17/diamond_shore1.jsonl) on `6c0036cea237` cleared 10.1 blocks in 80 ticks via the normal survey route. It did not reproduce the search history. The [dense grass test](results/dec17/grass_stair1.jsonl) verified plant removal, a four-block descent and one cobblestone pickup in 349 ticks.

On the [dry shaft replay](results/dec17/post_shaft4.jsonl), the same build descended 38 levels in 2,481 ticks, cooled eight observed lava sources and recovered water. The server verified the open return stair. The [wet variant](results/dec17/post_shaft3.jsonl) refused the deep probe and gained one block on a confirmed cobblestone pillar. Neither supplied trial required mining the entire pool or entering the Nether.

The [meal interruption](results/dec17/meal_guard2.jsonl) on `d2c7510e3be1` recorded food use at tick 6, a skeleton drawing at tick 26, release at 27 and active shield at 32 relative to the start of observation. The server confirmed shield absorption, no damage and a single food use. The same meal job resumed at tick 178 and ended at 20 hunger. This was a supplied scenario against a skeleton.

The [emergency night shelter](results/dec17/night_cover3.jsonl) on `d2c7510e3be1` began with 10.2 health, two wool and insufficient food for healing. The runner centered itself, dug three blocks down, spent 1,698 ticks sealed inside and returned to surface level after dawn without taking damage. The supplied scenario did not contain attacking mobs.

The [two-log first bed](results/dec17/night_cover2.jsonl) on `6f88e08f1838` confirmed eight new birch planks, one white bed, sleep through dawn and retained equipment. A [riverbank replay](results/dec17/herd_bank1.jsonl) on `a42cbce11343` used a terrain sample from a fresh game and supplied pigs. It recorded a kill and one pork pickup in 387 ticks.

The [revised upper pillar sequence](results/dec17/edge_approach24.jsonl) on `6f88e08f1838` took 47.694 seconds to enter the Nether. The sampled interval from frame block one to nine fell from 18.128 to 16.014 seconds compared with the prior build. A single pair cannot establish typical performance.

The [repeat late lake trial](results/dec17/edge_approach23.jsonl) on `a42cbce11343` entered the Nether after 49.975 seconds. The older trial took 48.142 seconds. The two runs do not demonstrate a speed gain from reusing dry stances. Use [edge_pace.py](../tools/qa/edge_pace.py) on the JSONL files to compare each stage.

The [persistent fire](results/dec17/edge_approach22.jsonl) on `a42cbce11343` lasted the entire 100-tick watch. The runner issued no use clicks and left the pool untouched. The lab stopped the campaign after observing the native timeout, so this test does not score the fallback route.

The [skeleton retreat](results/dec17/retreat_guard3.jsonl) on `a591d0133229` recorded 29 shield-facing samples and sustained separation after 112 ticks. The server confirmed a projectile and no damage, with no shield absorption recorded. The [fortress patrol](results/dec17/fortress_patrol4.jsonl) on the same build reached the opposite side in 293 ticks without combat or damage. The nearest sampled piglin was 21 blocks away. Both trials used supplied equipment.

The [shore fire trial](results/dec17/edge_approach20.jsonl) on `0cdb94723299` started at the rear of a supplied bank with a flame above the grass. The fixture requested rain, kept scheduled fire and fluid updates, and set random tick speed to zero. Five wait samples and zero use clicks preceded a new bank check. The bot ignited at 42.535 seconds and entered the Nether at 46.701 seconds. This test covers a transient fire.

The [open flock](results/dec17/poultry3.jsonl) and [obstructed flock](results/dec17/poultry4.jsonl) tests on the same version started with one chicken item. The first confirmed two kills and one three-piece furnace load. The second confirmed zero kills and one cooked piece. Both verified furnace cleanup. These are supplied trials.

The [late lake test](results/dec17/edge_approach17.jsonl) on `09ffaad684a3` began with a diamond pick, three obsidian, no survey legs left and 22 deep lava sources. The bot selected the compact edge, cleared two grass cells and used at most 13 scaffold blocks. It ignited at 43.711 seconds and entered the Nether at 48.142 seconds. An earlier trial detected a shore fire above intact grass. The successful fixture disabled random ticks to isolate casting while retaining scheduled fluid updates. It does not verify fire recovery.

The [hunger return](results/dec17/hungry_return1.jsonl) on `5a70fc344c9c` used a pretrial hunger effect. The bot entered the Nether at tick 652, left the portal, and returned to the Overworld at tick 968 with 14 hunger points and an empty inventory. Both tests used supplied worlds and are excluded from the credits streak.

Fresh series 17 on `9ada5a395bf2` failed after the bot climbed a treeless mountain, then stopped at Y 161 for over three minutes. The [summit](results/dec17/highland2.jsonl) and [ridge](results/dec17/highland5.jsonl) replays on `dd0d950ea750` used translated 21 × 12 × 21 terrain samples, supplied slopes and a spruce grove beyond the samples. The empty-handed bot descended 22 blocks in 883 ticks and 18 in 609 ticks respectively, reaching spruce and collecting a log without damage both times.

The [supplied bastion trial](results/dec17/dimension30.jsonl) on `dd0d950ea750` verified four offers and pickups. The piglin returned leather, a fire charge, a splash potion and gravel. There were no pearls. The [repeat water-first lake test](results/dec17/edge_approach14.jsonl) on `9ada5a395bf2` recorded water pickup at 4.905 seconds and Nether entry at 54.491 seconds.

The [timber ascent](results/dec17/timber_ascent1.jsonl) on `9ada5a395bf2` crossed the same tool budget boundary as series 16. With 119 uses on a stone pick, a spare wooden pick, one plank and six ingots, the bot chose timber at Y 36, retained that goal at Y 38 and obtained a log at Y 48 in 218 ticks. In the [paired furnace trials](results/dec17/iron_stockpile1.jsonl) the server verified two extra raw iron pickups during an eight-ore cook and no extra ore mined when the neighboring vein was backed by water. Both games returned all eight ingots and recovered the furnace. These replays supplied equipment.

The [extended post-diamond test](results/dec17/post_diamond2.jsonl) on `0390eb8a5dea` started with a supplied pick and equipment at Y −6. It ran one uninterrupted campaign through a 48-level descent, converting and mining ten obsidian blocks, clearing headroom and building a gate beside the mine. It entered the Nether 362 ticks after the last pickup, 285.612 seconds from the start, with no damage. It did not need to return to the surface.

Fresh series 16 on `82cac05596fb` failed after step 53. With six iron ingots and one plank the bot alternated between fetching wood at Y 36 and searching for iron at Y 38 for over three minutes. The campaign now preserves the timber request across the change in estimated climb cost.

The [original riverbank replay](results/dec17/forage_bank1.jsonl) on `82cac05596fb` stayed on the starting block for the trial. The [updated replay](results/dec17/forage_bank2.jsonl) on `0390eb8a5dea` used a short dry path and reached grass 9.43 horizontal blocks away and three blocks higher in 11.299 seconds with no damage. Both games used a translated crop of the series 15 riverbank with the same equipment. Leaves were persistent and 22 submerged plants were replaced with water. This checks escape and resumed movement. Finding a meal and completing a fresh game remain separate tests.

On `82cac05596fb`, the [44-block gully](results/dec17/edge_approach12.jsonl) and [24-block irregular shore](results/dec17/edge_approach13.jsonl) runs reached the Nether in 56.747 and 50.838 seconds respectively, at full health. Each started with 14 cobblestone, no dirt and no shovel. Both peaked at 13 scaffold blocks and recovered both buckets. The irregular shore required clearing a fern and short grass without disturbing two plants outside the work area. Both trials supplied equipment and terrain. Earlier gully runs failed at a partial frame or failed verification during scouting or runoff. The new runs retain the separate travel, inventory and native click checks.

Fresh series 15 on `e20bf12b11b6` ended as a failure at 3,764 seconds. After making a diamond pick and mining three obsidian, it repeatedly surveyed familiar terrain. Its subsequent food search retried from the same riverbank cell for over three minutes. The coordinator stopped the stalled harness. No credits were reached.

The [two-empty-bucket trial](results/dec17/edge_approach8.jsonl) on `4024dce33fd7` began 34 blocks from a lake with 14 cobblestone, no shovel and no dirt. The campaign collected water from the spring at 5.261 seconds and started the compact cast at 12.582 seconds. After the cast stopped at the final ignition check, the ordinary portal controller reused the frame. The gate was lit at 53.725 seconds. The bot reached the Nether at full health at 59.066 seconds with a water bucket and an empty bucket. The short test supplied equipment and terrain.

The [post-diamond test](results/dec17/post_diamond1.jsonl) on `5c11bf56acd0` supplied equipment at Y −6 without a route or a mining destination. The bot descended to Y −54 in 3,127 ticks, cooled ten lava sources and collected all ten obsidian in 267.81 seconds total. The server confirmed 144 deepslate blocks mined, zero damage, water recovered and a dry return route across 54 steps. The trial stopped after pickup. It did not test walking back or reaching the Nether.

On `3a7f8144ccd6`, the [ridge cast](results/dec17/edge_approach3.jsonl) started 20 blocks away, two blocks above the lake, with 14 cobblestone, no shovel and no dirt. The campaign chose its own bank, began casting in 6.878 seconds and entered the Nether in 53.656 seconds. An earlier test reached the Nether but its scaffold check failed because it counted naturally cooled cobble. The new trial required the native use counter to stay unchanged across wet lake cells when a recovered plug remained in inventory. The 44-block gully test on this build reached the lake but abandoned its incomplete frame.

On `67f851dc467a`, the [compact edge cast](compact-edge.md) passed in all four orientations on a supplied 4 × 6 flat lake. Timings start at the campaign handoff with an equipped player. Every crossing required an intact aperture, 20 health, one recovered water bucket and one empty bucket. These trials do not measure time spent finding or gathering supplies.

| Turn | Ignition (s) | Nether entry (s) | Peak scaffold | Lake cobble generated |
| --- | ---: | ---: | ---: | ---: |
| [0°](results/dec17/edge_cast5.jsonl) | 49.139 | 54.261 | 13 | 4 |
| [90°](results/dec17/edge_cast6.jsonl) | 51.018 | 56.256 | 13 | 5 |
| [180°](results/dec17/edge_cast7.jsonl) | 48.625 | 54.137 | 13 | 0 |
| [270°](results/dec17/edge_cast8.jsonl) | 51.840 | 56.982 | 13 | 0 |

The first fresh trial in this batch stopped at step 156 after more than three minutes in a gravel pit with ten obsidian and flint and steel. The [supplied replay](results/dec17/portal_pit2.jsonl) on `25100dc72528` reproduced the local terrain and inventory, with a centered start, normalized foliage and mob spawning off. It escaped in 1.55 seconds, lit a new frame in 10.296 seconds and entered the Nether in 16.133 seconds. The original run remains a failed attempt.

On `e20bf12b11b6`, the bot [jumped a shallow gap in 35 ticks](results/dec17/surface_parkour1.jsonl), [walked the same course in 47](results/dec17/surface_parkour2.jsonl) with jumping disabled and [routed around a deeper trench](results/dec17/surface_parkour3.jsonl). The [chestplate and axe](results/dec17/walker5.jsonl) and [full iron and sword](results/dec17/walker2.jsonl) intercepts recorded a server kill, zero damage and completed travel. The sword trial used `c37eb6aa3754`. The axe kit also had a zero-damage kill that missed the required lateral approach by 0.10 blocks. It remains a failed trial.

On `fba3487cc084`, a [supplied lake trial](results/dec17/portal78.jsonl) with water, three empty buckets, 20 cobblestone, food, an iron pickaxe and ignition supplies lit the portal in 67.895 seconds and entered the Nether in 79.432 seconds. A [rotated low gallery](results/dec17/portal_recovery78.jsonl) confirmed reuse of an existing unlit frame. Neither measures natural lava discovery. On `664720e1a670`, [the flooded gravel fixture](results/dec17/shallow_gravel3.jsonl) left the wet seam intact and collected the dry gravel in 162 ticks after the landing fix.

Build `23d0595cc701` completed the [eight-block shaft return](results/dec17/shaft4.jsonl) in 326 ticks versus 493 on the earlier run. It [recovered dry gravel](results/dec17/shallow_gravel1.jsonl). In matched underground rooms it [slept until dawn](results/dec17/rest_cave1.jsonl) and [made no bed clicks for 104 ticks with a nearby zombie](results/dec17/rest_cave2.jsonl). These tests used supplied fixtures.

Build `74c2fbb933d2` passed two supplied survival trials. Server counters confirmed [one table placement and one break for four iron armor recipes](results/dec17/armor_batch2.jsonl). With [oak plank fuel](results/dec17/iron_overlap3.jsonl), the bot mined one adjacent ore while smelting, added it to the same furnace within 33 ticks and retrieved three ingots. This covers a checked nearby seam. Longer mining trips away from the furnace remain unverified.

Build `native-7ec3f5b-74ce0e256791` passed four [precision landings](results/7ec3f5b-74ce0e256791/course71.jsonl) in a disposable world. Both drift directions and both recovery directions finished at full health.

A survival replay started inside the unlit frame from a failed underground trial. The bot had ignition supplies and no obsidian or diamond pickaxe. The test checked the six portal blocks, ten frame blocks, dimension change, player health and the input log. Each link includes the fixture and observations. All four started with supplies and are excluded from credits scoring.

| Rotation | Ticks to light | Ticks to Nether |
| --- | ---: | ---: |
| [Original](results/7ec3f5b-74ce0e256791/portal_recovery1.jsonl) | 65 | 165 |
| [90°](results/7ec3f5b-74ce0e256791/portal_recovery2.jsonl) | 66 | 167 |
| [180°](results/7ec3f5b-74ce0e256791/portal_recovery3.jsonl) | 64 | 169 |
| [270°](results/7ec3f5b-74ce0e256791/portal_recovery4.jsonl) | 64 | 165 |

The [rooted tree](results/dec17/canopy1.jsonl) test on `8ff42800830e` took 106 ticks and two log cuts. On `81a24bf242b6`, the bot landed in 31 ticks on the [open side](results/dec17/canopy3.jsonl) and 28 ticks on a [safer side when a pit blocked the runout](results/dec17/canopy2.jsonl). All three landings retained 20 health.

In the [furnace ambush](results/dec17/workshop_ambush3.jsonl) on `81a24bf242b6`, the bot closed its lit furnace with an approaching zombie 4.48 blocks away. It hit the zombie 13 ticks later with no damage taken. The trial ends after that hit and does not test finishing the fight or recovering the furnace.

From an off-center start, the bot [mined down eight levels and returned by pillaring](results/dec17/shaft1.jsonl) in 493 ticks on `81a24bf242b6`. It kept the shaft floor intact and took a staircase instead in both the [hidden pit](results/dec17/shaft2.jsonl) and [sealed lava](results/dec17/shaft3.jsonl) trials. The tests supplied a short-lived pick, blocks and food. All three ended on dry ground at full health.

The same build passed all seven [gap and ladder courses](results/dec17/course73.jsonl). These include three-block sprint jumps, two consecutive gaps, a raised landing and both ladder approaches.

On `4a9131a36f14`, the [two-spider pursuit](results/dec17/pillager_meal5.jsonl) ended with zero damage and server-confirmed eating. The runner required resumed travel after eating. The [coal furnace trial](results/dec17/iron_overlap1.jsonl) observed the same lit furnace holding two raw iron beside an intact ore block, then three raw iron and a mined block 28 ticks later. The bot collected three ingots and recovered the furnace. The trial covered one adjacent ore pickup.

All [eight bridges and the tower](results/dec17/course74.jsonl) on `4a9131a36f14` finished without a fall or damage. The four diagonal and four straight runs placed 3.02–3.18 blocks per second. The six-block tower averaged 1.83 blocks per second.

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

## December 15 regression runs

The [case ledger](results/regression.json) separates builds and retains failures. The initial run completed 124 cases across five isolated single-player worlds after resuming two lanes. It passed 118. After fixes, the 10 smoke checks and 19 targeted checks passed. The expanded suite on `native-7ec3f5b-f20cbd0ccb2c` passed 132 of 133 in 290 seconds. The failure was fatal lava exposure. On the same build three of five additional lava escapes succeeded with just 3–4 HP. The other two died at the same pool edge.

To reproduce the full suite on this machine, run the following from the repository in a private agent desktop. It resets the five dedicated FleetLab arenas. The test command exits nonzero if a case fails or the report is incomplete.

```sh
V=$(cat ~/.local/state/horizon-mineagent/native-version)
python3 -B tools/qa/lab.py start "$V"
python3 -B tools/qa/bench.py --full
python3 -B tools/qa/lab.py stop
```

The [fresh survival traces](results/credits.jsonl) record campaign transitions and observed inventory. No trial reached the credits. Trials B and C started with the same seed and empty inventory. B repeatedly scouted for stone and timed out with a wooden pickaxe. C descended through soil, collected cobblestone and crafted a stone pickaxe at 59 seconds. It subsequently searched for food underground. D retried the same seed with protected stair moves but stalled near the surface. These short diagnostics do not measure a full-length campaign success rate.

Trial E moved to another ledge, cut a staircase, crafted a stone pickaxe and collected two raw iron before the test timed out during crafting. The trace also shows failed attempts to retrace the stair and continued underground exploration when looking for food.

## Installed build

`native-7ec3f5b-78429669397c` opened all five profiles at title alongside five active test worlds. MCP reported ten distinct client epochs. The release checks passed 313 core tests, two MCP tests, nine duel harness tests and 13 launcher tests.

The first water-on-bank change kept all ten lava trials alive, but failed dry-ground verification. The next revision kept the original exit target. A server probe then confirmed the bucket had already returned while water on the bank was still draining. The final fixture requires bucket recovery at the original deadline and verifies dry ground and stable health on the same block 24 ticks later. The earlier drain batch also contains an invalid 30-block fall trial because I started a separate diagnostic in that arena before teardown. The final release batch ran independently, including a clean 30-block rerun.

The installed build passed 16 of 18 focused cases. All ten lava attempts reached the bank alive with 4–8 HP, eight verified bucket recovery and dry footing, and two failed the bucket check. Both failures remain in the ledger. The other eight passed, covering 20- and 30-block falls, slime, campaign chaining, two mining setups, Legit mace and Insane fire. The 133-case run predates these changes. There is no claim of a clean full-suite run on this build.

## December 15 live campaign experiments

No audited credits finish has been recorded. From an empty inventory one trial crafted all four iron armor pieces and an iron pickaxe. Other seeds stalled on fuel, navigation or food. A campaign only scores a finish after the current world has a verified End entry, win screen and matching saved dragon and player records.

The supplied FleetLab trials are separate from those fresh starts. [Expedition results](results/expedition.jsonl) include an ore-to-pickaxe chain, three bucket-to-obsidian trials, a conventional frame and two Nether crossings. The first transit attempt exposed a campaign cancellation during loading. The revised adapter waits for the player to load and stops on a real disconnect.

[Direct casting results](results/lake.jsonl) cover a shallow east bank, a north bank with two initially empty buckets, a west bank and a three-deep lake. Four runs on two builds lit a six-cell aperture and entered the Nether at full health in 152–179 seconds. They started with iron tools, an igniter, food and 40 blocks. They had no starting obsidian or diamonds. Earlier designs stalled on the wall or lost access to the platform when water spread. These four passes used the 35-block mold. [Compact portal trials](results/compact.jsonl) reduced transit time to 113.2 seconds with one empty bucket and a water bucket. Five consecutive tests with three empty buckets and water took 68.5–73.6 seconds across four banks and a deep lake. A separate run that crafted two extra buckets from supplied iron took 81.8 seconds. All eight compact tests used supplied materials in controlled worlds.

[Movement trials](results/movement20.jsonl) cover 20 single passes, including a 32-block diagonal, three consecutive gaps and scaffold supply interruptions. [Paired duels](results/paired-duels.jsonl) compare successive candidates with the installed baseline using mirrored roles and sides on a local server. The fourth comparison covers 24 bouts. Build 73703f82e97f won 10 of 12 in legit mode and 11 of 12 in insane mode. It won 8 of 8 strafe turns, 8 of 8 healing turns and 5 of 8 web rushes. These opponents were other builds of this bot. In a further 72 mirrored bouts across nine scenarios the same candidate won 21/36 in legit mode and 25/36 in insane mode. Three bouts timed out, including two in web control. Human performance remains unknown.

[Light mould trials](results/light.jsonl) used an iron pickaxe, flint and steel, bread, a water bucket, three empty buckets and 18–20 cobblestone in prepared survival worlds. The first build passed two flat shores, bypassed the required grass clearance and lost a sloped pool to runoff. Build `22578836a84b` passed all four subsequent tests. It cleared grass, changed shores to protect the sloped pool, reused andesite and dirt with only 18 carried blocks, and repeated a north-facing approach. Nether entry took 70.3–78.5 seconds at full health. The final two tests also recorded all ten obsidian frame cells. These tests start beside the lake and exclude discovery and resource gathering.

### Nether supply trials

[Five supplied trials](results/barter.jsonl) on 94b398590b20 verified 80 ingot expenditures and 80 matching inventory receipts. The server independently counted pickups. The first direct trading run received three pearls on offer four and finished one eye in 27.949 seconds. The second direct run and all three bastion runs spent their gold without rolling pearls. The extended test therefore **failed its required-eye check for bastion**. A preliminary two-offer run was discarded because teardown issued a wait before the final audit. The audit now closes before teardown.

All three bastion runs crossed a dry flank around lava with two sealed brutes and a stationary trader. These fixtures confirm movement in that room only. They supplied golden boots, ingots and blaze powder. Pearl availability remains a bottleneck. See the [independent blaze and Enderman tests](blaze.md) for the alternate route.

[Surface lake sightings](results/lake-scout.jsonl) cover 50-block flat approaches in two legs. Water pickup and a lava handoff each took about 13 seconds. [Four stair cases](results/ground-cover.jsonl) verified downward digs through selectable vegetation with both supports intact.

The isolated credits runner enables emergency shelter and explicitly opts into discarding surplus ordinary mining stone with `freshWorld` and `discardSurplus`. It retains at least 192 of the same block. Pass `--recovery` to allow up to three native survival respawns in that run. Other credits trials end on death. Both modes require an observed win screen and persisted completion evidence.

### Empty inventory and ignition

The `bootstrap` case in [expedition_chain.py](../tools/qa/expedition_chain.py) starts with no items on a prepared stone field with logs, ore, gravel and two pools. Scoring requires an observed ten-block rim, six active portal blocks and confirmed survival transit. It is a controlled progression test. Only the independent fresh-world runner can score a full game.

The [one-gravel case](results/gravel.jsonl) obtained one verified flint from one supplied gravel in 50.08 seconds. The dedicated controller waits for placement and inventory changes, then checks the real drop before another roll.

### Mirrored combat follow-up

The [paired runs](results/paired-duels.jsonl) include all timeouts. Build f0cf92fcab89 won 13 of 32 bouts against 78429669397c, including none of eight crystal-ledge bouts. Build f1e30b92192c won 10 of 24 on a different set of kits, five per mode. It won six of eight crossbow-flank and four of eight guard-recovery bouts. Guard-volley yielded four losses and four timeouts. These bouts measure performance against the earlier controller only.

Set `lakeSearchLegs` on a fresh-world or credits stage to limit surface searches for gravel, water and lava before conventional mining. An explicit limit of 0–256 covers all three resources combined. With no explicit limit the stage starts with 48 legs. The first time the bot carries a water bucket, an empty bucket and usable flint and steel, it gets 48 remaining legs, up to 96 total. Refilling does not renew this allowance. Setting it to zero disables extended searches. Immediately usable banks remain eligible unless `speedcast` is false. The campaign reports `lakeLegs` and resets it at each checkpoint. A climb out of a mine does not count as surface travel.

Two [empty-inventory trials](results/bootstrap.jsonl) crossed into the Nether at 20 health in 479.950 and 394.651 seconds on the same prepared layout using different builds. The earlier failed run was stopped after the agent lost the gravel bank. The [pocket test](results/workshop-pocket.jsonl) reproduced a gravel-floor trap, confirmed exactly four stone cuts and recovered the crafting table after crafting a stone pick. A fresh replay on the original forest seed also progressed from that pocket to a stone pick and axe.

Build c4f137b57540 won 17 of 32 [mirrored duels](results/paired-duels.jsonl) with ten wins in legit mode and seven in insane mode. On crystal-ledge it won all four crystal roles and two of four high-bow roles, without a timeout. Guard-volley still timed out four times.

### Visible survival and recovery

To watch an isolated run, use the [bounded QA setup](bounded-qa.md) and select the private desk in Agent Desktop. Keep keyboard and mouse input out of the game during the trial. The input audit rejects manual intervention.

```sh
eval "$(agentdesk env)"
V=$(cat ~/.local/state/horizon-mineagent/native-version)
python3 -B tools/qa/bounded.py --mib 2336 --seconds 14800 -- python3 -B -u tools/qa/credits_lab.py "$V" --instance mineagent-credits-1 --seconds 14400 --agent-display
```

A [resumed survival trial](results/food-recovery.jsonl) on build 0529138e210a began at 10.38 HP with 13 hunger and 36 occupied slots. After freeing a slot, the bot collected two beef at 18.73 seconds. Hunger reached 19 at 24.40 seconds and 20 at 56.01 seconds. The excerpt covers recovery only. This save cannot count toward the uninterrupted credits benchmark.

Two rotated [bootstrap trials](results/bootstrap.jsonl) reached the Nether in 396.328 and 365.943 seconds. A third rotation timed out on a state request after 431.94 seconds. Build cf6efb0996dc won 17 of 32 [paired bouts](results/paired-duels.jsonl) against 78429669397c with one timeout. Neither result measures performance against skilled human players.

### Stronghold survey and portal entry

Four supplied trials matched the server's horizontal stronghold coordinates after two throws each. The harness freezes the first estimate and cancels the mission before requesting the server reference. Run `python3 -B tools/qa/eye_lab.py --audit FILE` to check an archived trial.

| Seed | Build suffix | Seconds | Error in blocks |
|---|---|---:|---:|
| [12345](results/stronghold/12345.jsonl) | 46e28e0c3681 | 36.85 | 0 |
| [7412683](results/stronghold/7412683.jsonl) | 46e28e0c3681 | 25.86 | 0 |
| [20261215](results/stronghold/20261215.jsonl) | 46e28e0c3681 | 21.92 | 0 |
| [990671](results/stronghold/990671.jsonl) | b4d7b5c4258d | 26.93 | 0 |

Earlier attempts stalled on a second throw waypoint and an obstructed first throw. Those attempts were interrupted before fixes and retries. The four successful surveys measure location accuracy only. Travel, portal activation and credits require separate evidence.

The [supplied lake trial](results/portal-visible.jsonl) on b4d7b5c4258d ignited the frame in 67.723 seconds and entered the Nether in 74.073 seconds. This excludes gathering the supplies in survival.

### Rescue and blaze trials on b4d7b5c4258d

All four [rescue cases](results/rescue-visible.jsonl) passed. Water landings from 20 and 30 blocks and the slime landing retained 20 HP. The lava escape ended at 4 HP after bucket recovery. The [supplied blaze trial](results/blaze-visible.jsonl) failed the rod requirement. The server confirmed a kill, the bot retained 20 HP and the inventory check found no rod. The trace cannot establish whether a rod dropped.

### Navigation and mine recovery

The [twelve visible courses](results/navigation-visible.jsonl) on 908504b6686d all retained 20 HP, including changed walls and floors, magma, webs and protected terrain.

Seed 5471920751843204731 stalled on the wood search after one respawn. In a [resumed trial](results/mine-route.jsonl) on 20743c9a59a1, six picks had one to three uses left. The bot bypassed a coal ceiling and climbed from Y82 to Y87 by 104 seconds. A subsequent horizontal search accepted a route from Y87 to Y40. Repeated descent and ascent produced no completed mission steps. The trial was stopped at 186 seconds and failed. Its route record includes an independent navigation snapshot followed by excerpts from the campaign log.

### Observed recovery and swim baseline

A [second resume](results/mine-escape.jsonl) on 66bf9422361a climbed from Y63 to Y88, reached a tree and held four oak planks by 50.18 seconds. A sixth stone pick appeared at 52.88 seconds. The bot then gathered water and searched for lava. The run was stopped at 186 seconds. This is evidence of successful mine exit and resupply only.

A [supplied swim and walk](results/stronghold/990671-travel.jsonl) on 908504b6686d froze the two-eye estimate at 27.02 seconds and reached the predicted stronghold column at 522.59 seconds, stopping 6.34 blocks away horizontally. The server measured zero coordinate error. Of the sampled travel decisions, 52 were swims. The kit contained eyes and food, with terrain edits disabled. An earlier travel attempt on this build lost the client status connection before arrival.

The [second visible rescue suite](results/rescue-early.jsonl) on 20743c9a59a1 kept all three fall trials at full health. The lava trial settled at 12 HP, up from 4 HP in the earlier single trial. Repetition is needed to estimate reliability.

### Boat travel

A [supplied natural route](results/boat-cliff.jsonl) on b2876734bf7f entered the ocean directly from a cliff and continued swimming. The operator stopped the test without a verified mount. The follow-up build added launches from the water.

On 9f31fbd6a4c4 the [72-block basin](results/boat-course.jsonl) test observed 69.82 blocks of northward travel on boat 337 in 10.59 seconds across 24 moving intervals. The server confirmed the far-bank position and dry support after dismount. The fixture supplied the boat and used an artificial approach. It does not measure wilderness gathering, an ocean crossing or a full run.

The [first gather course](results/boat-side-entry.jsonl) reached the bank by a side entry and sailed only 50 blocks, below the 60-block requirement. On 90aa055fe153 the [second attempt](results/boat-harvest.jsonl) began without a boat. Server inventory evidence showed three logs collected, the crafting record confirmed an oak boat and the client boarded it. The boat traveled 69.58 blocks in 10.48 seconds and the player dismounted on dry ground after 53.94 seconds total. This course supplied food and eyes and used a constructed waterway.

In a [supplied blaze trial](results/blaze-drop.jsonl), the bot killed the blaze in 13.52 seconds with four jumps, no observed fire and full health. The rod requirement failed. A kill alone cannot establish successful resource collection.

On 90aa055fe153 the [natural ocean trial](results/stronghold/990671-boat.jsonl) reached the predicted stronghold column in 369.01 seconds, including two eye throws. Server scoring found zero horizontal prediction error and a final horizontal distance of 4.94 blocks. Acacia boat 1427 carried the player 446.39 blocks in 56.14 seconds. The earlier [swimming route](results/stronghold/990671-travel.jsonl) took 522.59 seconds on a different build. The 29% reduction is one same-seed observation. The test supplied eyes and food and stopped above the stronghold. Replay the original scoring rules with `git show 89d9b0e:tools/qa/boat_lab.py | PYTHONPATH=tools/qa python3 -B - --audit docs/results/stronghold/990671-boat.jsonl`. This recording predates the per-event inventory audit and cannot prove the complete crafting sequence.

In the [water collection excerpt](results/shore-return.jsonl), the first three samples show a blocked underground approach. On resuming the same save on d9435e5fd45c, the new route check rejected the bank behind the roof. The bot excavated an ascending staircase, reached the shore at 21.43 seconds and had a water bucket by 22.76 seconds. The clock resets on resume. This is a recovery test.

The [two-boat attempt](results/boat-island.jsonl) on 3e406dace00e landed after a short channel, launched another hull and stopped on an island. The bot resumed by swimming, then stalled at an intermediate waypoint 287 blocks from the destination. This excerpt shows two passenger links. Only the first craft has receipts in the old trace. The operator ended this failed run.

The [flowing-water recovery](results/flood-return.jsonl) includes three attempts with separate clocks. In the original attempt an ore approach opened a flood. A first fix moved the player back and forth across a cell boundary. On 94b937b1ab13 the player cleared the ceiling and reached a dry ledge by 13.37 seconds, then surfaced by 23.59 seconds with 20 health. The resumed campaign later stopped after the input monitor reported manual intervention. This evidence covers the escape only.

On 56c96266ef30 the [oak crossing](results/stronghold/990671-oak.jsonl) passed the stricter inventory audit. Three mined blocks yielded oak stock, the workshop produced twelve boards and a table, and craft event 134 preceded boarding oak boat 1320. The scored ride was 68.78 blocks in 10.21 seconds. After an early landing, the bot swam the remaining open stretch. Arrival took 488.26 seconds and server verification placed the player 6.22 horizontal blocks from the correct column. Run `python3 -B tools/qa/boat_lab.py --audit docs/results/stronghold/990671-oak.jsonl` to reproduce the verdict. This is a supplied travel test with a short verified ride. It does not establish repeatable long ocean passage or room entry.

On 5373545da6ec, the [two-boat island route](results/stronghold/990671-island.jsonl) passed the 256-block progress check. Five distinct blocks were mined, oak and acacia logs were observed, and twenty planks, one table and both boats had confirmed craft gains. The mounted acacia boat advanced 548.76 blocks toward the frozen goal in 70.93 seconds, with one island detour. At 359.06 seconds the player reached the target and stopped 5.24 blocks from the correct column. This was 163.53 seconds quicker than the older swimming run. It used the same seed and supplied eyes and food on a different build. It stopped at the surface. The preceding client startup aborted in the renderer before scoring. The retry started after the other client finished loading.

```bash
python3 -B tools/qa/boat_lab.py --audit docs/results/stronghold/990671-island.jsonl --min-ride 256
```

### Mountain start on seed 5007809380212213014

[First observed inventory milestones](results/ridge-bootstrap.jsonl) compare two Normal starts with empty inventories and commands disabled. At 165 seconds, 56c96266ef30 had no pickaxe. On 5373545da6ec the first wooden pick appeared at 34.50 seconds, stone at 106.54 and raw iron at 157.39. The run had a shield by 357.16 seconds, buckets by 522.68 and ignition by 633.11. These are elapsed times from launch, including world creation. Multiple changes landed between builds, so this comparison cannot isolate a single cause. Both excerpts end before Nether entry and provide no evidence of a credits win.

### Boat pickup and workshop survival

The five-profile launcher selected build `native-7ec3f5b-65721f40d554` after three consecutive successes on the same supplied 72-block crossing. Each trial recorded an unoccupied deployed hull, eight clicks, two short approaches on dry land, one returned oak boat and exactly one pickup on the server scoreboard. The [first](results/boat-recovery/recovery_boat4.jsonl), [second](results/boat-recovery/recovery_boat5.jsonl) and [third](results/boat-recovery/recovery_boat6.jsonl) runs exercise the same bank geometry. A drop that drifts past safe reach can still be lost. These trials do not establish ocean reliability or count toward the credits streak.

Earlier builds timed out after too few hits, rejected an ambiguous observation just before pickup, or stood beyond item reach. The recovery controller checks the previously deployed boat ID and observed empty seats in an integrated world. It stops if landing support, health, identity or nearby traffic make collection unsafe.

In the [first furnace interruption trial](results/furnace_defense1.jsonl) on e3c063e33836, the server applied six damage during an iron smelt. The bot closed the menu on its first attempt and remained alive through 77 observed ticks. This was controlled damage. The test does not measure a fight against the mob that killed the bot in its first random series.

### Parallel iron smelting

The [paired trial](results/split-furnace.jsonl) on def8d6477e14 started with two furnaces, eight raw iron and eight birch planks. One furnace finished in 83.87 seconds (1,679 ticks). Two finished in 48.35 seconds (970 ticks). Both produced eight ingots, consumed six planks, returned both furnaces and left no station or loose drop. The 35.52 seconds saved exclude acquiring or crafting a second furnace. The live comparison used a supplied kit and a flat work site.

### Shoreline handoff

[Three mined treads](results/stronghold/bank-descent.jsonl) passed in the supplied shoreline course on def8d6477e14. The bot triangulated the target from two moving eyes and stepped down from Y170 to Y167. After cancellation the server verified each opened step and dry footing. This isolates a regression where a boat probe could cancel the first excavation. It does not show arrival inside a stronghold.

```bash
python3 -B tools/qa/bank_descent_lab.py --audit docs/results/stronghold/bank-descent.jsonl
```

The [island crossing log](results/boat-recovery/island-reuse.jsonl) records a supplied oak boat on seed 990671, build def8d6477e14. The first boat traveled 39.2 blocks before dismount. The native receipt shows inventory rising from zero boats to one, then another vehicle ID traveled 14.1 blocks. Sampled preparation and timber counters stayed at zero. The log has no independent pickup statistic or continuous crafting history. The bot later stalled after four shore cuts and the operator stopped the trial. This is evidence of reuse only. Stronghold entry failed and the supplied run is ineligible for credits.

```sh
python3 -B tools/qa/voyage.py --audit-reuse docs/results/boat-recovery/island-reuse.jsonl
```

The [six-step shoreline test](results/stronghold/bank-seam.jsonl) on 23ddb06d1581 passed on a supplied dirt-over-stone shelf. The client solved the target from two throws in 18.56 seconds with zero horizontal error, then descended six adjacent treads in 18.81 seconds. After cancellation the server confirmed headroom and support on every step and the final player position. This exercise stops at Y164 and gives no credit for finding the portal room.

```sh
python3 -B tools/qa/bank_descent_lab.py --seam --audit docs/results/stronghold/bank-seam.jsonl
```

### Reaching shore after the final ocean crossing

The [column docking test](results/boat-recovery/column-dock.jsonl) on 47fc2a5e224f supplied a launch deck and kit. After two eye flights, the bot sailed 238.1 blocks in 33.1 seconds. It approached the solved column before choosing a natural bank. The server confirmed one oak boat pickup and one boat in inventory after the first supported step down. The item stayed close to shore, so this run did not test the offshore swim. The trial ended at 58.81 seconds.

```sh
python3 -B tools/qa/dock_lab.py --audit docs/results/boat-recovery/column-dock.jsonl
```

The separate long crossing on 9acb0751aa78 missed an island pickup and swam the second crossing. It reached masonry at Y−18 after one verified backtrack. The [independent membership probe](results/stronghold/roof-probe.jsonl) on seed 990671 confirmed that the structure ended at Y−19 under the player. The roof attempt failed. Neither test demonstrates portal entry or credits.

### Supply and sleep checks

In a [supplied bed trial](results/bed-dawn.jsonl) on 616e967c8801, the agent used one ordinary bed once. The lab recorded 22 sleeping samples, then a morning clock of 24002. A short delay between waking and the daylight update caused an earlier false refusal. The controller now waits up to eight ticks for confirmation. A fresh solo credits campaign with auto-shelter enabled can use a safe nearby bed. Bed use can change the respawn point even if the game refuses sleep.

In the [supplied ore trial](results/ignition-reserve.jsonl) on the same build, the bot collected adjacent gravel at tick 214 and resumed gathering iron at tick 285. The drop was gravel. The trial does not establish that the bot can find gravel in every biome or obtain flint on the first attempt.

The [repeat docking trial](results/boat-recovery/column-dock-repeat.jsonl) on 616e967c8801 also passed. It recorded a 236.45-block crossing with a verified boat in inventory and a supported first descending step. Both trials use the same seed and supplied launch deck. Long open-water retrieval still needs separate evidence.

In a [supplied archer retreat](results/archer-retreat.jsonl) on 09a8d717caf6, two pursuing skeletons remained beyond 16 blocks for 67 observed ticks after the retreat. Health stayed at or above 16.64. Two earlier trials failed when the archers closed the gap or the bot doubled back at a wall. This test covers escape only.

### Verified stronghold interior on a supplied approach

On cb9bf5e2993f, the [roof ingress trial](results/stronghold/roof-ingress.jsonl) used an underground casting gallery, a pickaxe, food and eyes on seed 990671. The bot solved the target in 22.58 seconds with zero horizontal error. It found the natural roof at Y−18 and took five roof steps. It reached a walkable corridor at Y−24 in 73.03 seconds. The post-stop audit checked the original roof, held a dry position for 100 ticks and verified structure membership at both feet and head. The test ends inside the stronghold. It does not test End portal activation or dragon defeat.

```sh
python3 -B tools/qa/roof_lab.py --audit docs/results/stronghold/roof-ingress.jsonl
```

On the same build the [valley scouting trial](results/gravel-valley.jsonl) reached a dry riverbank four blocks below the starting ridge in 79 ticks, without damage or terrain edits. Gravel was absent from the setup to isolate the fallback route.

### Low-health survival and night preparation

Series four stopped after 1,634 seconds without credits. It had not advanced beyond step 71 for over nine minutes. Its low-health threshold excluded nearby animals. The [isolated food trial](results/emergency-food.jsonl) on 0fcb8d3d2fb0 started at 5.4 health and 10 hunger on level ground with an axe, shield and one sheep. The server recorded one kill and one meal. Hunger reached 12 in 121 ticks without health loss. This tests one nearby food source. Long-range recovery in rough terrain remains open.

An earlier trial left the animal at 0.368 health after a partially charged hit. The emergency action now waits for stable charge. A short follow-up requires a verified health decrease on the same animal and safe nearby footing. The test allows up to ten ticks for the inventory decrement after hunger increases, and still requires both client and server evidence.

### Crafting through dawn

The [supplied craft-to-dawn trial](results/bed-craft-dawn.jsonl) passed on 608979f83000. Three red wool and 17 oak planks became a placed bed and 14 planks. The borrowed table remained in place. The controller used three clicks across opening the table, placing the bed and sleeping. The lab observed 23 sleeping samples over 93 ticks and confirmed morning at 24002. The test stopped the campaign at wake-up before inspecting inventory and both bed halves. Ordinary use can set the respawn point even if sleep fails. The controller leaves the bed in place.

### Preparing for the End

Series five stopped after repeated failed surveys above a gravel layer. A [supplied reconstruction](results/gravel-pocket.jsonl) on fcfa2b27c7a4 reproduced the pocket and placed ore outside the starting survey. The bot made a level cut, descended nine blocks and collected one raw iron in 1,009 ticks. Server checks confirmed the old stair support and the next selected ore were intact.

For fresh local solo credits campaigns, `endBeds` defaults to true. Set it to false to skip optional End bed preparation and cycle attempts. The planner budgets spare iron for shears, checks ordinary nearby sheep and uses available color-matched wool and planks to prepare up to six beds when inventory allows. It can reserve string for a bow. Once pearls, rods or eyes are carried, it keeps the last portable bed for the End.

A [supplied shearing and crafting trial](results/shears-to-beds.jsonl) on fcfa2b27c7a4 began with two white wool, three red wool, boards, shears, food, eyes and a nearby table. The bot sheared a sheep once and crafted one white and one red bed. Both survived without damage. Another attempt collected two wool but reported one. A bounded settling interval now accounts for separate item arrivals.

Use `python3 -B tools/qa/dimension_lab.py VERSION --suite cycle --seconds 1200` on the private desktop inside the bounded QA runner. The supplied kit has eight beds and diamond armor. The test separates kills before the first perch from kills during the first perch and requires independent evidence of the win and intact crystals. Ordinary completion after crystal cleanup fails the cycle benchmark. No supplied trial qualifies for the three-win series.

The first supplied cycle trial on fcfa2b27c7a4 died after 163.65 seconds. The first observed landing approach occurred after the original waiting budget expired. It used no beds and did not establish a cycle. The subsequent policy starts its clock on arrival at the ring and can wait up to 240 seconds when well supplied.

The [first confirmed bed hit](results/dragon/first-perch-hit.jsonl) in supplied trial seven on d5f8c40a25ea was on the first perch. The controller recorded 200 → 157.42 dragon health before healing. Player health went from 20 to 14.75. The next samples showed a blocked stance and then unsafe conditions. Seven beds remained and the dragon healed to full. The trial was stopped at 323 seconds after the cycle failed. This excerpt contains only the placement and recovery samples. It is neither a cycle kill nor evidence of a fresh-world win.

In [trial eight](results/dragon/two-hits.jsonl) on 9acb22ad61c8 the mod recorded its first hit on descent (phase 3) and its second on the perch (phase 6), 28 ticks apart. The two recorded changes totaled 80.98 damage before healing. The bot went from 20 health to 9.50 after the two hits and died at 239.94 seconds. The supplied test failed. The server damage ledger was unavailable, so attribution here is from client observations.

The [first supplied iron trial](results/dragon/iron-corner.jsonl) used six beds, iron gear and ample food and arrows on 7812921454d7. A corner placement behind the pillar recorded 24.76 dragon damage on descent. At the following sample the player had 18.63 health and recovered to full. A second corner was selected but there was no second confirmed hit. The dragon healed to full and the bot cleared a crystal. This was a failed cycle.

Fresh series six stopped after 1,990 seconds, including a death, a rebuilt bucket kit, and a stalled search on a sandstone shore. The runner recorded failure and clean shutdown. Dry surveys now check support beneath dune crossings, as foraging already does. Series seven started on dc3666b671b8 in a desert and had no wood after six minutes.

[Supplied retreat meal trial three](results/retreat-meal.jsonl) on c7fe3e3522c4 is invalid for damage verification. The old verdict is retained as recorded. Its filter compared player damage ticks with world age and discarded valid events. The bot opened a gap from two pursuing zombies, ate once and reached full hunger in 118 ticks. The empty damage list cannot establish a clean escape.

The first raised-bed trial on 852f09d45f5e placed two support blocks but no bed. The bot lost health, switched to crystal cleanup and failed the test. This run exposed the damage-clock mismatch. Treat empty filtered damage logs on earlier runs as inconclusive.

[Retreat meal trial four](results/retreat-verified.jsonl) on 487eb82aafff repeated the chase with a known setup hit, two damage log reads and an independent server statistic. The damage counter stayed at 73 tenths, the player consumed one meal and finished 11.82 blocks from the nearest pursuer after 120 ticks. This fresh result supersedes the invalid trial three verdict.

[Snow stair trial two](results/snow-stair.jsonl) on the same build reconstructed the snowy terrain from series eight. The bot cleared single-layer snow above the planned cut and descended three dry steps in 198 ticks, then held its landing for 12 ticks. The first trial was rejected because a harness wait command occurred during the observation interval. The retry used passive observation.

The [first confirmed raised-bed hit](results/dragon/raised-hit.jsonl) on ef2b38544c82 occurred during descent. The supplied iron trial placed two support blocks and one bed. The native report measured 9.61 damage to the dragon. The server recorded 0.42 bed damage to the player and 10 additional damage from mob attacks. The bot abandoned the cap after one use and the dragon healed. This is a failed cycle and provides no evidence of a solo campaign victory.

[Supplied quarry trial three](results/quarry.jsonl) on b509e9e78802 passed both mirrored low stone pickups. The two-block case took 54 ticks, the three-block case took 66 ticks and both held a dry landing for 13 ticks. In the earlier three-block trials the controller discarded the intended stance while airborne.

Series nine stalled below ground during the iron search after using its gravel survey allowance. I terminated the run at 2,264.61 seconds. The streak runner recorded a failure, and the client exited cleanly. A [restart from the saved quarry](results/quarry-resume.jsonl) using 60fabe7e522f collected gravel, obtained flint at 31.22 seconds, had flint and steel by 32.57 seconds and surfaced by 42.49 seconds. The restart reset the campaign counters and is ineligible for the streak. The exhausted-budget case is covered separately by a Rust replay with simulated drops.

The [supplied worn-tool escape](results/worn-stair.jsonl) on 18fd9bceffc4 spent eight remaining uses across two ordinary stone picks and one wooden pick, left the iron pick on three uses, and reached surface wood in 764 ticks. An earlier build treated all damage data as customization and dug by hand. The current guard retains customized tools.

Both [no-bed End trials](results/dragon/no-beds.jsonl) timed out after 20 minutes. Trial 15 first observed 100 or less dragon health at 1,186.98 s and finished at 97.5. Trial 16 reached that milestone at 638.1 s and finished at 50.75. Both used supplied gear and food. These are different live fights with different landing timings. The two observations do not establish a reliable time improvement.

On 18fd9bceffc4 the [supplied lake trial](results/portal-visible.jsonl) recorded ignition at 66.82 seconds and Nether entry at 72.88 seconds. The entire test took 84.939 seconds. A separate conventional portal trial on the same build lit the frame but failed transit, ending on top of the frame. Neither test counts toward the fresh-world streak.

The [conventional portal rerun](results/portal-visible.jsonl) on 0a85e14223fa recorded ignition at 9.675 seconds and Nether entry at 15.726 seconds. A separate [pillager pursuit](results/pillager-meal.jsonl) on that build recorded one meal, no damage and resumed travel within 112 ticks.

[Supplied cycle trial 17](results/dragon/first-perch-17.jsonl) on 18fd9bceffc4 rejected the raised attempt due to a nearby Enderman. One first-perch bed hit dealt 43.06 dragon damage. Server records show 1.37 self damage before regeneration. The dragon recovered and the cycle failed. The trial stopped early by design and did not measure the conventional finish.

[No-bed fallback trial 18](results/dragon/fallback-win.jsonl) on d5555fc7a7cd reached the win screen after 977.79 seconds with 20 health and 134 of 192 arrows remaining. The ordinary supplied trial passed with a clean shutdown. Its damage buffer was possibly truncated, and this mode did not check the saved kill flag. This was a supplied End start with no beds, no proof of a bed cycle and no credit toward the fresh-world streak.

[Three early shearing trials](results/early-shears.jsonl) on 3fa2bdc0d6d0 began with four iron ingots, no shears, no wool and no food. Trials 8 and 10 spent two ingots each, picked up five wool each from two distinct sheep and resumed foraging. Trial 9 collected two wool from one sheep and failed the second pickup check. No beds were crafted in these tests.

[Fresh series 11 inventory observations](results/series-11-milestones.jsonl) on 0a85e14223fa include a first stone pick at 261.46 seconds, all four iron armor pieces by 1,550.38 seconds and a diamond pick at 1,876.27 seconds. The first sample with at least three matching wool came later, at 2,205.01 seconds. Timings measure the first inventory sample, and the milestone file does not establish a portal crossing or win.

[Early shearing trials 11–13](results/early-shears.jsonl) include two failures on d11fa8d622c0 and one pass on 87fa2afa19bf. The latter collected five wool from two sheep. A single pass after the tracking change does not establish repeatability.

The first [supplied underground cooling trial](results/deep-lake.jsonl) on 87fa2afa19bf followed the mine down to Y−54, cooled a lava source at Y−55 and picked up one obsidian by tick 721. This trial preceded the independent server damage and mining statistic checks. Ten obsidian and portal transit still need separate verification.

The [ten-source trial](results/deep-lake.jsonl) on 87fa2afa19bf recorded ten distinct cooled blocks and inventory gains between ticks 738 and 2,629. The server counted ten obsidian mined and zero damage. The supplied test ended after pickup. This verifies collection on the prepared 2×5 lava pool, not finding the pool in an unassisted run or completing a portal in the same trial.

[Series 11 continued](results/series-11-milestones.jsonl) through ten obsidian in an unassisted world. Inventory samples first showed one at 3,966.98 seconds and ten at 4,062.27 seconds. Every pickup sample showed full health, full hunger and zero respawns. The bot still needed ignition supplies.

[Series 11 ended as a failure](results/series-11-stop.jsonl). After smelting the ignition ingot, the bot repeated an idle gravel survey at step 149 for over 90 seconds. I terminated the run at 4,223.65 seconds. The client exited cleanly and the streak runner recorded a failed first attempt. A saved checkpoint can test recovery but cannot qualify for the streak.

The [checkpoint replay](results/ignition-replay.jsonl) on 8f5268110d5f left the stalled stair and recorded gravel at 31.04 seconds, flint and steel at 90.61 seconds and the first Nether campaign sample at 104.28 seconds. The replay used the original survival inventory and terrain. The build change and restart disqualify it from the fresh streak.
