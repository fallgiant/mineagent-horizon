# Four-block lake-edge portal

The [controller](../mod/mineagent/src/core/src/speedcast/edge.rs) uses the classic temporary plug and water placement on four consecutive lava sources. [Minecraft Wiki's portal tutorial](https://minecraft.wiki/w/Tutorial%3ANether_portals) describes the small inverted L. [A Collection of Minecraft Java Speedrun Portals](https://www.youtube.com/watch?v=CV5Lv7pYTBo) explains the risk of lava refilling the plug before water reaches it. [This speedrun demonstration](https://www.youtube.com/watch?v=hIqvlqDXB8Q) shows a dirt plug and rear support. These references motivate the technique. The exact layout below uses fixed reachable faces for the Horizon client.

## What counts as a site

The controller requires integrated solo Overworld survival, placement and breaking permission, a stable bank, flint and steel, a water bucket, an empty bucket, two spare inventory slots, one dirt and nine cobblestone. The runner prefers a shovel for the dirt plug. Without one it holds a spare building block and digs at hand speed. A forty-tick limit on that cut triggers an attempt to retrieve the water. The frame needs a four-source straight edge with two more sources behind its center and a solid floor below the two central rim cells. Ten additional exposed sources must be reachable from adjacent dry shoreline. It checks all four rotations. A deeper central hole, slow flowing lava, blocked upper work area or inadequate stock leaves the existing mould selector available.

## Geometry

Local x runs along the shore. Positive z points into the lake. The surface lava layer is y = 0. Feet on the natural bank are at y = 1. The plan's `base` is x = 0, y = 0, z = 0.

```text
              x    0 1 2 3
start     z = 1    ~ ~ ~ ~       ~  lava
          z = 0    ~ D W ~       D  temporary dirt, W  bucket source
          z =-1    . . . .       .  natural bank
          z =-2    . . . .

after cut z = 1    ~ O O ~       O  confirmed obsidian
          z = 0    O w W O       w  flowing water

side view of work layers, looking into lake
           front z=0    rear z=1     bank z=-2
    y=4      . O O .      . # # #      . . . .
    y=3      O . . O      . # . .      . . . .
    y=2      O . . O      . # . .      . # . .
    y=1      O . . O      . # . .      . # # .
    y=0      O O O O      ~ O O ~      . . . .
```

The two outside obsidian blocks are corner supports. The two rear obsidian blocks support the work area. The two central holes remain open as drains until the side columns are complete. The controller places the water against the upper rear beam, first at x = 1 for the left post, then x = 2 for the right post and first lintel cell. It fetches two lava loads before filling the drains. It fetches the final lava before placing the last water at x = 3 above the right post. This last source can spread sideways, so it is recovered as soon as the lintel placement is confirmed. Only a dry, empty 2 × 3 aperture with all ten required obsidian cells and recovered water allows ignition.

## Why each click needs confirmation

The pinned Horizon revision is `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`. The relevant source locations are under `crates/`.

* `horizon-client/src/game.rs` at `Game::pick` and `horizon-client/src/game/items/clip_ray.rs` distinguish solid outline targeting from a fluid hit. The test fixture filters ordinary lava outlines from the simulator's block ray only. The world and fluid ray remain intact.
* `horizon-client/src/game/items/buckets.rs` at `bucket_hit` selects the nearer block outline or source for an empty bucket. A filled bucket uses the adjacent cell of the clicked solid face for this layout. `horizon-world/src/level/buckets.rs` at `plan_pour` decides whether the actual cell accepts a pour.
* `horizon-world/src/level/fluids.rs` at `fluid_tick_delay`, `spread` and `should_spread_liquid` gives water a five-tick delay and ordinary Overworld lava a thirty-tick delay. Downward spread takes priority. Contact with water beside or above a lava source makes obsidian. Flowing lava can yield cobblestone. The controller never uses a timer as evidence of conversion.
* A confirmed plug and inventory loss authorize breaking only that dirt cell. A changed source, missing bucket delta, missing coolant, failed conversion or unsafe work area stops advancement. A lost click times out without blind recasting. If interrupted, placed supports or a water source can remain. No general cleanup dig is authorized.

The Rust tests exercise rotated face geometry, permission changes, wetting evidence and inventory receipts. They do not simulate liquid ticks. The supplied lake trial is needed to measure flow, aiming and traversal under live physics. A supplied run does not count toward unaided credits.
