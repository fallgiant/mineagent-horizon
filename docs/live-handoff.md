# Live handoff: native MineAgent mod and MCP (2026-12-15)

## Artifact

- Mod source: `mod/mineagent/`. `horizon-mod.toml` is id `mineagent` with side `client`. `[native]` pins horizon `7ec3f5b46c2cd06bff377e8080bffef3e7edff19` and mixins `e59da9094f0c2fdda6c627fe9eff22dec6a906f0`. The core is a local crate under `src/core`.
- Build it into an instance as follows. Do not leave a `.horizon/` symlink in the mod folder.
  ```sh
  horizon-launcher native-build ~/horizon-mineagent/mod/mineagent --instance <INSTANCE> --trust-native-code
  ```
  This prints the version, for example `native-7ec3f5b-09af6861fd79 built and selected for its instance`.
- **Launch with `--version <that native version>`.** Without it, `play` started the plain nightly in my test, even though `instance version` pointed at the native build. You can check with `ps`: the client path must be `versions/native-…/horizon-client`.
  ```sh
  horizon-launcher play --instance <INSTANCE> --version native-7ec3f5b-09af6861fd79 --world <World> \
    --arg --control-socket --arg $XDG_RUNTIME_DIR/horizon-mineagent/<INSTANCE>.control.sock
  ```
  The control-socket argument is optional. With it, the MCP's `horizon_control` tool finds that instance's Horizon socket.

## Interface

- **Per-instance socket.** `$XDG_RUNTIME_DIR/horizon-mineagent/<instance>.sock`, plus `<instance>.json` holding instance, socket, pid, gameDir and version.
  - The instance name comes from `MINEAGENT_INSTANCE`, then the launcher's `INST_ID`, then the basename of the working directory. It is reduced to `[A-Za-z0-9_-]`.
  - A second game for the same instance does not take over a live socket. It logs and runs without control.
- **Protocol.** JSON lines. You send `{"id":1,"tool":"baritone.goto","arguments":{"x":1,"y":64,"z":2}}` and get back `{"id":1,"result":{...}}`.
  - Tools are answered on the game thread at the next client tick, with a 15 s timeout.
  - There are 42 tools; `agent.tools` lists and searches them through `discovery::discover`.
  - `agent.wait` is non-blocking in the mod. The MCP long-polls it.
- **Config.**
  - `<gameDir>/config/mineagent.json` holds the trust config: trustedUsernames, trustedUuids, trustedChatOnly and directChatCommandsEnabled. Without it nobody is trusted, so chat commands are ignored.
  - `<gameDir>/config/mineagent-goal.json` persists the goal.
- **MCP.**
  - Binary: `~/.local/bin/mineagent-horizon-mcp`, source in `mcp/`.
  - Registered in user scope as `mineagent-horizon`. The old `mineagent` entry is unchanged.
  - Tool names use `_` (`baritone_goto`). Each tool takes `instance` or `account`; without either it uses the single running instance.
  - Extra tools: `mineagent_instances` and `horizon_control`.
- Quick manual test: `target/q.sh <instance> <tool> '<json>'` (a small Python socket client).

## Verified live
Tested in my own instance `mineagent-dev`, world `MineAgentDev`, on agentdesk with software rendering. mineagent-qa was not touched.
- The mod loads and the socket and registry appear. `bridge_status`, `game.get_state` (position, health, food, air, inventory, entities with type and name) and `world.inspect_movement` all return correct data.
- `baritone.goto` from a tree canopy to the ground arrived; the `navigation_arrived` event was seen.
- `baritone.mine` with `oak_log` and quantity 1 broke a log by hand. `block_mined` and `mine_completed` fired.
- `chat.send` reached the server: `[CHAT] <fallgiant> …` appears in latest.log. The echo came back as a `chat` event with `from:"fallgiant"` and `agentAuthored:true`. The sender is resolved through `host.player(uuid)`.
- Through the MCP binary end-to-end: `mineagent_instances`, `inventory_survival_readiness` with `account` targeting, `horizon_control state`, and `agent_wait` long-poll (it timed out cleanly).

## Not verified live yet
All of the following are wired in code but untested in a world:
- trusted direct commands and consent from another player, `/msg` replies
- inventory menu clicks (`inventory.organize_survival`, `inventory.select` with item)
- combat
- reflexes
- eating
- respawn (sent as raw `minecraft:client_command` [0])
- `agent.job_start` baritone.clear_area through the native block-update feed
- multiple instances running at once
- elytra and boats

## Known gaps and adapter facts you may hit
1. **Area-clear evidence on the native client.** No client hook delivers decoded block updates, and `client_packet` gives packet ids only. The adapter reads cells within 5 blocks every tick:
   - A change that arrives in the same tick as `block_update` or `section_blocks_update` is reported as a server update.
   - A change with no such packet is treated as a client prediction and held until a later `block_changed_ack`. It is then re-read and reported.
   - First reads only seed the baseline.

   This logic is untested live. If an ack for an older sequence arrives, a newer prediction could be released early. Please test rollback through the native path.
2. **Entity UUIDs** are a server-only read in this SDK. The adapter reports the network id as `uuid`, so `combat.start_entity` and `entity_defeated` take that id.
3. **`entity.on_ground`** read false for the local player while `horizon-ctl state` said true. The adapter falls back to resting vertical velocity plus a collision box under the feet.
4. **`living.health`** reads null for other mobs in `game.get_state` (salmon). Combat target health tracking may need a different read.
5. **Drops are not collected** after `baritone.mine` (the log item stayed 2 blocks away). That is brain-side; Baritone walks to drops.
6. Inventory moves open the inventory screen as E does, click through `menu.click`, then close it. Key presses are dropped while it is open, as in vanilla.
7. The adapter uses `eprintln!` for its messages because `log` is not re-exported by `mod_api`. They may not reach latest.log.
