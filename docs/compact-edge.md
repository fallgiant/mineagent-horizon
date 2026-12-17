# Four-block lake-edge portal

The [controller](../mod/mineagent/src/core/src/speedcast/edge.rs) uses the classic temporary plug and water placement on four consecutive lava sources. [Minecraft Wiki's portal tutorial](https://minecraft.wiki/w/Tutorial%3ANether_portals) describes the small inverted L. [A Collection of Minecraft Java Speedrun Portals](https://www.youtube.com/watch?v=CV5Lv7pYTBo) explains the risk of lava refilling the plug before water reaches it. [This speedrun demonstration](https://www.youtube.com/watch?v=hIqvlqDXB8Q) shows a dirt plug and rear support. These references motivate the technique. The exact layout below uses fixed reachable faces for the Horizon client.

## What counts as a site

The controller requires integrated solo Overworld survival, placement and breaking permission, a stable bank, flint and steel, a water bucket, an empty bucket, two spare inventory slots, two dirt and twelve cobblestone. A runner without dirt can use fourteen cobblestone and a stone or better pick with at least two confirmed uses. The runner prefers a shovel for the dirt plug. Without one it holds a spare building block or the recovered water bucket and digs at hand speed. A forty-tick limit on that cut triggers an attempt to retrieve the water. The frame needs a four-source straight edge with two more sources behind its center and a solid floor below the temporary plug. The second central cell can sit above solid ground or a lava source. When it sits above lava, the runner must observe obsidian below the drain before removing the plug. A failed cooling check triggers water recovery. The controller checks all four rotations. Before a water pickup, a preview requires two empty buckets, no water bucket, three spare slots and the same site checks. A deeper central hole, slow flowing lava, blocked upper work area or inadequate stock leaves the existing mould selector available.

## Recovering the tenth bucket

The frame needs ten pours. With at least ten reachable sources outside the six cells used for the opening, the runner uses the normal water placement. With exactly nine it first checks whether the empty bucket can reach the second central cell from the dry bank. It places the temporary plug, collects that central source before placing water, and verifies both the inventory change and the source disappearing. A refill, a missing bucket receipt or a lost donor invalidates the plan. Fewer than nine reachable donors cannot fund this layout.

## Uneven and obstructed banks

If perpendicular bucket rays leave too few donors, the controller checks up to 24 additional angled rays from already verified dry positions. It rechecks reach and the actual source before each scoop. No new ledge is required.

Clean banks take priority. In a fresh solo world with breaking and placement enabled, the runner can clear at most two single-block dirt, grass block or coarse dirt obstructions on the rear row. It leaves the entrance, front bank and supporting floor intact. Each cut requires the exact targeted cell. The runner then checks the real layout again before placing the plug. The client cannot distinguish player-placed dirt from identical natural soil. Disable breaking to forbid these cuts.

## Fire at the bank

The survey still prefers any fully verified clear compact rim. If the nearest lip catches fire above a short grass or fern block, the bot can wait once per speedcast controller for up to 100 game ticks (five seconds at 20 TPS). It needs both break and placement permission and must already stand safely on the dry rear row. The planner tests whether that single flame is the only obstruction by temporarily treating the cell as air for a read-only feasibility check.

During the wait the only action is `game.get_state`. Movement away from the safe stance, nearby fire spread, damage, threats or insufficient supplies stop the wait. Once the flame disappears, the controller checks the actual rim, supports, available sources, movement and pickup rays again. Burnt vegetation may disappear, but newly required cuts cancel the attempt. The controller never uses the projected terrain to click or walk. On timeout or rejection the campaign resumes its ordinary replanning and cast cooldown.

The campaign reports `waitingForShoreFire` in `compactEdgeTrace.status` with the fire cell and start tick. Terminal reasons include `shoreFireTimeout`, `shoreFireUnsafe` and `shoreFireChanged`. These cases need live trials with ordinary random ticks. The supplied late-survey regression freezes random ticks to isolate selection and casting on an intact rim.

## Geometry

Local x runs along the shore. Positive z points into the lake. The surface lava layer is y = 0. Feet on the natural bank are at y = 1. The plan's `base` is x = 0, y = 0, z = 0.

```text
              x    0 1 2 3
start     z = 1    ~ ~ ~ ~       ~  lava
          z = 0    ~ D W ~       D  removable plug, W  bucket source
          z =-1    . . . .       .  natural bank
          z =-2    . . . .

after cut z = 1    ~ O O ~       O  confirmed obsidian
          z = 0    O w W O       w  flowing water

water feed before casting, looking into lake
           bank z=-2     guard z=-1    frame z=0    rear z=1
    y=4      . . . .      # D . .       # W w .      # # # .
    y=3      . . . .      . . . .       . w w .      . # . .
    y=2      . # . .      . . . .       . w w .      . # . .
    y=1      . # # .      . . . .       . w w .      . # # .
    y=0      . . . .      . . . .       O w w O      ~ O O ~
```

The two outside obsidian blocks are corner supports. Two rear obsidian blocks support the tower and a low backstop. The two central holes stay open while the sides set. The upper source at (1,4,0) has only one horizontal outlet, over the second drain. Every side pour requires observed adjacent water, including on the secondary column.

After the second column is capped at (2,4,0), the runner checks that the backstop is intact and the chute contains only air or flowing water. It casts the second drain, then collects both remaining lava loads before sealing the first one. This leaves a bucket free for immediate source retrieval. The runner waits for both columns and the immediate bank to drain before climbing onto the lower work step. It removes its own front guard at (1,4,-1), replaces it with the final water, and pours the last lintel cell against the left shoulder. This brief front pour can run onto the bank, so the last lava is already in hand and the runner stays on the raised block within pickup reach. Only a dry, empty 2 × 3 aperture with all ten required obsidian cells and recovered water allows ignition.

### Containment evidence

In supplied trial `edge_cast2`, the previous unguarded source appeared at tick 427. At tick 437 the controller observed water above the outside post, forward over the bank and over the second drain. By tick 491 no lava remained. That trial motivated the upper guards. A changed guard, unexpected lateral water or prolonged wait during the main pour cancels the remaining work and requests source recovery when an empty bucket is available. The controller cannot guarantee retrieval if interrupted or both buckets are full.

In supplied trial `edge_cast3`, the two chutes stayed inside the frame through six side casts and the first lintel cast. The secondary chute continued receiving water across the side after its top was sealed, causing an unnecessary stop and water recovery. This is why the floor pour checks the remaining stream instead of waiting for dry air.

In supplied trial `edge_cast4`, the first nine frame cells set. The runner recovered water at tick 891, but residual flow still covered the bank at tick 906 and interrupted the second plug cut. It cleared at tick 985. The controller now waits for observed drainage before both the final cut and ignition, with a 180-tick limit.

## Measured baseline and trip reduction

Four supplied trials on `native-7ec3f5b-67f851dc467a` reached the Nether after confirmed lighting and water recovery. Each started with equipment beside a flat four-by-six pool. Times include the portal transition.

| Trial | Rotation | Ignition ticks | Entry ticks | Entry seconds | Lake cobblestone generated |
| --- | ---: | ---: | ---: | ---: | ---: |
| edge_cast5 | 0° | 982 | 1,085 | 54.261 | 4 |
| edge_cast6 | 90° | 1,021 | 1,126 | 56.256 | 5 |
| edge_cast7 | 180° | 972 | 1,083 | 54.137 | 0 |
| edge_cast8 | 270° | 1,033 | 1,139 | 56.982 | 0 |

In `edge_cast5`, the first lintel set at tick 741. The runner then returned to the same shore for one bucket before the first floor block set by tick 807. The 66-tick interval includes the pickup and pour, so eliminating that trip cannot be credited with the entire interval. Rotations 90° and 180° showed the same sequence. The revised controller pairs those loads when a second source is reachable from the same stance or within two blocks. It also checks whether an earlier position on the same dry shore has a clear pickup ray. If the actual arrival ray misses, the original perpendicular stance remains available. Neither change permits walking on cooled lake cells as a collection stance.

The four generated cobblestone cells in `edge_cast5` were at local x = 0 and 3, z = 1 and 2, in the original pool. They first appeared between ticks 925 and 982, after the principal water pickup at tick 904. The frame had already received all but its last lintel cell, and the final lava was carried. This is residual flow over spent sources. The guard still waits for a dry working area, even when the inventory already confirms water recovery.

The table predates the paired lintel trip and shortened approaches. It measures this fixture only. Comparing the new timings requires rerunning the same rotations.

## Why each click needs confirmation

The pinned Horizon revision is `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`. The relevant source locations are under `crates/`.

* `horizon-client/src/game.rs` at `Game::pick` and `horizon-client/src/game/items/clip_ray.rs` distinguish solid outline targeting from a fluid hit. The test fixture filters ordinary lava outlines from the simulator's block ray only. The world and fluid ray remain intact.
* `horizon-client/src/game/items/buckets.rs` at `bucket_hit` selects the nearer block outline or source for an empty bucket. A filled bucket uses the adjacent cell of the clicked solid face for this layout. `horizon-world/src/level/buckets.rs` at `plan_pour` decides whether the actual cell accepts a pour.
* `horizon-world/src/level/fluids.rs` at `fluid_tick_delay`, `spread` and `should_spread_liquid` gives water a five-tick delay and ordinary Overworld lava a thirty-tick delay. Downward spread takes priority. Contact with water beside or above a lava source makes obsidian. Flowing lava can yield cobblestone. The controller never uses a timer as evidence of conversion.
* A confirmed plug and inventory loss authorize breaking only that exact dirt or cobblestone cell. A changed source, missing bucket delta, missing coolant, failed conversion or unsafe work area stops advancement. A lost click times out without blind recasting. If interrupted, placed supports or a water source can remain. No general cleanup dig is authorized.

The Rust tests exercise rotated face geometry, permission changes, wetting evidence and inventory receipts. They do not simulate liquid ticks. Live trials measure flow, aiming and traversal under game physics. A supplied run does not count toward unaided credits.
