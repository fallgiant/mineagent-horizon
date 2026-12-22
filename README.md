# MineAgent for Horizon

An autonomous Minecraft agent that runs **inside** [Horizon](https://github.com/horizon-rust/horizon), a from-scratch Rust rewrite of Minecraft Java Edition 26.3. It navigates, mines, crafts, fights, survives and works toward beating the game (the long-term target is unassisted fresh-world runs to the credits), and it can be driven by people in chat or by AI agents over MCP.

It is a port of MineAgent, a Java/Fabric bot (Baritone + Meteor), to a native Horizon mod. It has three parts:

- `mod/mineagent/`: the native Horizon client mod. Its pure-Rust brain is in `src/core` (`mineagent-core`): navigation, reflexes, combat, goals, jobs, campaigns, chat and area clearing. The core has no dependencies and is tested with a built-in movement simulator.
- `mcp/`: `mineagent-horizon-mcp`, a stdio MCP server that routes MineAgent tools to a chosen game instance.
- `skills/minecraft-agent-horizon/`: the agent skill for Claude Code and similar agents.

**Status.** Experimental and under active development. [docs/STATUS.md](docs/STATUS.md) is the honest scoreboard of what is verified in real games, what only passes in the simulator and what is still wired but unproven. Read it before claiming anything works.

## Quick start for contributors

```sh
git clone https://github.com/fallgiant/mineagent-horizon.git && cd mineagent-horizon
make setup      # checks Rust >= 1.85 and Python >= 3.10 (changes nothing)
make test       # ~2,200 core tests, MCP tests and ~1,150 Python QA tests, all offline
```

That is enough for most work on the brain: write a failing simulator test in `mod/mineagent/src/core`, make it pass. To try a change in a real game (Linux x86_64, your own copy of Minecraft: Java Edition):

```sh
scripts/setup.sh --all   # installs the pinned horizon-launcher + Horizon nightly, builds and installs the MCP server
make build               # native-build this checkout into the "mineagent-dev" instance (INSTANCE=... to change)
make play                # start it in world "DevWorld" and wait for the MineAgent socket
make stop
```

Agents working in this repo should read [AGENTS.md](AGENTS.md) first. People should read [CONTRIBUTING.md](CONTRIBUTING.md).

### Repository map

| Path | What it is |
| --- | --- |
| `mod/mineagent/src/core/` | `mineagent-core`: the brain. Most changes land here. |
| `mod/mineagent/src/*.rs`, `src/mixins/` | Adapter between the core and Horizon's mod API (needs the Horizon SDK to compile) |
| `mcp/` | The MCP server |
| `skills/` | Agent skill |
| `tools/qa/` | Live QA labs (`*_lab.py`) and their offline fixture tests (`*_test.py`) |
| `tools/parity/` | Parity checks against the original Java bot (maintainer-only: needs a private reference snapshot) |
| `tools/horizon-multi` | Open one to five MineAgent profiles at once |
| `packaging/` | Builds the self-contained end-user zip (`install.sh`, the `mineagent` CLI, scenarios, user docs) |
| `scripts/` | Developer entry points behind the `Makefile` |
| `docs/` | Design notes, research and the evidence trail; `docs/results/` holds raw trial records |
| `pins.env` | Pinned launcher and Horizon versions, shared by every script |

### Pins

The mod is compiled against one exact Horizon commit (`mod/mineagent/horizon-mod.toml`, currently `7ec3f5b`, nightly `nightly-2026-12-13-7ec3f5b`) with launcher `0.2.110`. Both live in `pins.env`. Moving to a newer Horizon is a deliberate, single PR; see `packaging/PACKAGING.md`.

### Docs

[STATUS](docs/STATUS.md) (evidence by feature) · [system roadmap](docs/system-roadmap.md) · [design decisions](docs/DECISION.md) · [live-test handoff notes](docs/live-handoff.md) · [bounded QA](docs/bounded-qa.md) · [duel setup](docs/duel.md) · [speedrun strategies](docs/speedrun-strategies.md) · [gameplay research](docs/gameplay-research.md) · end-user guides in [packaging/payload/docs](packaging/payload/docs/)

## Build

The scripts above wrap these commands. Requirements: `horizon-launcher` with an installed Horizon nightly at `7ec3f5b`. The launcher provides its own Rust for the mod; the core and MCP server build with any Rust >= 1.85.

```sh
# Core tests (simulator, policies)
cargo test --manifest-path mod/mineagent/src/core/Cargo.toml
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

Register the MCP server with your agent (or run `scripts/build-mcp.sh --register` for Claude Code):

```sh
claude mcp add -s user mineagent-horizon -- ~/.local/bin/mineagent-horizon-mcp
```

- Tools: `baritone_goto`, `agent_wait`, `combat_engage` and so on. Each takes `instance` or `account`.
- `mineagent_instances` lists the running games.
- `horizon_control` sends a raw `horizon-ctl` command to the same instance.

To talk to the mod directly, send one JSON line per request to the socket: `{"id":1,"tool":"game.get_state","arguments":{}}`.

## License

GPL-3.0-only, the same license as the original MineAgent bridge. See [LICENSE](LICENSE). Horizon itself is LGPL-3.0 and is not included here. Minecraft is a trademark of Mojang; you need your own copy of Minecraft: Java Edition to play.
