# Blaze volleys in FleetLab

The new defense holds jump for up to 16 ticks after observing an incoming small fireball near a live blaze. It checks the floor, landing corridor and overhead clearance on every takeoff. Aim, attacks and shield inputs remain under combat control.

## Two-blaze comparison

Each build ran three trials on normal difficulty in the same lit Nether room with iron armor, a shield, an iron sword and axe, and steak. Both blazes were live before the campaign started. The trial ended at the first rod pickup or a 20-second deadline. Each group used the same ordinary movement and melee jumps. The baseline disabled the volley jump gate alone.

| Measurement | Baseline | Volley jump |
| --- | ---: | ---: |
| Trials with server-confirmed blaze kill | 3/3 | 3/3 |
| Trials with server-confirmed rod | 2/3 | 3/3 |
| Server-recorded jumps | 7 | 16 |
| Total server damage in HP | 25.1 | 22.1 |
| Observed health-loss ticks | 16 | 14 |
| Burning ticks / observed ticks | 294 / 1,083 | 230 / 889 |
| Time burning | 27.15% | 25.87% |
| Damage in HP per 100 observed ticks | 2.32 | 2.49 |
| Mean sampled minimum HP | 18.33 | 17.13 |
| Mean final HP | 19.78 | 18.79 |
| Mean seconds to pickup or timeout | 17.30 | 14.15 |

The bot jumped more often. Evidence for damage avoidance is mixed. Damage per 100 ticks rose slightly while the fraction of time burning fell. Three trials per build, different exposure lengths, random drops, and running the baseline group first limit confidence. A failed rod trial remains a failure even when the kill was confirmed.

[Trial records and build IDs](results/blaze-comparison.json) include all six comparison runs. Health-loss ticks include fire damage. A single loss between consecutive snapshots counts once, regardless of source. The native counters include recovery before input arbitration. Server statistics can include a short verification delay after the last campaign snapshot.

## Repeating a trial

Run only in a disposable solo FleetLab Overworld on lab 4, starting in peaceful survival. The fixture replaces a Nether room and clears the test inventory and effects. Supply the current bridge epoch.

```sh
MQ_INSTANCE=mineagent-lab-4 python3 -B tools/qa/nether_field.py --epoch "$EPOCH" --blaze-only --extra-blaze --seconds 20
```

For the separate one-eye milestone, omit both blaze flags and allow a longer deadline. The campaign must collect actual drops and craft an Eye of Ender. The harness checks the two kill objectives and inventory on the integrated server, removes temporary scoreboards and returns the lab to the Overworld. This setup tests a supplied arena and kit. It does not test portal construction, fortress discovery or a full survival run.

## One-eye field test

With `--open-field --seconds 68`, a 47×47 chamber starts with one blaze and four Endermen. [Three consecutive trials](results/nether-eyes.jsonl) on the volley-jump build produced one success. The first blaze dropped no visible rod. Two Endermen overwhelmed the bot in the second run. In the third, the bot collected a rod at 15.21 seconds and a pearl at 29.16 seconds. It moved clear of another Enderman, crafted powder and finished with one verified eye, one spare powder and 20 HP at 31.86 seconds. The lab returned to the Overworld after all three trials.

## Enderman cover regression

Run `--cover-duel --seconds 25` with the same lab and epoch safeguards. A single unmodified Enderman starts in melee range. The bot starts outside an existing two-block-high overhang. A pass requires observed combat under that roof and a server-confirmed Enderman kill. [Live trace](results/enderman-cover.jsonl) shows the bot backing inside, taking damage to 16.22 HP and recovering to 20 HP during the fight.

This direct test isolates movement. In three separate `--open-field --cover` trials on the same build, the combined requirement of a crafted eye and observed fighting under cover failed all three times. Two produced no visible rod. The other produced an eye at 40.49 seconds away from cover. The controller uses nearby overhangs and does not build a shelter.
