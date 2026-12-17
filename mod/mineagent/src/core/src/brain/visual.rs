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
        if matches!(self.nav.state, NavState::Moving) {
            let mut prev = [s.pos.x, s.pos.y + 0.09, s.pos.z];
            for (i, m) in self
                .nav
                .moves
                .iter()
                .skip(self.nav.index)
                .take(36)
                .enumerate()
            {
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
                    if let Some(p) = m.breaks.first().copied().or(m.place) {
                        let mut top = foot(p);
                        top[1] += 0.94;
                        ring(&mut lines, top, 0.49, EDIT);
                    }
                }
                prev = next;
            }
            if let Some(Goal::Block(p) | Goal::Near { pos: p, .. } | Goal::GetTo(p)) =
                &self.nav.goal
            {
                let [x, y, z] = foot(*p);
                ring(&mut lines, [x, y, z], 0.46, GOAL);
                lines.push(([x, y, z], [x, y + 1.6, z], GOAL, 3.));
            }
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
