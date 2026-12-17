# First landing timing in Horizon

**A supplied trial reached credits with a verified pre-perch kill.** V158 lacks a post-shutdown save audit. The supplied End fixtures measure fight behavior only and are excluded from fresh-world results.

## What the server does

Source references below use Horizon revision `7ec3f5b46c2cd06bff377e8080bffef3e7edff19`, relative to `crates/horizon-client/src/game/`.

- `mobs/dragon.rs` lines 378–391, 2305–2307 and 2521–2675. A completed holding path rolls for landing with probability 1/(live crystals + 3). Phase 2 chooses an approach on the far side from the player near the egg. Phase 3 targets the motion-blocking podium height and switches to scanning inside one block. Each attempt needs a fresh track of the actual descent.
- `blocks/respawn_anchor.rs` lines 340–396 and `mobs/dragon.rs` lines 939–1088 and 1136–1169. The blast starts at the bed head center. For a part within ten blocks, let `p = (1 − distance / 10) × exposure`. Head and neck each receive a candidate damage value of `1 + 35 × p × (1 + p)`. Other parts receive one quarter plus at most one. The dragon shares a damage cooldown across parts. Within the protected interval only an increase over the previous hit counts. Adding head and neck damage would double-count the blast.
- `mobs/dragon.rs` lines 1047–1088, 2935 and 2984–2986. An airborne lethal hit starts dying flight at 1 HP. A zero cycle needs that transition or death before phases 5–7. More than 50 cumulative sitting damage requests takeoff, so an ordinary first-perch finish needs substantial prior damage. The threshold-crossing hit can still kill. A linked crystal can restore one HP every ten ticks.
- Scanning turns toward a nearby player and can transition to attacking after 25 ticks. After 40 attacking ticks the dragon enters flaming. At flaming tick 10 a radius-five cloud forms 2.5 blocks beyond the head horizontally, projected down to terrain (`mobs/dragon.rs` lines 2710–2820). Escapes should use observed cloud geometry. A phase change alone cannot prove the player is inside it.

## What was observed

Run `python3 -B tools/qa/cycle_review.py TRIAL.jsonl --samples` on the completed supplied trace. Witness ticks and native part requests are asynchronous. Both trials had 2–5 tick observation brackets with a median of 3. Keep phase-straddling requests out of click attribution.

| Trial | First landing tick | First perch tick | Evidence |
|---|---:|---:|---|
| 8, diamond, rim | 4726 | 4923 | First bed visible at 4879, absent at 4908 with 39.19 HP lost by the dragon. Second visible at 4923, absent at 4936 with 41.79 HP lost. Player lost 5.25 HP per use, then died. |
| 9, iron, pillar | 1546 | 1760 | First bed visible at 1695, absent at 1713. Boss HP stayed at 200 until the next observation at 1715 showed 175.24. Player lost 1.37 HP. Water recovery disrupted the second setup. |

## Is there enough time?

Trial 8 had 197 ticks from landing start to first perch, but the closest phase-2 sample was still 23 blocks from the twelve nominal bed heads. The first recorded phase-3 request within ten blocks of any of those heads was at 4842. Within six blocks it was 4875, leaving 48 ticks for a maximum of five uses at the controller's 11-tick spacing. Six uses require at least 55 ticks. Five hits would need to average over 40 damage with healing.

An optimistic replay illustrates the constraint. At each phase-3 request whose read finished before 4923, take the closer part of a valid head/neck pair, assume full exposure and use the formula above. Maximize summed damage at request ticks at least 11 apart, using at most six beds. For the four cardinal heads at radius four and eight corner heads at offsets (±2, ±3) or (±3, ±2), all at the observed bed layer, allowing instantaneous site changes gives **121.0** damage inside 4.2 blocks, **152.8** inside six and **181.9** inside ten. These are sampled geometry estimates. They ignore healing, placement time, blocked sites and missed observations, and changing a blast changes subsequent flight. They cannot rule out a better unsampled pass.

The strongest experiment is a higher bed with its foot on the pillar cap and head projecting outward. The same replay at one fixed head one block east of center, three blocks above trial 8's bed layer, gave **236.0** nominal damage across requests 4853, 4864, 4875, 4886, 4902 and 4915 inside six blocks. This is a hypothesis for a separate supplied trial. Verify legal access to the cap's top face, survival cover at the elevated stance, bed receipt and repeatability before using it. The head must be replaceable and inside the border (`crates/horizon-world/src/level/place.rs` lines 377–386). A bed placed before the landing target locks may change the podium height. The dragon can also destroy blocks intersecting its head, neck or body (`mobs/dragon/walls.rs`).

