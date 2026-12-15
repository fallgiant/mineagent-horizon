//! Input control for moves where a normal walking turn can lose support.
use super::Move;
use crate::blocks::BlockView;
use crate::geom::{Vec3, approach_angle, wrap_degrees, yaw_of};
use crate::snapshot::{Controls, Snapshot};

pub(super) fn jump(s: &Snapshot, m: &Move, c: &mut Controls) {
    let start = m.from.bottom_center();
    let end = m.to.bottom_center();
    let axis = Vec3::new(end.x - start.x, 0.0, end.z - start.z).normalize();
    let along = s.pos.sub(start).dot(axis);
    let remaining = end.sub(s.pos).dot(axis);
    let aim = yaw_of(end.sub(s.pos));
    c.yaw = Some(approach_angle(s.yaw, aim, 45.0));
    let aligned = wrap_degrees(aim - s.yaw).abs() < 12.0;
    c.sprint = m.sprint && aligned && s.food > 6;
    if s.on_ground {
        // A short rising jump needs room to clear the lip. Use the last
        // part of the runway for long jumps, but never turn on a bare edge.
        c.sneak = !aligned;
        c.forward = if aligned { 1.0 } else { 0.0 };
        let threshold = if m.to.y > m.from.y { -0.12 } else { 0.22 };
        c.jump = aligned && along >= threshold;
        return;
    }
    // Estimate the landing with no further input using air drag. Release
    // forward early on short landings, then correct if we lose momentum.
    let (mut height, mut vy) = (s.pos.y - end.y, s.vel.y);
    let (mut coast_ticks, mut drag) = (0.0, 1.0);
    for _ in 0..14 {
        coast_ticks += drag;
        drag *= 0.91;
        height += vy;
        if height <= 0.0 && vy < 0.0 {
            break;
        }
        vy = (vy - 0.08) * 0.98;
    }
    let coast = s.vel.scale(coast_ticks);
    let overshoot = coast.dot(axis) - remaining;
    if remaining <= 0.12 || overshoot > 0.15 {
        c.sprint = false;
        c.forward = 0.0;
        c.yaw = Some(yaw_of(axis));
        if overshoot > 0.52 && s.vel.dot(axis) > 0.0 {
            c.forward = -1.0;
        }
        // With yaw locked to the jump axis, braking alone cannot correct
        // drift. A 0.6-wide player has 0.2 blocks of clearance on each side.
        let left = Vec3::new(axis.z, 0.0, -axis.x);
        let drift = s.pos.add(coast).sub(end).dot(left);
        if drift.abs() > 0.2 {
            c.strafe = -drift.signum() as f32;
        }
    }
}

pub(super) fn climb(s: &Snapshot, world: &dyn BlockView, m: &Move, c: &mut Controls) {
    c.jump = m.to.y > m.from.y;
    c.forward = 0.0;
    c.sprint = false;
    if !c.jump {
        return;
    }
    // The block's facing points out of the supporting wall. Jump alone
    // climbs freestanding vines without pushing us sideways off the rung.
    let state = world.state_string(m.from).unwrap_or_default();
    let sides = [("west", 1, 0), ("east", -1, 0), ("north", 0, 1), ("south", 0, -1)];
    let support = sides
        .iter()
        .find(|(face, _, _)| state.contains(&format!("facing={face}")))
        .or_else(|| sides.iter().find(|&&(_, x, z)| world.block(m.from.offset(x, 0, z)).is_some_and(|b| b.full())));
    if let Some(&(_, x, z)) = support {
        let yaw = yaw_of(Vec3::new(x as f64, 0.0, z as f64));
        c.yaw = Some(approach_angle(s.yaw, yaw, 45.0));
        if wrap_degrees(yaw - s.yaw).abs() < 10.0 {
            c.forward = 1.0;
        }
    }
}

/// A bridge is always extended from a face-sharing support. On a diagonal
/// route the previous edge is off-axis, so steer straight to the next
/// click position instead of centering and doing two right-angle turns.
pub(super) fn bridge(s: &Snapshot, m: &Move, c: &mut Controls, straight: bool) -> bool {
    use crate::geom::look_angles;
    use crate::snapshot::Crosshair;
    let delta = m.to.bottom_center().sub(m.from.bottom_center());
    let offset = s.pos.sub(m.from.bottom_center());
    let along = offset.dot(delta);
    let side = offset.sub(delta.scale(along));
    c.sneak = true;
    if !s.on_ground || s.in_water {
        return false;
    }
    // Reserve the next full-speed stride plus braking room before
    // the sneak limit (0.8 from block center). Shorten the stride for
    // knockback or a large sideways error, even if the edge is far away.
    let outward = s.vel.dot(delta).max(0.0);
    let brake = along >= 0.36 || along + outward >= 0.53 || s.vel.horizontal_length() > 0.32;
    let drop = s.eye().y - m.from.y as f64 + 0.52;
    // Pre-aim before reaching the edge so that the live crosshair can
    // already confirm the intended face on the first legal click tick.
    let aim_edge = (along - 0.5 + outward).clamp(0.215, 0.273);
    if straight && side.horizontal_length() < 0.145 && s.vel.horizontal_length() <= 0.32 {
        // Back and left/right cancel the lateral component at 45°. Keep
        // the same yaw while extending the bridge. The side hit travels
        // across the face as we approach the sneak limit.
        let strafe = if delta.x + delta.z > 0.0 { 1.0 } else { -1.0 };
        c.yaw = Some(wrap_degrees(yaw_of(delta.scale(-1.0)) - strafe * 45.0));
        c.forward = -1.0;
        c.strafe = strafe;
        c.sneak = brake;
        c.pitch = Some(drop.atan2(aim_edge * std::f64::consts::SQRT_2).to_degrees() as f32);
        return along >= 0.58
            && matches!(s.crosshair, Some(Crosshair::Block {pos, face})
            if pos == m.from.down() && face == [m.to.x-m.from.x, 0, m.to.z-m.from.z]);
    }
    if along < 0.58 || side.horizontal_length() > 0.38 {
        // Uncrouch only for the supported portion of the stride. Leave
        // room for residual momentum and a full keyboard tick of latency.
        c.sneak = brake || side.horizontal_length() > 0.44;
        let toward = delta.scale(0.72 - along).sub(side).normalize();
        c.yaw = Some(yaw_of(toward.scale(-1.0)));
        c.pitch = Some(drop.atan2(aim_edge / toward.dot(delta).max(0.5)).to_degrees() as f32);
        c.forward = -1.0;
        return false;
    }
    let support = m.from.down();
    let hit = support.center().add(delta.scale(0.5));
    let (yaw, pitch) = look_angles(s.eye(), hit);
    c.yaw = Some(yaw);
    c.pitch = Some(pitch);
    // A stale top-face sample would place a block in the player's path.
    // Wait for the actual side face before using the held stack.
    matches!(s.crosshair, Some(Crosshair::Block {pos, face})
        if pos == support && face == [m.to.x-m.from.x, 0, m.to.z-m.from.z])
}
