# Private Horizon PvP benchmark

Run from the repository root on this Linux host with Python 3.11 or newer.
The offline steps inspect local files and create a private configuration template.
They never start Java or Horizon.

```sh
python3 -B tools/qa/duel_test.py
python3 -B tools/qa/duel.py prepare
```

## Prerequisites for a live run

* The harness uses the installed nightly-2026-12-13-7ec3f5b resources and
  SHA-256-pinned vanilla 26.3 server bundle from Horizon's local cache.
  It selects Java 25 explicitly because the system default here is Java 21.
  The same nightly includes horizon-server. Vanilla gives the referee
  independent damage and kill statistics. Existing 26.2 worlds are unrelated.
* The operator must personally review the [Minecraft EULA](https://aka.ms/MinecraftEULA).
  Only if the operator agrees, they must create
  `~/.local/state/horizon-duels/eula.txt` containing the single line
  `eula=true`. The harness checks that file and links it into each fresh
  server directory. It never writes acceptance or copies another world's decision.
* Reserve 127.0.0.1 port 29563. Use a trusted machine. Offline-mode names
  can be impersonated by other local processes. The server allows two names,
  uses a whitelist of offline UUIDs, disables query, RCON and management,
  and has no operators. The script checks the JVM's listening sockets through
  Linux procfs before launching any clients. There is no LAN or remote mode.
* Select two installed native MineAgent builds with remote player names,
  UUIDs and equipment reporting. Use the same build twice for a symmetry
  check. The example is a locally installed build ID. Its live compatibility
  has not been verified. Replace it with freshly built IDs as needed.

## Run with gameplay authorization

```sh
A=native-7ec3f5b-3df4cd98e72d
B=$A
python3 -B tools/qa/duel.py run "$A" "$B" --pairs 1 --seconds 45
```

A is DuelQA_A and B is DuelQA_B. Each uses the real headless Horizon
client binary, a fresh game directory and home, a private socket namespace
with distinct socket names, and an explicit offline name. Neither inherits
a launcher session. No production instance, account switch or GUI is needed.
Use Ctrl-C for early shutdown. The harness stops its own processes on exit.

One pair runs four bouts. Both players wear full iron armor and start ten
blocks apart facing each other. The sword kit gives each a diamond sword.
The auto kit adds a diamond axe and offhand shield. Each kit runs twice
with west and east swapped. For a comparison, use several pairs and repeat
with the build arguments reversed to expose identity or scheduling bias.

The server prepares a bounded stone arena and resets kits, health, hunger,
effects, positions and scores between bouts. Natural regeneration and mob
spawning are disabled. Both clients must report survival state, the expected
opponent and matching gear. Two synchronized threads issue normal legit
combat orders against each other. Both controllers may move, defend and
attack independently. During combat the runner only samples client state.
It stops both controllers before reading the server scores. No mid-bout
teleports, healing, inventory edits or forced hits occur.

## Read the results

The printed run directory under `~/.local/state/horizon-duels` retains
`config.json`, `console.log`, both client logs, the world and `results.jsonl`.
Every completed line records the kit, pair index, side, elapsed wall time,
order dispatch skew, attacks attempted, maximum sampled displacement in
blocks, minimum sampled health, and server death, kill and damage counters.
Damage is vanilla damage_dealt divided by ten, in HP. Sampling can miss
intermediate health and displacement includes knockback. Dispatch skew
measures host calls, not server tick alignment.

Only a server kill matched to the other player's death counts as a win.
Double KOs and timeouts stay separate. Missing scores, a changed roster
or unattributed deaths abort the run. Inspect zero attacks or movement
and high start skew before interpreting win rates. Keep incomplete runs
separate. Live startup, control compatibility, respawn and score parsing
still need verification on the first authorized run.
