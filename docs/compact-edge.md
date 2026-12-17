# Four-block lake-edge portal

The [controller](../mod/mineagent/src/core/src/speedcast/edge.rs) uses the classic temporary plug and water placement on four consecutive lava sources. [Minecraft Wiki's portal tutorial](https://minecraft.wiki/w/Tutorial%3ANether_portals) describes the small inverted L. [A Collection of Minecraft Java Speedrun Portals](https://www.youtube.com/watch?v=CV5Lv7pYTBo) explains the risk of lava refilling the plug before water reaches it. [This speedrun demonstration](https://www.youtube.com/watch?v=hIqvlqDXB8Q) shows a dirt plug and rear support. These references motivate the technique. The exact layout below uses fixed reachable faces for the Horizon client.

## What counts as a site

The controller requires integrated solo Overworld survival, placement and breaking permission, a stable bank, flint and steel, a water bucket, an empty bucket, two spare inventory slots, two dirt and twelve cobblestone. A runner without dirt can use fourteen cobblestone and a stone or better pick with at least two confirmed uses. The runner prefers a shovel for the dirt plug. Without one it holds a spare building block or the recovered water bucket and digs at hand speed. A forty-tick limit on that cut triggers an attempt to retrieve the water. The frame needs a four-source straight edge with two more sources behind its center and a solid floor below the two central rim cells. Ten additional exposed sources must be reachable from adjacent dry shoreline. It checks all four rotations. Before a water pickup, a preview requires two empty buckets, no water bucket, three spare slots and the same site checks. A deeper central hole, slow flowing lava, blocked upper work area or inadequate stock leaves the existing mould selector available.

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

## Why each click needs confirmation

The pinned Horizon revision is `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`. The relevant source locations are under `crates/`.

* `horizon-client/src/game.rs` at `Game::pick` and `horizon-client/src/game/items/clip_ray.rs` distinguish solid outline targeting from a fluid hit. The test fixture filters ordinary lava outlines from the simulator's block ray only. The world and fluid ray remain intact.
* `horizon-client/src/game/items/buckets.rs` at `bucket_hit` selects the nearer block outline or source for an empty bucket. A filled bucket uses the adjacent cell of the clicked solid face for this layout. `horizon-world/src/level/buckets.rs` at `plan_pour` decides whether the actual cell accepts a pour.
* `horizon-world/src/level/fluids.rs` at `fluid_tick_delay`, `spread` and `should_spread_liquid` gives water a five-tick delay and ordinary Overworld lava a thirty-tick delay. Downward spread takes priority. Contact with water beside or above a lava source makes obsidian. Flowing lava can yield cobblestone. The controller never uses a timer as evidence of conversion.
* A confirmed plug and inventory loss authorize breaking only that exact dirt or cobblestone cell. A changed source, missing bucket delta, missing coolant, failed conversion or unsafe work area stops advancement. A lost click times out without blind recasting. If interrupted, placed supports or a water source can remain. No general cleanup dig is authorized.

The Rust tests exercise rotated face geometry, permission changes, wetting evidence and inventory receipts. They do not simulate liquid ticks. The supplied lake trial is needed to measure flow, aiming and traversal under live physics. A supplied run does not count toward unaided credits.
