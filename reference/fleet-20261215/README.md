# MineAgent fleet build for Horizon

The requested [Investigate and Improve Mine Agents](t3-thread://v2/2511a739-6337-475a-8fe2-36da50b00d2c/10c65f0a-81e5-41b5-bec3-bdcd0e4a0b6c) revision is the 15 December 2026 build. The bridge SHA-256 is `ef0e9f4296d986a369d4a38588bd7550b93840ea9dbd46f924f2dff1ecab8ff8`. All four Prism copies and the original build output matched. All 205 Java source files matched the companion source archive.

## Launch

Choose **Horizon – MineAgent 26.2 (5 clients)** in Applications or run `horizon-fleet`. For fewer clients, run `horizon-fleet 2`. Each profile can also be launched separately from the **MineAgent 26.2** group in Horizon Launcher. They run Java 25, Minecraft 26.2 and Fabric Loader 0.19.5. The launcher command checks the bridge digest before starting the clients. The five native Rust profiles still use `horizon-multi` and have their own mod system.

- Profile 1 uses the Combined settings, with a 4096 MiB Java heap limit. Profiles 2–5 use the helper settings with 2560 MiB each, 6 chunks and 20 FPS. Profile 5 uses Helper 3 as its template. GameMode is enabled. Windows start in windowed mode with shaders disabled to reduce load.
- Each bridge has a separate key and listens on loopback, ports 18761–18765. Use `horizon-fleet --status` to check live tool catalogs. For an MCP client use the executable `/home/fallgiant/.local/bin/horizon-fleet` and arguments `["--mcp", "3"]` for the third profile, replacing 3 with 1–5 as needed. Existing Prism MCP settings are unchanged.
- For simultaneous authenticated multiplayer use different signed-in accounts, for example `horizon-fleet 2 --accounts "Name1 Name2" --server HOST:PORT`. Without an account list the launcher uses its selected account. No worlds, prior goals, account files or worker journals were imported.
- The local [fleet report](docs/FLEET-20261215.md) describes the improvements. Run `sha256sum --check --quiet SHA256SUMS` from this directory to check the reference files. The native Rust port should use this reference for behavior and regression cases.

## Verification

All five windows opened together on the isolated desktop. Each live bridge returned 102 tools and its own MCP adapter reached the expected port. The checks exercised tool discovery and the private furnace schema at the title screen. No multiplayer session or gameplay job was started. All 42 adapter tests passed. As in Prism, the logs report missing Flite narrator support and two Controlify integrations failing to load for Zoomify and Reese’s Sodium Options.

[Startup and MCP checks](/home/fallgiant/.local/state/horizon-mineagent/verification.log) · [Adapter tests](/home/fallgiant/.local/state/horizon-mineagent/adapter-test.log)
