# From a broken log to a delivered supply order

Build one complete trip first. Given a trusted request for four logs, leave camp, collect four **new** logs, return with a food reserve and verify that the intended recipient got them. A helper stuck at the last step should say what it still holds and where it can meet. This single trip exercises sensing, planning, pickup, interruption, travel and cooperation before introducing recipes or a fleet.

The December fleet report records three diamond advancements, ten subsequent helper deaths and an operator moving dropped diamonds. It establishes no autonomous delivery. The same run recorded 25 failed table placement attempts and three occupied furnace failures, including retries. Use these as regression scenarios for the updated pin. They predate its fixes. See `docs/FLEET-20261215.md` inside the reference and [native evidence by feature](STATUS.md). Everything proposed below is design work unless explicitly identified as observed.

## Reproduce the name inventory

From the checkout, with Python 3 and Rust 2024 available, run

```sh
python3 tools/parity/catalog.py --reference "$HOME/horizon-mineagent/reference/fleet-20261215"
```

Omit the option when the full snapshot is installed under this checkout's `reference/fleet-20261215`. Add `--json` for sorted matched, missing and Horizon-only lists. For regression checks compare missing **sets** across revisions so a new name cannot hide a removal. Gaps are normal output. A failed build, pin mismatch or duplicate spelling is an error.

On December 15 the offline Rust MCP advertised 44 names. **36 of 102** Java bridge catalog names matched, plus **3 of 4** TypeScript virtual names. The missing virtual name was `agent.call`. Horizon added `inventory_select`, `combat_guard`, `combat_self_defense`, `mineagent_instances` and `horizon_control`. Re-run after edits. The following groups account for all 66 bridge gaps at that measurement.

| Missing names | First decision |
| --- | --- |
| 8 world, 10 inventory | Expose loaded blocks, entities and revisioned slots before adding transfer or placement. Compare hotbar indexing and selection semantics before aliasing `inventory.select_hotbar`. |
| 5 crafting, 4 station, 2 furnace, 3 food | Share an inventory evidence stream and one menu owner. Start with a table, one recipe and one smelt. |
| 11 baritone, 3 travel | Prioritize pause/resume, destination by block and exploration. Defer flight until landing and return tests pass. |
| 7 player, 2 combat | Add bounded use and cancellation first. Check separate entity stop/status behavior against the existing controller. |
| 1 each in agent, chat, connection, events and game | Test cursor replay and reconnect before deciding which polling and resume wrappers to expose. |
| 6 meteor | Module controls depend on another client. Track separately and avoid advertising inert names. |

The script checks both reference inputs against the tracked SHA-256 manifest, builds the working tree offline in a temporary target directory and sends only `tools/list` over stdio. It compares the bundled Java catalog export and pinned adapter declarations with Horizon's dot-to-underscore spelling. It does not enumerate a running Java registry, inspect permissions, compare schemas or invoke handlers. A different name may implement part of a feature. A matching name can still reject a job kind or miss server updates. [Discovery parity](../tools/parity/README.md) tests queries over supplied catalogs. Keep separate evidence for names, contract fixtures, simulated outcomes and native outcomes.

## Behavioral contracts to port first

Source paths below are relative to `src/main/java/dev/mineagent/` in the expanded pin.

1. **Incoming evidence.** Follow `game/ServerInventoryEvidence.java`. Clear slot history on player replacement. Tag each observation with session, dimension, menu, slot and monotonic revision. Capture a baseline before sending input. Distinguish unseen chunks from air and predicted changes from incoming updates. If the host lacks an observation, return an explicit unknown and identify the missing feed.
2. **Pickup accounting.** Use an item multiset across player slots. A broken block opens a pickup search around its last position. A drop entity guides the route. Only count a fresh net gain after excluding concurrent transfers and crafting. If attribution is ambiguous, reconcile at camp. On full inventory merge compatible stacks or return with a partial load. Never discard a teammate's reservation.
3. **Placement and cleanup.** Port `game/StationPlacement.java` and `game/StationController.java`. Check up to 36 supported, reachable, visible, collision-free candidates. In survival, join a matching block update with a station item decrease in either order. Test the Java placement timeout at phase ticks 40 and 41. Preserve occupied furnaces, allow one carried fallback and honor private mode. After cancellation or reconnect leave uncertain property in place.
4. **Menu transactions.** Use `game/CraftingController.java` and `game/InventoryActions.java` as fixtures. Bind each click to its menu revision and expected cursor stack. Re-read after a correction. Count output collected into player inventory, including partial batches. An emergency can interrupt any phase. Resume from observed remaining demand after closing or reconciling the menu.
5. **Travel transitions.** Start with `game/BoatPlacement.java` fluid ray and collision checks. Verify vehicle identity, passenger attachment and dry dismount separately. Keep the last reachable shore as a fallback. Treat a mounted but motionless boat as a failed crossing after a bounded progress window.

## Strategy and progression

Use the existing goal, job, watch and trace surfaces. Store each order's requester, destination, quantity, deadline if supplied, protected items and acceptable substitutions. Record the strongest evidence reached for each batch as acquired, carried, deposited or received. A loss can reduce carried stock without erasing history. Reconcile unfinished orders before resubmitting inputs.

