# Survival and fleet experiments

## What the progression planner can do

`agent.progression` takes a fresh snapshot and proposes one step. The caller owns execution. Replan after each outcome, especially after an inventory swap, drop pickup, change of dimension or interruption. Current inventory totals drive completion. A job returning success only tells the caller when to look again.

| Goal | Evidence for completion | Example next step |
| --- | --- | --- |
| `resource` | At least `count` carried copies of `item`, default 1. The aliases `log` and `planks` accept mixed species. | Gather a locally observed log, then verify the exact species in inventory. |
| `tools` | A stone, copper, iron, diamond or netherite pickaxe with at least three uses left | Follow the missing material chain to a single craft or acquisition. |
| `iron` | At least `count` iron ingots, default 3 | Smelt a batch limited by raw iron, the chosen fuel and the remaining deficit. |
| `food` | At least 18 hunger and 16 carried nutrition | Eat from safe supplies, cook a batch, craft bread, or check for a reachable ripe crop. |
| `portal` | Current dimension is the Nether | Look for a lit portal or prepare supplies for construction. |
| `eyes` | 12 carried eyes plus `eyeReserve`, default 2 | Deduct existing eyes, powder and rods before planning supply trips. |
| `dragon` | In the End, an identified dragon defeat event in this session with no living dragon in view | Check progression gates and report the next missing observation or action. |

The planner does no terrain work outside a world. It pauses for immediate hazards, death and open menus. The gathering survey covers a six-block radius and excludes unknown neighbors, unsupported falling material, lava and the block underfoot. A short A* search tests access without placing or breaking blocks. This local check does not establish ownership of a field or structure. A caller must restrict work to its assigned area. The general mining controller can choose a different target if terrain changes. Recheck the source before dispatch.

For example, ask for `{"goal":"resource","item":"spruce_planks","count":8}`. A held spruce log and a matching world recipe can yield a recommendation for one batch. Submit the proposed `next.arguments` to the relevant controller. Use the detached job lane for crafting and smelting. Wait for its terminal event and evaluate `{"conditions": next.verify}` with `agent.verify`. A failed check should trigger inspection of the station, slots and drops before a retry. A missing `next.tool` means no automatic action is proposed.

The planner does not autonomously build portals, locate fortresses, trade, solve strongholds or complete the End fight. A dragon defeat and a verified solo game completion are separate results. The planner cannot recover a defeat after the event moves out of the retained history. Persistent runs need a durable record.

## What to build next

The December 15 fleet review recorded 25 failed table placements, three occupied-furnace failures, ten helper deaths and about 44 combined minutes blocked on navigation. One worker triggered 225 air recoveries. Helpers acquired diamonds without establishing independent delivery. Those observations motivate the following tests.

### 1. Carry a return budget on every trip

At each confirmed landing, save a waypoint with dimension, a return-path estimate, remaining food, durability, scaffold count, dry exits and nearby hazards. Recalculate the reverse path independently. A one-way drop can invalidate it. Before a worker crosses a gap or descends into a cave, reserve enough blocks for a return route, food for the journey and a spare tool. Backtrack to the last viable waypoint when the reserve shrinks. Test with a partially flooded shaft, a broken bridge and a missing return ladder. Score cargo returned and food consumed per successful trip.

### 2. Confirm deliveries at both ends

Give each transfer a unique ID and a manifest of item IDs and counts. The sender records removal and the recipient or depot records the matching increase. When a client disconnects between the two observations, mark the transfer unresolved and reconcile both inventories before retrying. Exercise five workers delivering mixed stacks to one nearly full depot. Report missing, duplicated and unattributed units separately. A mined resource counts toward deliveries only after the second observation.

### 3. Remember failed approaches by terrain

Store an approach with the target coordinates, dimension, face, relevant block states and reason for failure. On a blocked route, try an alternate face or a dry entry before repeating the same action. Expire the failure after a nearby block update or a short cooldown. Keep the memory scoped to the current world. Replay a station blocked by an entity, a submerged work face, a refilled gravel column and a corrected block prediction. Measure retries per confirmed change and the longest interval with no net progress.

### 4. Let fleet workers lend facilities safely

Have the supervisor assign short leases for stations, adjacent standing positions and access paths. Workers still need a matching placement receipt to recover a station. Expired leases never transfer ownership of the contents. When a private furnace is occupied, leave it intact and ask a different worker for spare capacity. Test simultaneous smelts, a crash while the output is ready, a third party inserting items and a late cancellation. Require zero loss to the third party and exactly one owner per recovered station.

### 5. Calibrate travel with landmarks and eye bearings

Record pairs of observed launch positions and directions for stronghold searches. Reject almost parallel bearings, compare a third measurement against the estimate, and request another observation when the uncertainty is large. Recover dropped eyes before deducting the final budget. The planner already checks all twelve frame states against Horizon’s portal geometry, including its uniformly reversed layout, and lists only the empty sockets. Connect those observations to a guarded placement controller. Test a wrong bearing, a spent eye, partially loaded rooms and a false frame near a second portal. Compare distance walked, eyes spent and actual frame discovery against a follow-the-last-eye baseline.

### 6. Build an interruption ledger

Give a single controller ownership of movement, aim, hands and menu actions per tick. Keep each interrupted operation's expected inventory change and input-release state. After rescue, compare current state with the saved expectation. Resume only the missing work. Replay interruptions during a furnace transfer, a bridge placement, a food action and a water recovery with a pending job. Inspect held keys, container contents, duplicate clicks and whether one terminal event arrived for each operation.

### 7. Measure survival on withheld worlds

Use a small fixed seed set for debugging and a separate withheld set for evaluation. Start each scored run from a fresh survival world with an empty inventory. Record seed, build, configuration, time limit, peak memory, server tick rate, intervention count, deaths, milestone times, dragon identity, exit and return to the Overworld. Any administrative resource grant, teleport, manually resolved handoff or unrecorded restart invalidates a solo-completion claim. Retain failed runs. Increase concurrency only while each client and integrated server stay responsive. Distinguish performance degradation from controller failures by replaying a failed seed on one client.
