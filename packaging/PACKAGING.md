# Repackaging MineAgent for Horizon

This folder (`packaging/` in the port repo) builds the self-contained zip that goes to another computer.

```
package.sh        builds dist/mineagent-horizon-<date>-<sha>.zip from the port's git repo
payload/          everything shipped besides the sources: install.sh, the `mineagent` CLI,
                  README.md, docs/, scenarios/
dist/             built zips (+ .sha256, latest.zip symlink)
.build/           cargo caches for the MCP build and --check tests (safe to delete)
```

## Make a new package

```sh
./package.sh --check            # this repo @ HEAD, run the core tests first
./package.sh --ref <branch|sha> # a different commit
./package.sh --source /path/to/horizon-mineagent --ref HEAD
```

Only committed work is packaged (`git archive`). Uncommitted WIP in the source tree is never included, and the script says so when it sees some. The zip holds:
- `source/`: `mod/`, `mcp/`, `skills/` and `docs/` of that commit (without `docs/results`). The port's README is `source/PORT-README.md`.
- `bin/mineagent-horizon-mcp`: built here for Linux x86_64. It needs glibc 2.39 or newer; `install.sh` rebuilds it from source when it can't run.
- `payload/` copied to the top level.
- `VERSION.env` (pins and commit) and `CHANGES.txt` (last 40 commits).

## Moving to a newer Horizon

The mod is compiled against one exact Horizon build. The pin lives in `mod/mineagent/horizon-mod.toml` (`horizon = "<commit>"`) in the port repo. When the port moves:
1. Update `HORIZON_VERSION` in `pins.env` (repo root) to the matching nightly tag. `package.sh` refuses to build when the two disagree.
2. Bump `LAUNCHER_VERSION`, `LAUNCHER_URL` and `LAUNCHER_SHA256` in `pins.env` if that Horizon needs a newer launcher. Get the checksum with `curl -fsSL <url> | sha256sum`.
3. Run `./package.sh --check`.

## Testing a package before sending it

1. Unzip it somewhere and run `bash install.sh --launcher-only` with `HOME` pointed at an empty folder. This checks the download, the checksum and the sign-in prompt without touching your real setup.
2. To test the CLI against a game you already run, launch with the headless desktop's environment (`eval "$(agentdesk env)"`) so the window never lands on the real screen. Then run `mineagent status`, `goal … --dry-run`, `scenario --list` and one short `scenario … --here`.

## Updates over an existing install

`payload/install.sh` is also the updater: run on a computer that already has a package, it keeps the configured instances, refuses to run while those bots are running (`--stop-running` quits them), builds every bot before switching anything, then swaps the CLI and MCP binary atomically, keeps `package.prev` and `config.json.prev` for rollback, and removes the superseded ~1 GB mod builds. Downgrades are refused unless `--allow-downgrade` is passed; this compares `PORT_DATE` (commit time) in `VERSION.env`, which packages before Dec 18 2026 lack, so they always count as older. See `payload/docs/01-install.md`, "Updating to a newer package". When you change install.sh, test both a fresh install and an update over the previous zip in a throwaway `HOME`.

## Editing the docs and scripts

- Change files in `payload/` and repackage. Nothing in `payload/` is generated.
- Scenarios are JSON (`payload/scenarios/*.json`): `world` is `new` or `current`, `setup` holds game commands run as the bot, plus `wait`, `objective`, and `goal` (`{tool, arguments}`). See `payload/docs/04-scenarios.md`.
- `payload/README.md` → "Status, honestly" must stay true to the latest evidence in the port's `docs/` (for example `docs/end-arena.md`).
