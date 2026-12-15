# Supplied End encounter

This is a destructive diagnostic in the existing private FleetLab world on mineagent-lab-3. It starts on the genuine End arrival platform. **It cannot demonstrate a fresh-world completion, independent repeated victories, or a solo survival speedrun.** The End persists between attempts. Terrain, broken crystals, boss health and uncollected drops from earlier deaths carry over. The player gets a fresh kit at each launch. Never use it on a personal world.

To run against the already open, idle singleplayer lab, use its current native bridge epoch.

```sh
cd tools/qa
export MQ_INSTANCE=mineagent-lab-3
epoch=$(python3 -B -c 'import mq; print(mq.call("mineagent.bridge_status")["epoch"])')
python3 -B end_arena.py --epoch "$epoch" --seconds 600 > /tmp/end-attempt.jsonl
```

The runner checks the exact instance, world, solo local server, survival mode and bridge epoch. Setup switches to Normal with mob spawning enabled, clears the test inventory and effects, restores health and hunger, gives unenchanted diamond armor, sword and pickaxe, shield, bow, 192 arrows, 192 cobblestone, one water bucket and 48 cooked beef. It uses a temporary Overworld End portal, removes that block and checks for an obsidian platform, full health, full food and no active effects before a single credits campaign. Death ends the attempt. During scoring the runner only observes the game. It rejects external inputs, event gaps and screen or session changes inconsistent with a solo survival attempt. Cleanup cancels the campaign, returns the player to the Overworld and restores difficulty and mob spawning. It does not reset the End, the player's inventory or world history.

[Attempt summaries](results/end-arena.jsonl) record observed changes in boss HP as pairs of elapsed seconds and HP. Missing telemetry is unknown. A cleared cap requires a tracked crystal and fire above bedrock followed by the loss of both crystal and fire over that same loaded base. Disappearance alone can mean the crystal moved outside the client's tracking distance. Only a real win screen combined with an audited win event and the campaign's confirmed End exit counts as a supplied completion. A timeout, a witnessed boss death or a visible exit alone fails.

## Evidence and limitations

Two initial setup checks found that this build places player feet at Y=49 and that zero is invalid for maxRespawns. Both checks restored the lab without running a campaign. The numbered records start at attempt 2, the first accepted campaign.

- Attempts 2 and 3 exercised the buried platform, tower approach, bow and direct combat. The ordinary entity list omitted dragon health. Neither attempt reached credits.
- Attempts 4 through 6 used the dedicated fight telemetry. The continuous input and world-event audit started in attempt 5. The first successful ground shot through the lower corner of a cage was observed on attempt 6. The cleared-cap check was added after that attempt.
- Attempt 7 independently confirmed two caps clearing, including the tallest spike and the other cage. Death followed later. Attempts 8 and 9 refined targeting on overlapping dragon hitboxes. Peak arrow counts above 192 reflect pickups, including gear dropped on earlier deaths. Peak counts cannot detect every pickup.
- Attempt 10 survived a full ten minutes and recovered from 1.8 HP. It reduced the already damaged dragon from 174.5 to 134.75 HP. It timed out with 20 HP. The recorded trials share a persistent boss, so these health changes must not be attributed to a single uninterrupted battle.
- Attempt 11 tested brief approaches from the side of a stationary dragon. It survived six minutes, reached a low of 7.6 HP and reduced the boss from 134.75 to 96 HP before timing out. This motivated keeping more distance when ammunition is plentiful. Attempt 12 adds explicit recording of inventory gains and both ends of the scored input sequence.
