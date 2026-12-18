# Running bots

Everything goes through the `mineagent` command. `mineagent help` lists the commands and `mineagent <command> --help` shows the options for one.

## Start and stop

```sh
mineagent play                         # bot 1 at the title screen
mineagent play --new-world             # bot 1 in a fresh survival world (unique name)
mineagent play --world MyWorld         # open (or create) a named single-player world
mineagent play --world Test --creative # a new creative world
mineagent play --server play.example.net:25565   # join a server (see 05-server-and-spectate.md)
mineagent play -i mineagent-bot-2 --new-world     # another bot
mineagent play --new-world --seed 12345 # a known seed (new worlds are random otherwise)
mineagent play --new-world --speed 2x  # fast-forwarded (see 09-speed-and-incidents.md)

mineagent instances                    # which bots exist and which are running
mineagent quit                         # stop its work and close the game
```

`play` waits until the bot is in the world, then returns. The game runs on its own: closing the terminal doesn't close it. The launch log is in `~/.local/state/mineagent-horizon/logs/<instance>.log`.

A game window started this way **ignores your keyboard and mouse until you click inside it once**. This is a Horizon safety feature for agent-driven windows. After that click you can use it normally: press F8 for the overlay, Esc for the menu.

While the bot has work, it holds keys and turns the camera. If you move or click at the same time you will fight it. Run `mineagent stop` first if you want to play yourself.

## Is it doing anything?

```sh
mineagent status        # one screen: vitals, campaign phase, goal, navigation, combat
mineagent watch         # live event stream plus a status block every 15 s (Ctrl-C to leave)
mineagent trace         # the last 30 controller decisions, newest last
mineagent overlay on    # the same information drawn in the game (also F8)
```

## Talking to the bot

```sh
mineagent goal …        # give it work (03-goals.md)
mineagent stop          # stop everything: navigation, combat, campaigns, jobs
mineagent say hello     # chat as the bot
mineagent cmd time set day      # run a game command as the bot (needs cheats or operator rights)
mineagent call TOOL k=v …       # any MineAgent tool directly (03-goals.md)
```

## Several bots at once

Each bot is its own instance with its own worlds, trust list, goals and sockets. Start them with `-i`:

```sh
mineagent play -i mineagent-bot-1 --new-world
mineagent play -i mineagent-bot-2 --new-world
mineagent goal iron -i mineagent-bot-1
mineagent goal wood-and-tools -i mineagent-bot-2   # or a scenario
```

Or start several in one go, each in its own new world with its own random seed:

```sh
mineagent play --count 3 --offscreen   # --offscreen: no window; hidden or covered windows stop ticking
```

With more than one game running, every command needs `-i`. Expect about 3–4 GB of RAM per running game.

## Under the hood

`mineagent play` runs:

```sh
horizon-launcher play --instance mineagent-bot-1 --version <native build id> \
  --arg --control-socket --arg $XDG_RUNTIME_DIR/horizon-mineagent/mineagent-bot-1.control.sock [--world W | --server S]
```

- The native build id is in `~/.local/state/mineagent-horizon/config.json`.
- The mod opens `$XDG_RUNTIME_DIR/horizon-mineagent/mineagent-bot-1.sock`. That socket takes one JSON request per line, for example `{"id":1,"tool":"game.get_state","arguments":{}}`, and replies `{"id":1,"result":{…}}`. Any language can drive the bot through it.
- `<instance>.control.sock` is Horizon's own control socket. `horizon-ctl --socket … help` lists its commands; `mineagent cmd` uses it.
