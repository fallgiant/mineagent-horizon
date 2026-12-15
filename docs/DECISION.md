# Native mod, not a fork

**Decision.** MineAgent on Horizon is a native client mod (`mod/mineagent`) built with `horizon-launcher native-build` against the pinned Horizon `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`. A separate stdio MCP server (`mcp/`) sits beside it. Horizon itself is not forked.

**Why.**
- **Reads.** The mod API's client host already exposes everything the brain reads:
  - the local player: position, velocity, rotation, health, food, air, fluids and inventory
  - the client's level: block states and entities in a box
  - chat (`client_chat_received`)
  - packet ids (`client_packet`)
  - screens and menus
- **Inputs.** It also exposes every input MineAgent uses, and all of them are vanilla:
  - key mappings (`set_mapping_down`, `click_mapping`)
  - `set_local_rotation`
  - `select_hotbar_slot`
  - inventory-menu clicks
  - `send_chat`
  - raw serverbound packets (used only for the respawn client command)

  The server sees an ordinary client.
- **Upgrades.** A fork would mean carrying patches on a fast-moving nightly and rebuilding a ~260 MB game for every update. A native mod compiles in about a minute against the prebuilt SDK, and the launcher rechecks it on updates.
- **Control commands.** The one thing a mod cannot do is add commands to Horizon's own control socket or `horizon-ctl`. The mod therefore opens its own per-instance Unix socket. The MCP server proxies both that socket and the raw Horizon control socket (`horizon_control`), so nothing needs the fork.
- **Pure core.** The brain (`mod/mineagent/src/core`, `mineagent-core`) is pure Rust with no dependencies. The same code runs in the mod, in the simulator tests and in the parent's live runner (`tools/live`).

**Not ported, by design.** These are Meteor and packet exploits, and only vanilla inputs are used:
- timer
- packet melee and reach extension
- rocket-free ElytraFly
- boat-fly and CaveBoatTransit noclip boat moves

Aerial travel would be vanilla elytra with rockets, and cave pursuit mines through. Neither is implemented yet; see STATUS.md.

**Costs found on the native route.** These are listed in `docs/live-handoff.md`:
- no decoded client block updates, so area-clear evidence is derived from packet ids and acks
- entity UUIDs are a server-only read
- `entity.on_ground` reads false for the local player
- `play` needs `--version native-…`
