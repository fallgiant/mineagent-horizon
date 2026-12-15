# Checking the December 15 MineAgent port

Run `tools/parity/check.sh` from the checkout with Rust 2024, Node and JDK 25 available. The runner uses the installed JDK at `/usr/lib/jvm/java-25-openjdk` by default. Set `JAVA25_HOME` to override it. It verifies the local reference snapshot in `reference/fleet-20261215`, compiles into a temporary directory and runs offline without launching Minecraft. The archived source and binaries stay local and are excluded from Git.

- The discovery test sends identical queries to the Rust implementation and the original MCP adapter. It compares complete JSON responses across the 102-tool reference catalog, a filtered catalog and an empty catalog. The native server must supply its actual enabled tools.
- The Java fixture runs the pinned bridge classes directly, using a fixed random seed. The Rust runner replays changes to excavation bounds and verifies actions, working ranges and retry counts. It also compares refill-loop warnings, confirmed breaks, detour timing and late block updates. Each failed comparison reports its trace line.
- To run the integrated core tests, use `cargo test --offline --release --manifest-path mod/mineagent/src/core/Cargo.toml --lib`. This includes movement simulation with denied breaks, denied pillar placements and corrections after predicted air.

## Integration

Call `fleet_policy::ExcavationPlan::scan` after a complete scan of the loaded cuboid, with an ordered set of outstanding indices in Y/Z/X order and a monotonic millisecond clock. Each worker needs its own policy state. Feed server block updates to `ClearanceEvidence::observe` and merge pending cells after each pass. The navigator's observed block counts are diagnostic and cannot establish server confirmation or station ownership. Call `BuilderRecovery::water_loop` once per completed refill. Pause only the task that is looping and leave air rescue active.

These checks cover policy and simulated movement. They do not establish live event delivery, station ownership, or successful excavation in Horizon.
