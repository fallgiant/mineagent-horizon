# Working on MineAgent for Horizon (instructions for coding agents)

Read this before changing anything. It applies to every agent (Claude Code, Codex, Cursor, Pi…) and to people.

## What this is

A native mod for Horizon (a Rust rewrite of Minecraft Java 26.3) that plays the game autonomously. The brain is `mod/mineagent/src/core` (`mineagent-core`, no dependencies, ~45 top-level modules). The rest of `mod/mineagent/src` is the adapter to Horizon's mod API. `mcp/` exposes the mod's per-instance socket as an MCP server. See README.md for the full map.

## Commands

| Goal | Command |
| --- | --- |
| Check prerequisites | `make setup` |
| All offline tests (what CI runs) | `make test` |
| Only core tests, filtered | `scripts/test.sh core -- <name filter>` |
| Python QA fixture tests | `scripts/test.sh python` |
| Build/install the MCP server | `scripts/build-mcp.sh [--install]` |
| Build the mod into a dev instance | `scripts/dev.sh build [INSTANCE]` |
| Run / stop that build | `scripts/dev.sh play [INSTANCE] [WORLD]`, `scripts/dev.sh stop [INSTANCE]` |
| Release zip | `packaging/package.sh --check` |

The adapter crate (`mod/mineagent/Cargo.toml`) only compiles through `horizon-launcher native-build`, which provides `.horizon/sdk`. Plain `cargo build` there fails by design. Use `scripts/dev.sh build`.

## Rules

1. **Tests first, offline first.** Behavior changes in the brain come with a test in the same module, normally a simulator scenario (`sim.rs`) or a fixture. Run `make test` before every commit; it takes about a minute. Do not commit with failing tests.
2. **Evidence is honest.** `docs/STATUS.md` separates "verified in a native game", "passes in the simulator" and "wired but unproven". Never upgrade a claim without a recorded trial. Raw trial records go in `docs/results/<topic>/*.jsonl`; reference them from STATUS.md with the build and commit they ran on. Failures get recorded too.
3. **Keep diffs focused.** One behavior per commit/PR. Don't reformat files you aren't changing (the tree is not `rustfmt`-clean, and mass reformatting causes conflicts for everyone else). Don't rename or move modules without an issue agreeing to it.
4. **Commit messages** are a single imperative sentence describing the behavior, e.g. `Recover bent canopy routes by walking supported cardinal segments`. No prefixes and no "fix stuff".
5. **Pins move together.** `pins.env`, `mod/mineagent/horizon-mod.toml` (`horizon = ...`) and the docs change in one PR, never piecemeal.
6. **No machine-specific paths** (`/home/<you>`, `/run/user/1000`) in tracked files. Use `$HOME`, `$XDG_RUNTIME_DIR` or `Path.home()`.
7. **No secrets, accounts or world saves in git.** Account names, server addresses and tokens stay local. `docs/results` records must not contain session IDs or private server coordinates.

## Live games (only when the task needs one)

- Use your **own** instance: `INSTANCE=mineagent-dev-<you>`. Never drive, rebuild or quit an instance someone else (or a running bot) is using. `scripts/dev.sh status` lists running games.
- Launch through `scripts/dev.sh play` or `mineagent play`; both put the game in its own `systemd-run --user --scope`. A game started directly from an agent's shell dies silently when the agent session is reaped.
- If you are an agent on a shared desktop, open the window on a headless display (for example `eval "$(agentdesk env)"` where that tool exists), not on the user's screen.
- The QA labs in `tools/qa/*_lab.py` refuse to touch anything but their named private QA instances and a private `FleetLab` world. Keep it that way. Wrap long runs in `tools/qa/bounded.py` (memory/pressure admission; see `docs/bounded-qa.md`). Several labs call `agentdesk env` in their docstring usage; on machines without it, export `WAYLAND_DISPLAY`/`DISPLAY` yourself.
- Code review or implementation requests do **not** authorize gameplay. Start games only when asked or when the task is a live test.
- The mod socket protocol is one JSON line per request: `{"id":1,"tool":"game.get_state","arguments":{}}` to `$XDG_RUNTIME_DIR/horizon-mineagent/<instance>.sock`. `tools/qa/mq.py` is a small client.

## Working alongside other people and agents

- Branch from `main`, named `<you>/<topic>`. Open a draft PR early so others see what you're touching. Rebase on `main` before asking for review.
- Claim work by commenting on (or opening) a GitHub issue. Check open PRs for the same module before starting.
- Big subsystems (`brain/`, `endgame/`, `combat/`, `path/`, `speedcast/`) have many small files on purpose. Add a new file for a new behavior rather than growing a shared one, so parallel work merges cleanly.
- `main` is the default development branch and has no CI, so run `make test` yourself before every merge. CI (`.github/workflows/ci.yml`) runs only on `release` and on PRs into it.
- `release` only receives tested work from `main`. Never develop on it or branch from it.

## Not available to outside contributors

`tools/parity/` compares against a private snapshot of the original Java bot (`reference/fleet-20261215`, only its manifest is tracked). `make parity` will fail without it; that is expected and not part of CI.
