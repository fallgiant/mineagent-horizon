# MineAgent for Horizon

This is a port of MineAgent, the owner's Minecraft agent, to Horizon, a Rust rewrite of Minecraft Java 26.3. It has three parts:

- `mod/mineagent/`: the native Horizon client mod. Its pure-Rust brain is in `src/core` (`mineagent-core`): navigation, reflexes, combat, goals, jobs, chat and area clearing.
- `mcp/`: `mineagent-horizon-mcp`, a stdio MCP server that routes MineAgent tools to a chosen game instance.
- `skills/minecraft-agent-horizon/`: the agent skill.

See [current verification and campaign examples](docs/STATUS.md), [duel setup](docs/duel.md) and [design decisions](docs/DECISION.md).

On the installed machine run `horizon-multi 5` to open the native profiles or `horizon-multi --status` to list them.

## Build

Requirements: `horizon-launcher` with an installed Horizon nightly at `7ec3f5b`. The launcher provides its own Rust.

```sh
# Core tests (simulator, policies)
cargo test --manifest-path mod/mineagent/src/core/Cargo.toml
# Parity checks against the pinned fleet revision (needs the local reference snapshot)
tools/parity/check.sh
# MCP server
cargo build --release --manifest-path mcp/Cargo.toml
install -m755 target/release/mineagent-horizon-mcp ~/.local/bin/   # or CARGO_TARGET_DIR's release dir
```

## Install into an instance

```sh
horizon-launcher instance create "MineAgent Dev"            # or use an existing Horizon instance
horizon-launcher native-build mod/mineagent --instance mineagent-dev --trust-native-code
# → "native-7ec3f5b-<key> built and selected for its instance"
```

The mod runs with your rights, like any native mod.

## Play

Pass the native version explicitly; without it, `play` may start the plain nightly.

```sh
horizon-launcher play --instance mineagent-dev --version native-7ec3f5b-<key> --world MyWorld \
  --arg --control-socket --arg "$XDG_RUNTIME_DIR/horizon-mineagent/mineagent-dev.control.sock"
```

For several games, use one instance each. Add `--account NAME` to play each as a different signed-in account. Each game opens `$XDG_RUNTIME_DIR/horizon-mineagent/<instance>.sock`.

**Trust.** Create `<instance game dir>/config/mineagent.json`:

```json
{"trustedUsernames":["YourName"],"trustedUuids":[],"trustedChatOnly":true,"directChatCommandsEnabled":true}
```

Trusted players can then use `!mineagent <bot> baritone.goto x=1 y=64 z=2`, `!mineagent <bot> status` and `stop`, and grant combat consent with `!mineagent allow-combat <bot>`.

### Watch the plan

MineAgent enables Horizon’s saved **Fullbright** video option once when joining a local world. You can turn it off in Video settings during play. Launch with `MINEAGENT_FULLBRIGHT=0` to leave your saved preference alone. Server restrictions still apply.

Press **F8** or type `/mineagent-overlay` to toggle the in-game display. The key can be rebound under Options → Controls → MineAgent. A single activity label sits in the top right. The lines use world depth, so solid walls hide the route behind them.

| Mark | Meaning |
| --- | --- |
| Cyan line and arrows | Planned direction for up to 36 moves |
| Small square | Next foot position |
| Green square and post | Destination with a known height |
| Amber box | Block selected for mining or placement |
| Red rings | Current combat target |

From a controller, call `mineagent.debug_overlay` with `{"enabled":true}` or `{"enabled":false}`. The adapter section of `mineagent.bridge_status` reports microsecond timings for the latest snapshot, brain update and total mod tick, plus peak values. These timings exclude rendering and the rest of the game.

## Use from an agent

The MCP server is registered in user scope as `mineagent-horizon`, alongside the Java `mineagent` server:

```sh
claude mcp add -s user mineagent-horizon -- ~/.local/bin/mineagent-horizon-mcp
```

- Tools: `baritone_goto`, `agent_wait`, `combat_engage` and so on. Each takes `instance` or `account`.
- `mineagent_instances` lists the running games.
- `horizon_control` sends a raw `horizon-ctl` command to the same instance.

To talk to the mod directly, send one JSON line per request to the socket: `{"id":1,"tool":"game.get_state","arguments":{}}`.
