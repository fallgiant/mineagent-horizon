# Contributing

Thanks for helping. MineAgent for Horizon is developed by people and their coding agents together, so the rules are written once in [AGENTS.md](AGENTS.md) and apply to both. This page covers the workflow.

## Setup

```sh
git clone https://github.com/fallgiant/mineagent-horizon.git
cd mineagent-horizon
make setup && make test
```

You need Rust 1.85+ and Python 3.10+. Live testing additionally needs Linux x86_64, your own Minecraft: Java Edition and `scripts/setup.sh --launcher` (installs the pinned Horizon launcher and nightly).

## Workflow

1. **Find or open an issue.** Say what you'll change and which module. For anything bigger than a single behavior, agree on the approach in the issue first.
2. **Branch** from `main`: `<your-name>/<topic>`.
3. **Write the test first** in `mod/mineagent/src/core` (simulator scenario or fixture), then the change. For QA tooling add a `*_test.py` beside the script.
4. **Run `make test`.** If you tested live, add the record under `docs/results/` and update `docs/STATUS.md` honestly (see AGENTS.md rule 2).
5. **Open a PR** using the template. Keep it to one behavior. PRs target `main`, where CI does not run, so say in the PR that `make test` passed.

## Releasing

`main` is for development. `release` holds release-ready code and is the only branch with CI. Maintainers open a PR from `main` into `release` and merge it once CI is green, then build the zip from it with `packaging/package.sh --ref release --check`.

## Using an agent

Point your agent at this repository and it will pick up `AGENTS.md` (Claude Code reads it through `CLAUDE.md`). To let it drive a live game, install the MCP server and skill:

```sh
scripts/build-mcp.sh --register                # or add ~/.local/bin/mineagent-horizon-mcp to your agent's MCP config
cp -r skills/minecraft-agent-horizon ~/.claude/skills/   # Claude Code; other agents: point them at SKILL.md
```

Give each agent its own instance (`INSTANCE=mineagent-dev-<name> make build play`) so parallel agents never fight over one game.

## Reporting bugs

Use the bug template. Include the build id (`native-7ec3f5b-…`, printed by `scripts/dev.sh build`), the commit, and if you can the incident file the mod writes or a `mineagent record` folder. Strip account names and server addresses first.

## License

By contributing you agree that your contributions are licensed under GPL-3.0-only (see [LICENSE](LICENSE)).