Keep a lower, pillar-covered fallback. Evaluate it separately from raised setups and require the independent boss, inventory, crystal, survival and saved-credits checks for every claimed win.

## V140 supplied iron checkpoint

[The archived attempt](results/dragon/v140-supplied-win-gap.jsonl) reached the Win screen after 118.41 seconds with 20 HP. The save recorded the dragon kill and credits. Five bed hits accounted for 212 damage with healing. The server counted ten crystals and one remaining bed. The input sequence stayed at 36.

**The strict cycle verdict is `observation_gap`.** Between ticks 1340 and 1375 the client lost sight of the dragon during its approach. Five recorded hits preceded any observed perch, but the independent classifier requires tracking gaps of at most eight ticks. This supplied checkpoint cannot count as a fresh-world completion.

The archive retains every fight witness timestamp, including all missing boss readings, with phase, boss ID, health, death animation, bed cells and player height. It omits player identifiers, the live session epoch, detailed navigation, fire cells and auxiliary entity samples. The opening row includes the original file's SHA-256. Replay the strict classification from the repository root with `python3 -B -m unittest discover -s tools/qa -p end_archive_test.py`.

## Loaded platform checkpoint

The ordinary supplied cycle begins immediately after platform setup. In v146, the observer lost the dragon for 12, 20 and 14 ticks while the client streamed chunks near the entry platform. Later it tracked the dragon continuously even at a greater horizontal distance. These missing readings still invalidate the ordinary cycle verdict.

For a separate **supplied** measurement, use `--warm-start` with `dimension_lab.py VERSION --suite cycle`. The player stays on the original obsidian platform until the first status sample with at least 360 loaded chunks at render distance 10. Setup times out after 45 seconds. The runner sends no commands during the wait and records elapsed time, loaded chunks, ticks and dragon readings including absences under `platform.warmStart`. It checks that the player stayed healthy at the platform, the input sequence stayed unchanged and no observed dragon took damage or entered landing. A missing dragon at handoff fails the checkpoint immediately.

The first fight reading must track the same full-health dragon within eight ticks. Subsequent gaps, fallbacks, bed receipts, crystal counts, survival, input history, saved kill and saved credits use the ordinary strict rules. Compare warm and immediate-start times separately. Both are ineligible for the fresh survival streak.

## V158 supplied iron checkpoint

[The redacted trial](results/dragon/v158-supplied-zero-observed.jsonl) began on the loaded platform. It reached the Win screen with 20 HP at 206.77 seconds after handoff. All six elevated beds produced confirmed hits during descent for a total of 213 HP including healing. All 192 arrows remained, and the server still counted ten crystals. The input sequence stayed at 36. The independent trace followed one dragon through zero HP with no tracking gap or perch. Replaying `verify_cycle` yields `zero_cycle`.

The trial required a switch to conventional combat after a failed bed attempt. The dragon was already dead by that point, so the fallback trial failed. The original runner exited before checking the saved world. This archive ends with restoration, without a save audit or passing trial verdict. Subsequent runs audit unexpected pure bed wins before rejecting them for missing fallback evidence.

## V161 supplied fallback timeout

[The redacted fallback trial](results/dragon/v161-supplied-fallback-timeout.jsonl) stopped at 1,200.51 seconds with 20 player HP and 94.75 dragon HP. An Enderman blocked the elevated setup. The lower bed dealt 9.03 damage, which the dragon healed. The bot stopped trying beds at tick 6199. It then fired at crystal 278, spent an arrow and observed the fire disappear from its bedrock cap by tick 6323. By 413.69 seconds it had observed all ten caps clear.

The independent scorer measured 93.25 subsequent damage during attack windows, including a melee window at tick 8370. Timing alone cannot prove individual hit attribution. The archive retains the full boss trace, sample clocks, inventory deltas, cap positions and shot requests at ammunition losses. There were 44 observed arrow losses with 152 arrows left after recoveries. The input sequence did not change during play. The trial failed without credits or a post-win server count, and its replay test requires rejection.
