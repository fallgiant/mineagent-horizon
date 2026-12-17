# Join a server, give it a goal, spectate it

## The server

Horizon plays **Minecraft Java Edition 26.3** only, so the server must run 26.3. Vanilla, Paper and similar servers work, and so does Horizon's own server. If you don't have one, host a local one:

```sh
mineagent server create --player BotAccountName --player YourName   # the first --player becomes operator
mineagent server start
mineagent server status
mineagent server cmd op YourName          # console commands
mineagent server console                  # live console (Ctrl-D detaches)
mineagent server stop
```

`create` makes a whitelisted survival world on Normal. Add `--open` to drop the whitelist and `--offline` to skip account checks. Players join `localhost` from this PC, or `<this PC's LAN IP>:25565` from others. Open port 25565 in your firewall for LAN players.

## 1. Join with the bot

```sh
mineagent play --server 192.168.1.50:25565          # bot 1, signed-in account
mineagent play --server my.server.net --account Bot2 -i mineagent-bot-2   # a second bot, second account
```

`play` returns once the bot is in the world.
- **Online-mode servers** check accounts. Each bot needs its own Microsoft account owning Java Edition (`horizon-launcher account sign-in` to add more).
- If the server has a whitelist, add the bot's name.
- For setup commands and some scenarios, make the bot an operator (`op BotName`).

## 2. Give it a goal

From this computer:

```sh
mineagent goal credits                 # or any preset / campaign / call (03-goals.md)
mineagent goal follow YourName
mineagent scenario zombie-defense      # "current" scenarios run on the server it joined (needs op)
```

From inside the game, as a trusted player (`mineagent trust add YourName`, then restart the bot):

```
!mineagent BotName agent.campaign_start goal=iron count=3
!mineagent BotName baritone.follow player=YourName
!mineagent BotName status
!mineagent BotName stop
```

## 3. Spectate

**A. Watch its window.** On the bot's computer:
1. Click into the game window once.
2. Press **F8** to show the debug overlay (06-debug-overlay.md).
3. Press **F5** to cycle between first-person and third-person views.

`mineagent watch` in a terminal next to it streams the decisions. The view changes don't affect the bot.

**B. Join as a spectator.** Join with your own client: Horizon, or official Minecraft 26.3. On an online server this needs a different account from the bot's. Then:

```
/gamemode spectator
/spectate BotName        # see through the bot's eyes; Shift to detach and fly around
/tp @s BotName           # or just fly near it
```

Both commands need operator rights. On a server from `mineagent server`, run `mineagent server cmd op YourName`.

On the same PC you can start a plain Horizon client with your second account:

```sh
horizon-launcher account sign-in          # once, for your own account
mineagent viewer --server localhost --account YourName
```

**C. Remote viewing.** To watch from another room, use any screen-sharing tool on the bot's desktop (VNC, Steam Remote Play, Discord), or join the server from your own PC as in B.

## End-to-end example

On the bot PC:

```sh
mineagent server create --player MyBotAccount --player Me --open
mineagent server start
mineagent server cmd op Me
mineagent server cmd op MyBotAccount
mineagent trust add Me
mineagent play --server localhost
mineagent goal credits --note "Beat the game on the test server"
mineagent watch
```

On your PC, join `<bot PC IP>` as `Me`, then:

```
/gamemode spectator
/spectate MyBotAccount
```

## Leaving

`mineagent quit` stops the bot and closes its game. Disconnecting from an MCP agent is opt-in: add `"allowDisconnect": true` to the instance's `config/mineagent.json` to let `connection_disconnect` work.