| Unlock | Decision rule | Demonstration |
| --- | --- | --- |
| 1. Return trip | Estimate return food from observed travel cost by terrain plus a reserve. Reject a leg with no known retreat or insufficient supplies. | Stop a four-log trip after two if flooding closes the short route. Report two carried and two outstanding. |
| 2. Bootstrap | Expand recipes backward from the requested output. Reserve tool ingredients, fuel and replacement durability before allocating surplus. Break cycles with a gather step or report the missing prerequisite. | From an empty pack make a starter tool, keep a spare stick budget and collect stone without spending reserved delivery logs. |
| 3. Field kitchen | Compare forage, harvest and cooking by edible portions after travel, fuel and replanting. Use `game/FoodController.java` as a baseline for retry limits. | Replant a permitted plot, retain seed stock and send a hungry partner the first ready portion. |
| 4. Iron workshop | Batch compatible orders by furnace capacity and available fuel. Reassign waiting time to local tasks within a return radius. | Two helpers share a site, one furnace is occupied, and all foreign contents survive. |
| 5. Expedition | Price a candidate by expected useful output per round-trip minute after reserve checks. Prefer a short scouting trip when route uncertainty could reverse the ranking. | Choose between a nearby depleted cave and a distant survey. Explain the deciding observation and change course when it expires. |
| 6. Sustained settlement | Derive reorder points from consumption during the measured replenishment time plus an emergency kit. Cap production at agreed stock levels. | Support a second expedition from stored surplus, then idle without repeatedly harvesting a full pantry. |

## Outdoor skills worth testing independently

- **Daylight turnaround.** Learn the time to reach shelter from recent trips. When daylight falls below that estimate plus a margin, choose a verified camp or request permission for a temporary shelter. Check headroom, access and an exit. Do not assume sleeping will advance multiplayer time.
- **Reversible cave survey.** Record junctions with the cost of climbing back out. Before a one-way drop, reserve enough blocks and durability for the ascent. Mark a branch exhausted only after scanning its loaded extent. A changed wall invalidates the affected edge.
- **Air-aware work windows.** Measure descent and ascent separately. Admit one underwater task only if the conservative return fits the air budget. Repeated refill without confirmed work should move staging to a nearer air pocket or report a dry alternative. Leave the existing rescue reflex enabled.
- **Wet-weather routing.** Recheck exposed paths, visibility and safe waiting spots when conditions change. Compare a sheltered detour against waiting at camp. Reject exposed treetops as storm shelters even if navigation can stand there.
- **Low-impact camps.** Select a permitted footprint outside paths, crops and doorways. Keep a placement ledger for lights, tables and temporary steps. On departure remove only unchanged, confirmed placements whose removal preserves an exit for everyone.
- **Survey memory.** Store resource sightings with dimension, last observed revision, remaining estimate and access cost. Expire negative sightings on chunk changes. Send a scout to the nearest viewpoint that can resolve two disputed routes before committing a loaded carrier.

## Teammate services

- **Moving rendezvous.** Offer two reachable meeting points using the slower player's arrival time. Hold the agreed one until a timeout to prevent two followers circling. If the recipient disappears, retain the parcel and privately report the last agreed meeting point.
- **Receipt-backed courier.** Reserve a parcel under an order ID. Accept a matching recipient inventory gain from a cooperating client or explicit trusted acknowledgment for that parcel. Report an authorized chest delta as deposited. A nearby stranger picking up an item never closes the order. Deduplicate acknowledgments across reconnects.
- **Trail support.** Track the slowest member and leave doors, ladders and narrow bridges clear. Wait on a wide tile before a crossing and regroup after it. Offer food or spare tools only from unreserved surplus.
- **Recovery runner.** On a trusted recovery request estimate reachability from the last known dimension and route. Report uncertainty about unloaded drops. Bring a cheap return kit, inventory recovered stacks separately and stop after one failed retrieval until conditions change.
- **Work sharing.** Lease a bounded patch, station or haul to one worker with expiry and a generation number. Reject stale completions. Re-scan abandoned work before reassigning. Park idle workers outside the active footprint and publish remaining quantities instead of movement counts.
- **Quiet assistance.** Coalesce repeated failures by order and cause. Send a trusted requester one actionable choice when blocked, then update only on a material change. A chat message from another bot can supply telemetry but cannot authorize a new order.

## Offline benchmark plan

Replay timestamped observations through the pure core with fixed seeds. Save the input trace, chosen action, reason, inventory deltas and terminal state for each failure. Compare each policy with a simple baseline on the same seeds. These are proposed fixtures, with no gameplay results claimed.

| Fixture | Perturbation and baseline | Pass condition |
| --- | --- | --- |
| Four logs | Start with four old logs, deny one break, move one drop and fill the last slot. Compare with counting breaks. | No old stock counted. Every unit delivered or explicitly outstanding. |
| Phantom station | Permute block and slot events, omit one, replay an old session and replace a claimed station. Compare with local block prediction. | Zero false claims and zero removals of foreign property. |
| Interrupted smelt | Cancel at each menu phase, inject a stale click and reconnect after collecting half. Compare with restarting the batch. | Inputs, fuel, outputs and residual contents reconcile. No duplicate collection. |
| Flooded shaft | Replay three refills without work, then add a dry ledge. Compare with shortest path. | Rescue remains active, no repeated identical dive and progress resumes only on new evidence. |
| Last boat | Block the launch with a partial block, delay mount confirmation and obstruct the far shore. Compare with direct swim. | No duplicate launch. Reach dry ground or retreat with a specific reason. |
| Relay race | Delay recipient, duplicate receipt, disconnect carrier and let another player collect a drop. Compare with sender inventory loss. | Zero false deliveries or double credits. Report unreconciled loss. |
| Split quarry | Run one, two and four simulated workers with a lease expiry and block rollback. Compare with static equal partitions. | No concurrent ownership. Count confirmed net cells per worker-minute and time blocked by peers. |

Gate on zero false success, unauthorized loss and ignored stops across the fixture suite. Report completion rate, deaths, reserve violations and p95 ticks to completion with timeout counts alongside it. Include failed trips in total worker time. Run ablations without survey memory, return reserves and leases to isolate each benefit. Promote a feature to native-verified only after a separate observed run records the same terminal evidence.
