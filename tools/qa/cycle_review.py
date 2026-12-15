"""Read supplied End JSONL without contacting Horizon. All times are game ticks.

Only head/neck geometry at an observed outward bed is called an opportunity.
Neither a click, safe cover nor damage attribution can be proven by these reads.
Use --samples for individual request brackets and projected distances.
"""
import argparse
from collections import Counter
import json
import math
import statistics
import sys


PERCH = (5, 6, 7)


def vector(v, integer=False):
    return isinstance(v, list) and len(v) == 3 and all(
        (type(n) is int if integer else type(n) in (int, float) and math.isfinite(n)) for n in v)


def site(beds):
    """Infer the outward orientation from the two cells, never the unseen support."""
    if not isinstance(beds, list) or len(beds) != 2 or not all(vector(b, True) for b in beds):
        return None
    foot, head = sorted(beds, key=lambda b: max(abs(b[0]), abs(b[2])))
    dx, dy, dz = (a-b for a, b in zip(head, foot))
    radial = dx*foot[0]+dz*foot[2]
    lateral = abs(dz*foot[0]-dx*foot[2])
    if (dy or abs(dx)+abs(dz) != 1
            or not (radial == 3 and lateral <= 2 or radial == lateral == 2 or radial == lateral == 0)):
        return None
    return foot, head


def numeric(n):
    return type(n) in (int, float) and math.isfinite(n)


def pair(sample):
    parts = sample.get('parts') or {}
    both = [parts.get('head') or {}, parts.get('neck') or {}]
    for offset, p in enumerate(both, 1):
        if (p.get('id') != sample['boss']+offset or p.get('alive') is not True
                or not numeric(p.get('health')) or p['health'] <= 0
                or not vector(p.get('pos')) or not vector(p.get('velocity'))
                or math.hypot(*p['velocity']) >= 2):
            return None
    if both[0].get('hostile') is True and .6 <= math.dist(*(p['pos'] for p in both)) <= 1.4:
        return both


def layout(foot):
    if foot[0] == foot[2] == 0:
        return 'cap'
    return 'corner' if abs(foot[0]) == abs(foot[2]) == 2 else 'rim'


def distances(parts, head, inbound, cap=False):
    center = [x+.5 for x in head]
    result = {}
    for name, p in zip(('head', 'neck'), parts):
        now, one, three, five = [math.dist(center, [x+t*v for x, v in zip(p['pos'], p['velocity'])])
                          for t in (0, 1, 3, 5)]
        # The raised route has separate jump, placement and settled-use gates.
        use = 5.6 if cap else 4.2
        result[name] = dict(now=round(now, 3), next=round(one, 3), afterThree=round(three, 3),
                            afterFive=round(five, 3),
                            use=now <= use+1 and one <= use and (not inbound or one <= now+.1),
                            place=now <= 10 if cap else now <= 12 and five <= 6 and (not inbound or five <= now+.1))
        if cap:
            result[name]['launch'] = inbound and now <= 15 and five <= 10 and five <= now+.1
    return result


