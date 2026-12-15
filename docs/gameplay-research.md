# Java survival shortcuts for Horizon 26.3

Ranked by likely effect on completing a fresh run, with implementation cost as a tiebreaker. The mod targets Java 26.3 in `mod/mineagent/horizon-mod.toml`. Community guides describe vanilla play, sometimes on older releases. All route changes below are proposals pending Horizon trials. No Bedrock timing, seed data or hidden world reads are assumed. Rust paths are relative to `mod/mineagent/src/core/src`.

## 1. Keep a shallow lake usable until the last pour

The [surface portal tutorial](https://www.youtube.com/watch?v=hIqvlqDXB8Q) starts on a four-block lip and builds an inverted L to guide water. A [Java runner’s portal variations](https://www.youtube.com/watch?v=CV5Lv7pYTBo) describe the risk of lava refilling a temporary gap and producing cobblestone. The [speedrunning guide](https://mcsr.info/speedrunning/overworld) distinguishes one-deep and deeper builds. A [minimal frame](https://minecraft.wiki/w/Tutorial%3ANether_survival) costs ten ordinary obsidian without corners. Four adjacent sources alone cannot fund it.

**First change to test.** Keep the water on the land side. On a one-layer lake every exposed source lost to runoff directly reduces the budget. Simulate a short dry step or retaining lip between a wide bank and the nearest level frame site. Reject any runoff path toward the pool or retreat lane, including an unknown downhill cell. Try both orientations. Rank valid sites by total bucket walking distance plus support placements. Count each reachable source once and subtract only confirmed ordinary rim obsidian from the requirement. Recompute after each pour. If a source vanishes, replan before moving more water.

`speedcast.rs::site_from_banks` already enumerates shallow surface sources, compact level sites and offsets up to two blocks vertically for longer routes. It accepts the first accessible site and limits route checks. `speedcast/search.rs::clean_bank` protects the approach. Keep those guards. Test a removable one-block step on the **approach**, preserving a level frame and dry work area. Defer the runner’s rapid place/break trick until fluid update ordering is measured.

**Trial.** Rotate a 2×5 single-layer pool through all headings. Compare flat, one-block terrace, downhill leak, partially unloaded bank and nine sources plus one flowing cell. Include a wider pool to distinguish reach from supply. Log source losses, support count, bucket travel ticks and dimension change. Reject a faster route if it floods the exit or silently spends a source on cobblestone.

## 2. Keep moving through a blaze volley

The [Blaze mechanics reference](https://minecraft.wiki/w/Blaze) describes a three-second charge and three shots spaced about 0.3 seconds apart. Treat that cadence as a test input. Horizon may expose only part of a volley.

`combat/tactics.rs::projectile` already predicts relative motion, checks visibility and reacts to the earliest collision within eight ticks. Try a short memory keyed by shooter when identity is available. After the first dodge, prefer continuing sideways toward cover while subsequent observed shots still allow it. Recheck the entire stopping path every tick. Cancel the preference for an incoming crossing shot, ledge, fire, blocked headroom or unknown floor. With no safe lateral lane, use existing defensive behavior. Avoid treating a missed observation as a guaranteed opening.

**Trial.** Replay three shots six ticks apart, then vary their spacing, hide the middle shot and add a second shooter. Compare hits, burning ticks, direction reversals, falls and time to regain cover on a narrow bridge and in a corridor. Require zero new falls.

## 3. Eat from inventory before taking a food detour

Keep village hay as the bulk route. [Mojang’s wheat guide](https://www.minecraft.net/en-us/article/taking-inventory--wheat) describes unpacking bales. `speedrun.rs::inventory_route` already checks the nine-wheat and three-wheat recipes and batches up to three loaves. For a stranded player with a bowl, [Java 26.3](https://www.minecraft.net/en-us/article/minecraft-java-edition-26-3) allows any two mushrooms, including shelf mushrooms. This supersedes the red-plus-brown advice in the [older stew guide](https://www.minecraft.net/en-us/article/taking-inventory--mushroom-stew). The [bowl returns after eating](https://minecraft.wiki/w/Mushroom_stew). `inventory.rs::food_value` credits six hunger points and `utility.rs` treats stew as unstackable.

**Implemented, awaiting wiring.** Add `mod fieldcraft;` to the core crate root. In `speedrun.rs::inventory_route`, after the bread block and before the iron guard, use the following under the existing shortcut checks.

```rust
if food && matches!(next.s("kind"), Some("forage" | "scout"))
    && crate::fieldcraft::can_make_stew(s)
{
    return craft(s, "mushroom_stew", 1, "Make one serving from carried mushrooms.");
}
```

The pure predicate checks the workshop-selected shapeless recipe, expanded alternatives, main inventory counts, free space and idle state. It declines if stew is already carried. It issues no controls and gathers no ingredients. The caller verifies the inventory increase and retains its failure cooldown. The current shortcut is Overworld-only. Nether use would require a separate guarded caller.

**Trial.** Unit fixtures cover same-kind shelf mushrooms, mixed stacks, older restricted recipes, missing ingredients, offhand exclusion, unexpected alternatives, full inventory and duplicate stew. After wiring, check the real recipe snapshot and verify one craft, consumption and bowl recovery. Compare ticks to first meal against foraging. Record how often a bowl is already available before adding a bowl-making route.

## 4. Let visible loot close a specific gear deficit

[Mojang’s wreck guide](https://www.minecraft.net/en-us/article/shipwreck) identifies treasure chests as a possible iron source. `speedrun.rs` already unpacks iron blocks and batches private smelts. In a fresh solo world, check a dry, on-route wreck before opening another vein. Only count transferred ingots. If the observed recipe converts nine nuggets into one ingot, and a table is available, consider that craft for the last missing ingot. Avoid a dedicated search for wrecks.

**Trial.** Compare a dry wreck with eight versus nine nuggets, a submerged chest, a full inventory and an empty chest. Measure time until the required bucket or gear actually appears. Refuse underwater or unowned containers and suppress repeat visits after an empty inspection.

## 5. Choose the cheaper side for the second eye

The [stronghold guide](https://minecraft.wiki/w/Tutorial%3ALocating_a_stronghold) describes bearings toward the starting staircase chunk. The [1.16.1 runner guide](https://github.com/Metacor/Minecraft-Speedrun-Guide) is historical context. Verify actual corridors and frames before descending or spending eyes.

`endgame.rs::track` already records a flight and offsets the next observation by 64 forward and 96 sideways. Evaluate the mirrored lateral offset too. Favor the reachable dry side with a clear throw and pickup area. If both are unknown, scout a short leg and resurvey. Keep `locate`’s twelve-eye reserve. On arrival the [End platform](https://minecraft.wiki/w/End_Platform) is only five blocks square. Preserve `island_landing`’s loaded-route and block checks and reserve a return route before leaving it.

**Trial.** Mirror a shoreline across the first bearing, perturb nearly parallel flights, lose a dropped eye and test exactly twelve remaining eyes. Score eyes spent and ticks to observed frames. Test buried and isolated End platforms with one block too few. Require no unsupported step into the void.
