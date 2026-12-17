# Install, update, uninstall

## First install

```sh
unzip mineagent-horizon-<date>-<commit>.zip
cd mineagent-horizon-<date>-<commit>
./install.sh --trust YourMinecraftName
```

The steps are listed below. Each one is skipped if it is already done, so you can re-run the script at any time.

1. **Checks** that this is x86_64 Linux and that `curl`, `tar`, `sha256sum` and `python3` are present.
2. **Horizon launcher** (pinned version, checksum-verified) into `~/.local/share/mineagent-horizon/`, linked as `~/.local/bin/horizon-launcher`.
   - The script turns off the launcher's automatic install and pruning of new Horizon builds. The mod is compiled against one exact Horizon build, and a newer build would not load it. `--no-pin` leaves those settings alone.
3. **Sign-in.** If no account is signed in, the launcher prints a code and a link. Open the link in any browser, enter the code and sign in with the Microsoft account that owns Minecraft: Java Edition.
4. **Horizon build** (`nightly-2026-12-13-7ec3f5b`, Minecraft 26.3).
   - The launcher downloads it, then "prepares" it.
   - Preparing copies the Minecraft 26.3 game files from a local Minecraft install, or downloads them from Mojang for your account.
5. **Bot instances.** One per bot: `mineagent-bot-1`, `mineagent-bot-2`, …
   - The MineAgent mod is compiled for each one. The first build downloads Horizon's mod SDK and a Rust toolchain into the launcher's folder, about 1–2 GB. Later builds take seconds.
   - Each instance gets `config/mineagent.json` (who may command it from chat). Pause-on-lost-focus is turned off, so the bot keeps playing when its window is in the background.
   - A plain `mineagent-viewer` instance is also created for you to spectate from.
6. **Tools** into `~/.local/bin`:
   - `mineagent`, the CLI.
   - `mineagent-horizon-mcp`, for AI agents. The prebuilt binary is used if it runs on this system; otherwise it is compiled from `source/mcp`.
7. **Config.** `~/.local/state/mineagent-horizon/config.json` records the instances and their build ids.

Options:

| Option | Effect |
|---|---|
| `--bots N` | Create (or grow to) N bot instances, 1–9 |
| `--trust NAME` | Let player NAME command the bots from chat (repeatable). Change later with `mineagent trust add NAME` |
| `--register-mcp` | Also run `claude mcp add` for Claude Code (skipped if it is already registered) |
| `--stop-running` | When updating, quit running bots instead of stopping with an error |
| `--allow-downgrade` | Install a package older than the installed one |
| `--keep-old-builds` | When updating, keep the previous mod builds |
| `--no-pin` | Don't touch the launcher's update settings |
| `--launcher-only` | Stop after the launcher and Horizon are ready |

If `~/.local/bin` is not on your `PATH`, add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` (or the equivalent for your shell).

## Updating to a newer package

Unzip the new package anywhere and run its `./install.sh` (the same options work, but none are needed). It detects the existing install and:

1. **Shows what changes.** It prints the installed and new package names and refuses to install an *older* package over a newer one unless you pass `--allow-downgrade`.
2. **Checks for running bots.** If any of your bots is running, it stops and names them. Quit them with `mineagent quit -i NAME`, or pass `--stop-running` to have the installer quit them.
3. **Keeps your instances.** The bots in your config keep their names, worlds, trust lists and settings. New settings that a newer mod knows about are added to `config/mineagent.json` without touching yours. `--bots N` grows or shrinks the list. Instances left out are only no longer managed, never deleted.
4. **Builds first, switches after.** The mod is rebuilt for every bot before anything is switched over. If a build fails, the previous install stays in use as it was.
5. **Swaps in the new tools.** The CLI, docs and scenarios are replaced, and the previous package is kept at `~/.local/share/mineagent-horizon/package.prev`. The MCP server binary is replaced in place, so restart AI-agent sessions (Claude Code etc.) to load it. The old config is kept as `config.json.prev`.
6. **Cleans up.** Mod builds the old install used (about 1 GB each) are removed once nothing uses them, unless you pass `--keep-old-builds`. If the new package pins a different Horizon build, the old one is kept and the command to remove it is printed.
7. **Lists what's new**: the commits added since the installed package.

To roll back, run `~/.local/share/mineagent-horizon/package.prev/install.sh --allow-downgrade`.

## More bots

```sh
./install.sh --bots 3     # run from the package folder, or ~/.local/share/mineagent-horizon/package
```

Several bots in single-player worlds work with one account. Several bots on **one online server** need one Microsoft account each, because an account can only be online once per server. Sign in more accounts with `horizon-launcher account sign-in`, then start each bot with `--account NAME`.

## Where things live

| Path | What |
|---|---|
| `~/.local/share/horizon-launcher/` | The launcher's data: Horizon builds, Rust, the mod SDK, accounts |
| `~/.local/share/horizon/instances/mineagent-bot-N/` | A bot's game folder: `saves/`, `options.txt`, `config/mineagent.json`, `logs/` |
| `~/.local/share/mineagent-horizon/package/` | The installed copy of this package (CLI, docs, scenarios, source) |
| `~/.local/state/mineagent-horizon/` | CLI config and launch logs (`logs/<instance>.log`) |
| `$XDG_RUNTIME_DIR/horizon-mineagent/` | The running bots' sockets (private to your user) |

## Uninstall

```sh
horizon-launcher instance delete mineagent-bot-1     # repeat per bot; deletes its worlds too
horizon-launcher instance delete mineagent-viewer
rm -rf ~/.local/share/mineagent-horizon ~/.local/state/mineagent-horizon
rm -f ~/.local/bin/mineagent ~/.local/bin/mineagent-horizon-mcp
# Everything Horizon (launcher, builds, accounts):
rm -rf ~/.local/share/horizon-launcher ~/.local/share/horizon ~/.local/bin/horizon-launcher
```
