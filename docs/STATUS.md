# Status: wired vs verified (pin: MineAgent fleet revision 2026-12-15)

**Pin.** The fleet revision has bridge SHA-256 `ef0e9f4296d986a369d4a38588bd7550b93840ea9dbd46f924f2dff1ecab8ff8`. See `~/mincraft-bot/docs/FLEET-20261215.md` and `reference/fleet-20261215/` (local, not in git). The Horizon target is `7ec3f5b46c2cd06bff377e8080bffef3e7edff19` (nightly-2026-12-13); mixins `e59da909…`.

Legend:
- **sim**: covered by core unit or simulator tests (`cargo test` in `mod/mineagent/src/core`).
- **parity**: differential against the pinned Java/TS (`tools/parity/check.sh`, parent).
- **live-runner**: the parent's FleetLab runner (`tools/live`), which uses horizon-ctl, not the native mod.
- **native-live**: exercised in a real Horizon game through the native mod.
- **wired**: code path exists but is not run live.

| Feature | State |
|---|---|
| MCP discovery (`agent.tools`) | parity (1,345 comparisons), used by the brain and MCP |
| Managed area clear: net progress, two-level bands, replan, 30 s stall, verified completion | parity + sim + live-runner (tunnel, 12-cell clear, injected rollback, bedrock, cancel); native-live **not yet** (the native evidence feed is unverified) |
| Bounded builder recovery and air-loop guard | parity + sim; wired to reflex refills in the brain |
| Confirmed station ownership, privateFurnace | **not ported** (policy studied; no station or furnace controller in Rust yet) |
| A* navigation (walk, parkour, pillar, bridge, mine, swim, fall, partial segments) | sim + live-runner; native-live: goto from a canopy to the ground arrived |
| Mining (`baritone.mine`) | native-live: broke a log by hand; does not collect drops |
| Reflexes: lava, fire, suffocation, drowning (hold to full air), fall clutch | sim; native-live not yet |
| Combat: consent, self-defense, guard, continuous, shield/axe, crit, retreat, totem | sim + policy ports; native-live not yet |
| Goals, jobs, watches, verify, trace, batch | sim and unit tests; reads verified native-live through `agent.wait` |
| Trusted chat, direct commands, `/msg` replies | unit and brain tests; native-live: chat send and receive with the sender resolved; commands from a second player not yet |
| Inventory readiness and organize | unit tests; menu clicks native-live not yet |
| Aerial and elytra travel, cave pursuit, boat transitions | **not implemented** |
| Crafting, smelting, station jobs | **not implemented** (`unsupported_job`) |
| Multiple instances: per-instance socket and MCP `instance`/`account` | MCP routing tested with a fake socket and one live instance; two concurrent games not yet tried |
