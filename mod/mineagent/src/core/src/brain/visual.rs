//! Gameplay overlays consume only the current plan and observed entities.
//! A bounded render snapshot keeps JSON, path searches and world queries out of rendering.
use super::*;
type Point = [f64; 3];
type Stroke = (Point, Point, u32, f32);
const ROUTE: u32 = 0xff49dfed;
const AIM: u32 = 0xffff6975;
const EDIT: u32 = 0xffffb344;
const GOAL: u32 = 0xff88ef82;
fn foot(p: BlockPos) -> Point {
    [p.x as f64 + 0.5, p.y as f64 + 0.09, p.z as f64 + 0.5]
}
fn ring(lines: &mut Vec<Stroke>, [x, y, z]: Point, r: f64, color: u32) {
    let corners = [
        [x - r, y, z - r],
        [x + r, y, z - r],
        [x + r, y, z + r],
        [x - r, y, z + r],
    ];
    for i in 0..4 {
        lines.push((corners[i], corners[(i + 1) % 4], color, 2.));
    }
}
fn block_outline(lines: &mut Vec<Stroke>, p: BlockPos) {
    let [x, y, z] = foot(p);
    let low = y - 0.105;
    let high = low + 1.03;
    for height in [low, high] {
        ring(lines, [x, height, z], 0.515, EDIT);
    }
    for dx in [-0.515, 0.515] {
        for dz in [-0.515, 0.515] {
            lines.push(([x + dx, low, z + dz], [x + dx, high, z + dz], EDIT, 2.));
        }
    }
}
impl Brain {
    pub fn visual_plan(&self, s: &Snapshot) -> (String, Vec<Stroke>) {
        if !s.in_world || s.dead {
            return Default::default();
        }
        let mut lines = Vec::with_capacity(64);
        let mut title = self
            .jobs
            .running()
            .map(|j| j.tool.rsplit('.').next().unwrap_or("job"))
            .unwrap_or(if self.campaign.is_some() {
                "campaign"
            } else if self.mission.is_some() {
                "mission"
            } else {
                "idle"
            })
            .to_owned();
        let (nav, mut edit) = if let Some(builder) = &self.extra.builder {
            builder.visual_target()
        } else {
            (
                &self.nav,
                match &self.nav_task {
                    Some(NavTask::Mine { target, .. }) => *target,
                    _ => None,
                },
            )
        };
        if matches!(nav.state, NavState::Moving) {
            let mut prev = [s.pos.x, s.pos.y + 0.09, s.pos.z];
            for (i, m) in nav.moves.iter().skip(nav.index).take(36).enumerate() {
                let next = foot(m.to);
                let color = if m.place.is_some() || !m.breaks.is_empty() {
                    EDIT
                } else {
                    ROUTE
                };
                lines.push((prev, next, color, if i == 0 { 4. } else { 2. }));
                if i == 0 {
                    title = format!("{}  /  {}", title, m.kind.name());
                    ring(&mut lines, next, 0.27, color);
                    edit = m.breaks.first().copied().or(m.place).or(edit);
                }
                // Arrowheads every few cells show travel direction at crossings.
                let dx = next[0] - prev[0];
                let dz = next[2] - prev[2];
                let len = dx.hypot(dz);
                if i % 4 == 1 && len > 0.5 {
                    for sign in [-1., 1.] {
                        lines.push((
                            next,
                            [
                                next[0] - (0.27 * dx + sign * 0.17 * dz) / len,
                                next[1],
                                next[2] - (0.27 * dz - sign * 0.17 * dx) / len,
                            ],
                            color,
                            2.,
                        ));
                    }
                }
                prev = next;
            }
            if let Some(Goal::Block(p) | Goal::Near { pos: p, .. } | Goal::GetTo(p)) = &nav.goal {
                let [x, y, z] = foot(*p);
                ring(&mut lines, [x, y, z], 0.46, GOAL);
                lines.push(([x, y, z], [x, y + 1.6, z], GOAL, 3.));
            }
        }
        if let Some(p) = edit {
            block_outline(&mut lines, p);
        }
        if let Some(e) = s
            .entities
            .iter()
            .find(|e| e.alive && Some(e.id) == self.combat.target_id)
        {
            title = format!("{}  /  {}", title, e.kind.trim_start_matches("minecraft:"));
            let r = e.width * 0.5 + 0.12;
            for y in [e.pos.y + 0.05, e.pos.y + e.height + 0.1] {
                ring(&mut lines, [e.pos.x, y, e.pos.z], r, AIM);
            }
        }
        if let Some(h) = self.reflexes.status().s("hazard") {
            title = format!("!  {h}");
        }
        (title, lines)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mining_marks_an_exact_block_even_while_stationary() {
        let mut b = Brain::new("lab", "epoch".into());
        let s = Snapshot {
            in_world: true,
            ..Default::default()
        };
        b.nav_task = Some(NavTask::Mine {
            target: Some(BlockPos::new(-1, 63, 1)),
            blocks: vec![],
            quantity: 1,
            mined: 0,
            mined_at: vec![],
            collecting: None,
        });
        let (_, lines) = b.visual_plan(&s);
        assert_eq!(lines.len(), 12);
        assert!(
            lines
                .iter()
                .all(|(a, _, c, _)| *c == EDIT && a[0] < 0.02 && a[1] > 62.9 && a[2] > 0.98)
        );
        b.nav_task = None;
        assert!(b.visual_plan(&s).1.is_empty());
    }
    #[test]
    fn only_marks_active_world_and_remaining_route() {
        let mut b = Brain::new("lab", "epoch".into());
        let mut s = Snapshot::default();
        b.nav
            .start(Goal::Block(BlockPos::new(10, 64, -2)), Default::default());
        assert!(b.visual_plan(&s).1.is_empty());
        s.in_world = true;
        let (_, lines) = b.visual_plan(&s);
        assert_eq!(lines.len(), 5);
        assert_eq!(lines.last().unwrap().0, [10.5, 64.09, -1.5]);
        b.nav.state = NavState::Arrived;
        assert!(b.visual_plan(&s).1.is_empty());
    }
}
