//! Replay the pinned Java build's trace through the production Rust policy.
#[path = "../../mod/mineagent/src/core/src/fleet_policy.rs"]
mod fleet_policy;
#[path = "../../mod/mineagent/src/core/src/geom.rs"]
mod geom;
use fleet_policy::{BuilderRecovery, ClearanceEvidence, ExcavationPlan};
use geom::Vec3;
use std::collections::BTreeSet;

fn main() {
    let mut plan = ExcavationPlan::new(1);
    let mut area = BTreeSet::new();
    let mut guard = BuilderRecovery::default();
    let mut evidence = ClearanceEvidence::default();
    let mut confirmed = 0;
    let (mut scans, mut events) = (0, 0);
    for (line_no, line) in std::io::stdin().lines().enumerate() {
        let line = line.unwrap();
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let number = |i: usize| fields[i].parse::<usize>().unwrap();
        let boolean = |i: usize| fields[i].parse::<bool>().unwrap();
        match fields[0] {
            "plan" => {
                let layer = number(1);
                plan = ExcavationPlan::new(layer);
                area = (0..150 * layer).collect();
            }
            "scan" => {
                for index in number(1)..number(2) {
                    if boolean(3) {
                        area.insert(index);
                    } else {
                        area.remove(&index);
                    }
                }
                let decision = plan.scan(&area, number(4) as u64, boolean(5), boolean(6));
                assert_eq!(
                    (
                        format!("{decision:?}").to_uppercase(),
                        plan.first,
                        plan.last,
                        plan.replans
                    ),
                    (
                        fields[7].to_string(),
                        number(8),
                        number(9),
                        number(10) as u32
                    ),
                    "line {}: {line}",
                    line_no + 1
                );
                scans += 1;
            }
            op => {
                let ms = number(1) as u64;
                let cell = number(2);
                let mut result = false;
                match op {
                    "reset" => {
                        guard.reset();
                        evidence.reset();
                    }
                    "blocked" => guard.blocked(ms, confirmed),
                    "detour" => result = guard.try_detour(ms),
                    "require" => evidence.require(cell),
                    "air" | "solid" => {
                        result = evidence.observe(cell, op == "air");
                        if result {
                            confirmed += 1
                        }
                    }
                    "water" => {
                        result = guard.water_loop(
                            ms,
                            confirmed,
                            Vec3::new(number(3) as f64, 62.5, 1562.5),
                        )
                    }
                    _ => panic!("Unknown operation {op}"),
                }
                let mut pending = BTreeSet::new();
                evidence.include_pending(&mut pending);
                assert_eq!(
                    (
                        result,
                        guard.pending,
                        guard.attempts,
                        guard.break_confirmed(confirmed),
                        evidence.complete(),
                        evidence.cleared(cell, true),
                        pending.len()
                    ),
                    (
                        boolean(4),
                        boolean(5),
                        number(6) as u8,
                        boolean(7),
                        boolean(8),
                        boolean(9),
                        number(10)
                    ),
                    "line {}: {line}",
                    line_no + 1
                );
                events += 1;
            }
        }
    }
    assert!(scans >= 400);
    assert_eq!(events, 6000);
    println!(
        "{scans} excavation decisions and {events} recovery/evidence events matched MineAgent Java"
    );
}