def review(event, details=False):
    if (event.get('event') != 'cycle_trace' or event.get('supplied') is not True
            or event.get('creditsEligible') is not False or event.get('suite', 'cycle') != 'cycle'):
        raise ValueError('Expected a supplied, credits-ineligible cycle trace')
    trace = event.get('trace')
    if not isinstance(trace, list) or not trace:
        raise ValueError('Missing witness timeline')
    by_tick = {}
    placements, gaps = [], []
    pending_hp = None
    first_perch = closed = active = boss = previous = None
    first = {}
    for row in trace:
        tick, phase = row['tick'], row.get('phase')
        if type(tick) is not int or previous is not None and tick < previous:
            raise ValueError('Invalid witness clock')
        if previous is not None and tick-previous > 8:
            gaps.append([previous, tick])
        previous = tick
        if closed is not None:
            continue
        # Keep the last observation of terminal HP, but never score a
        # placement or a part opportunity after the first window closes.
        terminal = phase in (4, 9) or first_perch is not None and phase is not None and phase not in PERCH
        if terminal:
            closed = tick
        if phase not in (2, 3, *PERCH, 4, 9):
            pending_hp = active = None
            by_tick.setdefault(tick, []).append(row)
            continue
        if terminal and (boss is None or row.get('boss') != boss):
            continue
        if type(row.get('boss')) is not int:
            raise ValueError('Missing boss id')
        if boss is not None and boss != row['boss']:
            raise ValueError('Boss identity changed')
        boss = row['boss']
        group = {2:'approach', 3:'landing'}.get(phase, 'perch')
        if not terminal:
            first.setdefault(group, tick)
            if group == 'perch' and first_perch is None:
                first_perch = tick
            by_tick.setdefault(tick, []).append(row)
        beds = row.get('beds')
        current = site(beds)
        if beds != []:
            pending_hp = None
            if not current:
                active = None
        if current and not terminal:
            foot, head = current
            if not active or active['head'] != head or active['foot'] != foot or tick-active['lastSeen'] > 8:
                active = dict(firstSeen=tick, foot=foot, head=head, window=group, layout=layout(foot))
                placements.append(active)
            active.update(lastSeen=tick, lastPhase=phase, lastHp=row.get('hp'))
        elif beds == [] and active:
            dt = tick-active['lastSeen']
            active.update(firstAbsent=tick, absentPhase=phase, absenceLag=dt)
            if dt <= 8 and numeric(row.get('hp')) and numeric(active['lastHp']):
                active['hpDelta'] = round(row['hp']-active['lastHp'], 4)
            pending_hp, active = active, None
        # Like the independent witness, bound the delay from the last
        # actual bed sighting. Never carry across another bed or missing scan.
        if pending_hp is not None:
            before, after = pending_hp['lastHp'], row.get('hp')
            if tick-pending_hp['lastSeen'] > 8 or not numeric(before):
                pending_hp = None
            elif numeric(after) and after < before:
                pending_hp['observedDrop'] = dict(tick=tick, phase=phase, hp=after,
                    delta=round(after-before, 4), ticksAfterAbsence=tick-pending_hp['firstAbsent'],
                    phaseChanged=phase != pending_hp['lastPhase'])
                pending_hp = None

    recorder = event.get('opportunities') or {}
    samples = recorder.get('samples') or []
    errors = Counter()
    lags, observations, airborne = [], [], []
    groups = {name:Counter() for name in ('approach', 'landing', 'perch')}
    for s in samples:
        t, end = s.get('requestTick'), s.get('observedByTick')
        if type(t) is not int or type(end) is not int or end < t:
            errors['missingOrInvalidBracket'] += 1
            continue
        lags.append(end-t)
        phase = s.get('phase')
        if (phase not in (2, 3, *PERCH) or boss is None or s.get('boss') != boss
                or t not in by_tick or end not in by_tick or closed is not None and end >= closed):
            errors['outsideWitness'] += 1
            continue
        rows = [r for tick, batch in by_tick.items() if t <= tick <= end for r in batch]
        if (any(r.get('phase') != phase or r.get('boss') != boss for r in rows)
                or any(t <= a < end for a, b in gaps)):
            errors['phaseChangeOrGap'] += 1
            continue
        group = {2:'approach', 3:'landing'}.get(phase, 'perch')
        counts = groups[group]
        counts['bracketed'] += 1
        # A failed jump leaves no bed from which to infer orientation.
        # Report the actual airborne observations without inventing a site.
        if (phase == 3 and s.get('heldBed') is True and s.get('grounded') is False
                and s.get('observedBeds') == [] and all(r.get('beds') == [] for r in rows)
                and vector(s.get('pos'))):
            aimed = s.get('aimedBlock')
            center = vector(aimed, True) and aimed[0] == aimed[2] == 0
            airborne.append(dict(tick=t, by=end, pos=s['pos'], pitch=s.get('pitch'),
                                 aimedBlock=aimed, aimedCenter=center))
        parts = pair(s)
        if not parts:
            errors['missingOrInvalidParts'] += 1
            continue
        counts['parts'] += 1
        beds = s.get('observedBeds')
        current = site(beds)
        if any(r.get('beds') != beds for r in rows):
            errors['bedChangeOrUnseen'] += 1
            continue
        if not current and beds != []:
            errors['noPodiumScan' if beds is None else 'ambiguousBed'] += 1
            continue
        # Before placement, measure against the next witnessed site only as
        # a retrospective reference, never as proof of availability or aim.
        ref = next((p for p in placements if p['firstSeen'] > end), None) if not current else None
        if not current and not ref:
            errors['noReferenceBed'] += 1
            continue
        foot, head = current or (ref['foot'], ref['head'])
        cap = layout(foot) == 'cap'
        geom = distances(parts, head, phase == 3, cap)
        item = dict(window=group, phase=phase, tick=t, by=end, bedHead=head, observed=bool(current),
                    layout=layout(foot),
                    parts=geom, heldBed=s.get('heldBed'), aimedFoot=s.get('aimedBlock') == foot,
                    grounded=s.get('grounded'), playerHp=s.get('hp'))
        if vector(s.get('pos')):
            item['playerDistance'] = round(math.dist(s['pos'], [x+.5 for x in head]), 3)
        else:
            errors['missingPlayer'] += 1
        if current:
            counts['bedVisible'] += 1
            placed = next(p for p in reversed(placements) if p['head'] == head and p['firstSeen'] <= t)
            item['sinceFirstSeen'] = t-placed['firstSeen']
            if phase != 2 and any(d['use'] for d in geom.values()):
                counts['useGeometry'] += 1
                item['useGeometry'] = True
                if item['sinceFirstSeen'] >= 3 and item['aimedFoot'] and item['grounded'] is True:
                    counts['aimedAndSettled'] += 1
        else:
            item['untilFirstSeen'] = ref['firstSeen']-t
            if cap:
                item['aimedCap'] = s.get('aimedBlock') == [foot[0], foot[1]-1, foot[2]]
                if any(d['launch'] for d in geom.values()):
                    counts['beforeJumpGeometry'] += 1
            if cap and phase == 3 and s.get('grounded') is False and s.get('heldBed') is True:
                if item['aimedCap'] and any(d['place'] for d in geom.values()):
                    counts['airborneCapInRange'] += 1
            if not cap and phase != 2 and any(d['place'] for d in geom.values()):
                counts['beforePlacementGeometry'] += 1
        observations.append(item)

    summary = {}
    for group, counts in groups.items():
        rows = [r for r in observations if r['window'] == group]
        hits = [r for r in rows if r.get('useGeometry')]
        visible = [r for r in rows if r['observed']]
        closest = min(visible, key=lambda r:min(d['now'] for d in r['parts'].values()), default=None)
        summary[group] = dict(counts=counts, firstTick=first.get(group), closestObservedBed=closest,
                              firstUseGeometry=hits[0] if hits else None,
                              lastUseGeometry=hits[-1]['tick'] if hits else None)
    result = dict(diagnosticOnly=True, creditsEligible=False, epoch=event.get('epoch'),
                  firstWindowClosedAt=closed, placements=placements, witnessGaps=gaps,
                  opportunitiesRecorded='samples' in recorder, samples=len(samples),
                  readFailures=recorder.get('readFailures'), exclusions=errors,
                  lagTicks=dict(min=min(lags), median=statistics.median(lags), max=max(lags)) if lags else None,
                  windows=summary,
                  airborneBedReads=len(airborne),
                  airborneCenterTicks=[r['tick'] for r in airborne if r['aimedCenter']],
                  limits='Landing is pre-perch. Geometry uses observed part velocities and inferred outward bed heads. '
                         'Airborne center aim cannot prove the selected face, inbound launch or clear placement. '
                         'Cap layout is inferred from the center pair. hpDelta is measured at disappearance. '
                         'observedDrop is the first lower HP within eight ticks of last sighting. '
                         'Reads are asynchronous. No proof of support, safety, clicks, damage source, or victory.')
    if details:
        result['observations'] = observations
        result['airborne'] = airborne
    return result


def load(path):
    event = None
    with open(path, encoding='utf-8') as rows:
        for line in rows:
            row = json.loads(line)
            if row.get('event') == 'cycle_trace':
                if event is not None:
                    raise ValueError('Multiple cycle traces, provide one trial')
                event = row
    if event is None:
        raise ValueError('No cycle_trace yet, wait for the witness to finish')
    return event


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('jsonl')
    parser.add_argument('--samples', action='store_true')
    args = parser.parse_args()
    try:
        print(json.dumps(review(load(args.jsonl), args.samples), allow_nan=False, indent=2))
    except (ValueError, OSError, TypeError, AttributeError, KeyError) as exc:
        sys.exit(f'Cannot review trial: {exc}')
