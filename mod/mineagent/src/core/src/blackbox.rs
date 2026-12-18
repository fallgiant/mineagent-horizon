//! Flight recorder: a rolling, bounded record of the last few minutes of play around the bot,
//! saved to disk as an "incident" when the bot dies or a campaign/mission fails (or on request).
//!
//! Cheap while running: one short pre-formatted line per client tick for the player, nearby
//! entities a few times a second, block changes as the server reports them, and a small block
//! keyframe around the player every 10 seconds. Lines are kept for `WINDOW_TICKS` recorded ticks
//! (5 minutes of game time at 20 ticks/s, whatever the tick rate) and never more than
//! `MAX_BYTES` in all. Serialising and compressing an incident happens off the game thread.
//!
//! Timeline format (one JSON object per line, `t` says which kind; `n` is the recorded tick
//! number, `tick` the game's own tick). See `FORMAT` below, which is also written into every
//! incident so a reader needs nothing else.

use std::collections::VecDeque;
use std::fmt::Write as _;

use crate::blocks::BlockView;
use crate::geom::BlockPos;
use crate::json::Json;
use crate::snapshot::{Controls, Snapshot};

/// The port commit this mod was built from: `package.sh` writes it into the packaged source;
/// "dev" for builds straight from a checkout.
pub use crate::build_commit::BUILD_COMMIT;

/// 5 minutes at the normal 20 ticks per second.
pub const WINDOW_TICKS: u64 = 6000;
/// Hard memory bound on the kept lines, whatever happens in the window.
pub const MAX_BYTES: usize = 16 << 20;
const ENTITY_EVERY: u64 = 5;
const ENTITY_RADIUS: f64 = 32.0;
const ENTITY_MAX: usize = 40;
const INVENTORY_EVERY: u64 = 5;
const KEYFRAME_EVERY: u64 = 200;
/// The rolling keyframe: 17 x 17 columns, 4 below the feet to 5 above (2890 cells).
const KEY_RADIUS: i32 = 8;
const KEY_DOWN: i32 = 4;
const KEY_UP: i32 = 5;
/// No automatic incident within this many recorded ticks of the last one.
const AUTO_COOLDOWN: u64 = 600;

pub const FORMAT: &str = "mineagent-incident/1: timeline.jsonl(.gz) has one JSON object per line, oldest first. \
Every line has t (kind) and n (recorded tick, +1 per client tick in a world). \
t=p player every tick: tick (client tick count), ms (the bot clock: real ms at normal speed, +50 per tick while the game speed is changed), pos [x,y,z], vel, rot [yaw,pitch], hp, abs, food, sat, air, fall, sel (hotbar slot), \
fl flags (g on ground, w in water, W eyes in water, l lava, f on fire, s sneaking, r sprinting, e gliding, d dead, u using item, b blocking, c creative, v riding), \
in controls the bot applied (f/b forward/back, L/R strafe, j jump, s sneak, r sprint, A attack held, a attack click, U use held, u use click, x respawn) and look [yaw,pitch] when it turned. \
t=ctx dimension/screen/vehicle/difficulty when one changes. t=lane the brain's campaign phase, task and movement mode when they change. \
t=e entities within 32 blocks every 5 ticks, nearest first: l = [[id, type, x, y, z, health or null, flags]] with flags h hostile, t targeting the bot, P player, B blocking, F creeper fuse lit, D dead. \
t=inv inventory when it changes: sel and items [[slot, id, count, damage]]. t=b block changes the server sent: l = [[x,y,z,state]]. \
t=k block keyframe: origin [x,y,z] (lowest corner), size [dx,dy,dz], palette [block ids], cells = run-length palette indices ordered x fastest, then z, then y, written idx or idx*count, comma separated; final=true is the larger one taken when the incident was saved. \
t=ev brain events (kind, id, data). t=chat chat lines. t=err action errors. t=world joined/left world markers.";

#[derive(Default)]
pub struct Recorder {
    lines: VecDeque<(u64, String)>,
    bytes: usize,
    /// Recorded client ticks so far.
    pub seq: u64,
    in_world: bool,
    last_ctx: String,
    last_lane: String,
    last_inv: String,
    last_keyframe: Option<u64>,
    event_cursor: u64,
    dead: bool,
    last_auto: Option<u64>,
    /// Reasons waiting to be saved by the adapter: (reason, detail).
    pub triggers: Vec<(String, Json)>,
    pub incidents_saved: u64,
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn num(out: &mut String, v: f64) {
    if v.is_finite() {
        let _ = write!(out, "{}", r2(v));
    } else {
        out.push_str("null");
    }
}

fn quoted(out: &mut String, s: &str) {
    out.push_str(&Json::from(s).to_string());
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn push(&mut self, line: String) {
        self.bytes += line.len() + 1;
        self.lines.push_back((self.seq, line));
    }

    fn prune(&mut self) {
        while let Some((n, line)) = self.lines.front() {
            if n + WINDOW_TICKS > self.seq && self.bytes <= MAX_BYTES {
                break;
            }
            self.bytes -= line.len() + 1;
            self.lines.pop_front();
        }
    }

    /// Ask for an incident to be saved (deduplicated by the adapter's next pass).
    pub fn request(&mut self, reason: &str, detail: Json) {
        self.triggers.push((reason.to_string(), detail));
    }

    fn auto(&mut self, reason: &str, detail: Json) {
        if self.last_auto.is_some_and(|at| self.seq < at + AUTO_COOLDOWN) {
            return;
        }
        self.last_auto = Some(self.seq);
        self.request(reason, detail);
    }

    /// Record one client tick. `events` are the brain's events (id, kind, data), oldest first;
    /// only ones newer than the last call are kept. `campaign_active` keeps the failure of a
    /// mission run by a campaign from counting as an incident of its own.
    pub fn record<'a>(
        &mut self,
        s: &Snapshot,
        c: &Controls,
        lane: (&str, &str, Option<&str>),
        events: impl Iterator<Item = (u64, &'a str, &'a Json)>,
        campaign_active: bool,
        world: &dyn BlockView,
    ) {
        if !s.in_world {
            if self.in_world {
                self.in_world = false;
                self.push(format!("{{\"t\":\"world\",\"n\":{},\"event\":\"left\",\"ms\":{}}}", self.seq, s.millis));
            }
            return;
        }
        self.seq += 1;
        let n = self.seq;
        if !self.in_world {
            self.in_world = true;
            self.last_keyframe = None;
            self.push(format!(
                "{{\"t\":\"world\",\"n\":{n},\"event\":\"joined\",\"ms\":{},\"player\":{},\"uuid\":{}}}",
                s.millis,
                Json::from(s.player_name.as_str()).to_string(),
                Json::from(s.player_uuid.as_str()).to_string()
            ));
        }
        self.push(player_line(n, s, c));
        // Lines written on change are repeated with every keyframe, so the oldest part of the
        // window still says what the inventory, place and brain lane were.
        let refresh = self.last_keyframe.is_none_or(|k| n >= k + KEYFRAME_EVERY);
        if refresh {
            self.last_ctx.clear();
            self.last_lane.clear();
            self.last_inv.clear();
        }

        let ctx = format!(
            "{}|{}|{}|{}",
            s.dimension,
            s.screen.as_deref().unwrap_or(""),
            s.vehicle.as_deref().unwrap_or(""),
            s.difficulty
        );
        let dim_changed = !self.last_ctx.is_empty() && self.last_ctx.split('|').next() != Some(s.dimension.as_str());
        if ctx != self.last_ctx {
            let line = Json::obj()
                .with("t", "ctx")
                .with("n", n)
                .with("dimension", s.dimension.as_str())
                .with("screen", s.screen.clone().map(Json::from).unwrap_or(Json::Null))
                .with("vehicle", s.vehicle.clone().map(Json::from).unwrap_or(Json::Null))
                .with("difficulty", s.difficulty as u32)
                .with("integrated", s.integrated)
                .with("dayTime", s.day_time.map(Json::from).unwrap_or(Json::Null))
                .to_string();
            self.push(line);
            self.last_ctx = ctx;
        }

        let lane_now = format!("{}|{}|{}", lane.0, lane.1, lane.2.unwrap_or(""));
        if lane_now != self.last_lane {
            self.push(
                Json::obj()
                    .with("t", "lane")
                    .with("n", n)
                    .with("phase", lane.0)
                    .with("task", lane.1)
                    .with("move", lane.2.map(Json::from).unwrap_or(Json::Null))
                    .to_string(),
            );
            self.last_lane = lane_now;
        }

        if n % INVENTORY_EVERY == 0 || self.last_inv.is_empty() {
            let mut inv = String::new();
            let _ = write!(inv, "{{\"t\":\"inv\",\"n\":{n},\"sel\":{},\"items\":[", s.selected);
            let mut first = true;
            for (slot, item) in s.inventory.iter().enumerate() {
                let Some(it) = item else { continue };
                if !first {
                    inv.push(',');
                }
                first = false;
                let _ = write!(inv, "[{slot},");
                quoted(&mut inv, it.id.trim_start_matches("minecraft:"));
                let _ = write!(inv, ",{},{}]", it.count, it.damage);
            }
            inv.push_str("]}");
            // Compare without the tick number.
            let body = inv.split_once(",\"sel\"").map(|(_, b)| b.to_string()).unwrap_or_default();
            if body != self.last_inv {
                self.last_inv = body;
                self.push(inv);
            }
        }

        for line in &s.chat {
            self.push(
                Json::obj()
                    .with("t", "chat")
                    .with("n", n)
                    .with("from", line.sender_name.clone().map(Json::from).unwrap_or(Json::Null))
                    .with("system", line.system)
                    .with("text", line.text.as_str())
                    .to_string(),
            );
        }
        for e in &s.action_errors {
            self.push(Json::obj().with("t", "err").with("n", n).with("error", e.as_str()).to_string());
        }
        if !s.block_updates.is_empty() {
            let mut b = format!("{{\"t\":\"b\",\"n\":{n},\"l\":[");
            for (i, (p, state)) in s.block_updates.iter().enumerate() {
                if i > 0 {
                    b.push(',');
                }
                let _ = write!(b, "[{},{},{},", p.x, p.y, p.z);
                quoted(&mut b, state.trim_start_matches("minecraft:"));
                b.push(']');
            }
            b.push_str("]}");
            self.push(b);
        }

        let mut newest = self.event_cursor;
        let mut fired: Vec<(String, Json)> = Vec::new();
        for (id, kind, data) in events {
            if id <= self.event_cursor {
                continue;
            }
            newest = newest.max(id);
            self.push(Json::obj().with("t", "ev").with("n", n).with("id", id).with("kind", kind).with("data", data.clone()).to_string());
            if let Some(reason) = failure(kind, data, campaign_active) {
                fired.push((reason, Json::obj().with("event", kind).with("data", data.clone())));
            }
        }
        self.event_cursor = newest;

        if n % ENTITY_EVERY == 0 {
            self.push(entity_line(n, s));
        }
        if dim_changed || refresh {
            self.last_keyframe = Some(n);
            let line = keyframe(n, world, s.feet(), KEY_RADIUS, KEY_DOWN, KEY_UP, false);
            self.push(line);
        }

        if s.dead && !self.dead {
            self.auto("death", Json::obj().with("position", s.pos.arr()).with("dimension", s.dimension.as_str()));
        }
        self.dead = s.dead;
        for (reason, detail) in fired {
            self.auto(&reason, detail);
        }
        self.prune();
    }

    /// A copy of the kept lines, oldest first, plus `extra` lines (e.g. the final keyframe).
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().map(|(_, l)| l.clone()).collect()
    }

    pub fn first_seq(&self) -> Option<u64> {
        self.lines.front().map(|(n, _)| *n)
    }

    pub fn mark_saved(&mut self) {
        self.incidents_saved += 1;
        self.last_auto = Some(self.seq);
    }
}

/// The incident reason for an event, when it reports a failure.
fn failure(kind: &str, data: &Json, campaign_active: bool) -> Option<String> {
    let benign = |phase: &str| {
        matches!(phase, "completed" | "cancelled" | "canceled" | "stopped" | "world_left" | "replaced" | "quit" | "death" | "superseded")
    };
    match kind {
        "mission_ended" if campaign_active => None,
        "campaign_ended" | "expedition_ended" | "mission_ended" => {
            let phase = data.s("phase").unwrap_or("unknown");
            if data.b("complete") == Some(true) || benign(phase) {
                None
            } else {
                Some(format!("{}-{}", kind.trim_end_matches("_ended"), phase))
            }
        }
        "survival_stalled" => Some("survival-stalled".into()),
        _ => None,
    }
}

fn player_line(n: u64, s: &Snapshot, c: &Controls) -> String {
    let mut o = String::with_capacity(220);
    let _ = write!(o, "{{\"t\":\"p\",\"n\":{n},\"tick\":{},\"ms\":{},\"pos\":[", s.tick, s.millis);
    num(&mut o, s.pos.x);
    o.push(',');
    num(&mut o, s.pos.y);
    o.push(',');
    num(&mut o, s.pos.z);
    o.push_str("],\"vel\":[");
    num(&mut o, s.vel.x);
    o.push(',');
    num(&mut o, s.vel.y);
    o.push(',');
    num(&mut o, s.vel.z);
    o.push_str("],\"rot\":[");
    num(&mut o, s.yaw as f64);
    o.push(',');
    num(&mut o, s.pitch as f64);
    o.push_str("],\"hp\":");
    num(&mut o, s.health as f64);
    o.push_str(",\"abs\":");
    num(&mut o, s.absorption as f64);
    let _ = write!(o, ",\"food\":{},\"sat\":", s.food);
    num(&mut o, s.saturation as f64);
    let _ = write!(o, ",\"air\":{},\"fall\":", s.air);
    num(&mut o, s.fall_distance as f64);
    let _ = write!(o, ",\"sel\":{},\"fl\":\"", s.selected);
    for (on, ch) in [
        (s.on_ground, 'g'),
        (s.in_water, 'w'),
        (s.eye_in_water, 'W'),
        (s.in_lava, 'l'),
        (s.on_fire, 'f'),
        (s.sneaking, 's'),
        (s.sprinting, 'r'),
        (s.gliding, 'e'),
        (s.dead, 'd'),
        (s.using_item, 'u'),
        (s.blocking, 'b'),
        (s.creative, 'c'),
        (s.vehicle.is_some(), 'v'),
    ] {
        if on {
            o.push(ch);
        }
    }
    o.push_str("\",\"in\":\"");
    for (on, ch) in [
        (c.forward > 0.3, 'f'),
        (c.forward < -0.3, 'b'),
        (c.strafe > 0.3, 'L'),
        (c.strafe < -0.3, 'R'),
        (c.jump, 'j'),
        (c.sneak, 's'),
        (c.sprint, 'r'),
        (c.attack_hold, 'A'),
        (c.attack_click, 'a'),
        (c.use_hold, 'U'),
        (c.use_click, 'u'),
        (c.respawn, 'x'),
    ] {
        if on {
            o.push(ch);
        }
    }
    o.push('"');
    if c.yaw.is_some() || c.pitch.is_some() {
        o.push_str(",\"look\":[");
        num(&mut o, c.yaw.map_or(f64::NAN, |v| v as f64));
        o.push(',');
        num(&mut o, c.pitch.map_or(f64::NAN, |v| v as f64));
        o.push(']');
    }
    o.push('}');
    o
}

fn entity_line(n: u64, s: &Snapshot) -> String {
    let mut near: Vec<(f64, usize)> = s
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.pos.distance(s.pos), i))
        .filter(|(d, _)| *d <= ENTITY_RADIUS)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(ENTITY_MAX);
    let mut o = format!("{{\"t\":\"e\",\"n\":{n},\"l\":[");
    for (k, (_, i)) in near.iter().enumerate() {
        let e = &s.entities[*i];
        if k > 0 {
            o.push(',');
        }
        let _ = write!(o, "[{},", e.id);
        quoted(&mut o, e.kind.trim_start_matches("minecraft:"));
        o.push(',');
        num(&mut o, e.pos.x);
        o.push(',');
        num(&mut o, e.pos.y);
        o.push(',');
        num(&mut o, e.pos.z);
        o.push(',');
        match e.health {
            Some(h) => num(&mut o, h as f64),
            None => o.push_str("null"),
        }
        o.push_str(",\"");
        for (on, ch) in [
            (e.hostile, 'h'),
            (e.targeting_me, 't'),
            (e.is_player, 'P'),
            (e.blocking, 'B'),
            (e.fuse_lit, 'F'),
            (!e.alive, 'D'),
        ] {
            if on {
                o.push(ch);
            }
        }
        o.push_str("\"]");
    }
    o.push_str("]}");
    o
}

/// A block keyframe around `center`: `radius` columns each way, `down` below to `up` above.
/// Unknown (unloaded) cells are the palette entry "?".
pub fn keyframe(n: u64, world: &dyn BlockView, center: BlockPos, radius: i32, down: i32, up: i32, final_: bool) -> String {
    let lo_y = (center.y - down).max(world.min_y());
    let hi_y = (center.y + up).min(world.max_y() - 1);
    let origin = BlockPos { x: center.x - radius, y: lo_y, z: center.z - radius };
    let size = [2 * radius + 1, (hi_y - lo_y + 1).max(0), 2 * radius + 1];
    let mut palette: Vec<String> = Vec::new();
    let mut cells = String::new();
    let mut run: Option<(usize, u32)> = None;
    let flush = |cells: &mut String, run: (usize, u32)| {
        if !cells.is_empty() {
            cells.push(',');
        }
        if run.1 == 1 {
            let _ = write!(cells, "{}", run.0);
        } else {
            let _ = write!(cells, "{}*{}", run.0, run.1);
        }
    };
    for y in 0..size[1] {
        for z in 0..size[2] {
            for x in 0..size[0] {
                let p = BlockPos { x: origin.x + x, y: origin.y + y, z: origin.z + z };
                let id = world.block(p).map(|b| b.id).unwrap_or_else(|| "?".into());
                let idx = match palette.iter().position(|q| *q == id) {
                    Some(i) => i,
                    None => {
                        palette.push(id);
                        palette.len() - 1
                    }
                };
                run = match run {
                    Some((i, c)) if i == idx => Some((i, c + 1)),
                    Some(r) => {
                        flush(&mut cells, r);
                        Some((idx, 1))
                    }
                    None => Some((idx, 1)),
                };
            }
        }
    }
    if let Some(r) = run {
        flush(&mut cells, r);
    }
    let mut o = format!(
        "{{\"t\":\"k\",\"n\":{n},\"final\":{final_},\"origin\":[{},{},{}],\"size\":[{},{},{}],\"palette\":[",
        origin.x, origin.y, origin.z, size[0], size[1], size[2]
    );
    for (i, id) in palette.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        quoted(&mut o, id);
    }
    let _ = write!(o, "],\"cells\":\"{cells}\"}}");
    o
}

/// Expand a keyframe's `cells` back into palette indices (for tests and tools).
pub fn decode_cells(cells: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in cells.split(',').filter(|p| !p.is_empty()) {
        let (idx, count) = part.split_once('*').unwrap_or((part, "1"));
        let (Ok(idx), Ok(count)) = (idx.parse::<usize>(), count.parse::<usize>()) else { continue };
        out.extend(std::iter::repeat_n(idx, count));
    }
    out
}

/// `YYYYmmdd-HHMMSS` (UTC) for a wall-clock time in milliseconds, for folder names.
pub fn stamp(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, mi, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = (secs / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// A reason made safe for a folder name.
pub fn slug(reason: &str) -> String {
    let s: String = reason
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .take(40)
        .collect();
    if s.is_empty() { "manual".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{classify, BlockInfo};
    use crate::geom::Vec3;

    struct Flat;
    impl BlockView for Flat {
        fn block(&self, p: BlockPos) -> Option<BlockInfo> {
            Some(classify(if p.y < 64 { "stone" } else { "air" }))
        }
    }

    fn snap(tick: u64) -> Snapshot {
        Snapshot { tick, in_world: true, dimension: "minecraft:overworld".into(), pos: Vec3 { x: 0.5, y: 64.0, z: 0.5 }, health: 20.0, ..Snapshot::default() }
    }

    #[test]
    fn window_is_bounded_by_ticks_and_keeps_recent_lines() {
        let mut r = Recorder::new();
        let c = Controls::idle();
        for t in 0..(WINDOW_TICKS + 500) {
            r.record(&snap(t), &c, ("idle", "idle", None), std::iter::empty(), false, &Flat);
        }
        let first = r.first_seq().unwrap();
        assert_eq!(r.seq + 1 - first, WINDOW_TICKS, "exactly the window is kept");
        // Baselines survive pruning: the window's first keyframe period has inventory and context.
        let lines = r.lines();
        assert!(lines.iter().take(400).any(|l| l.contains("\"t\":\"inv\"")), "inventory baseline near the start");
        assert!(lines.iter().take(400).any(|l| l.contains("\"t\":\"ctx\"")), "context baseline near the start");

        assert!(r.bytes() < 4 << 20, "{} bytes", r.bytes());
        assert!(r.lines().iter().all(|l| Json::parse(l).is_ok()));
    }

    #[test]
    fn death_triggers_once_and_respects_cooldown() {
        let mut r = Recorder::new();
        let c = Controls::idle();
        let mut s = snap(1);
        r.record(&s, &c, ("idle", "idle", None), std::iter::empty(), false, &Flat);
        s.dead = true;
        for t in 2..20 {
            s.tick = t;
            r.record(&s, &c, ("idle", "idle", None), std::iter::empty(), false, &Flat);
        }
        assert_eq!(r.triggers.len(), 1);
        assert_eq!(r.triggers[0].0, "death");
    }

    #[test]
    fn failures_but_not_completions_or_campaign_missions_trigger() {
        let fail = Json::obj().with("phase", "timeout").with("complete", false);
        let done = Json::obj().with("phase", "completed").with("complete", true);
        assert_eq!(failure("campaign_ended", &fail, true).as_deref(), Some("campaign-timeout"));
        assert_eq!(failure("campaign_ended", &done, false), None);
        assert_eq!(failure("mission_ended", &fail, true), None);
        assert_eq!(failure("mission_ended", &fail, false).as_deref(), Some("mission-timeout"));
        assert_eq!(failure("campaign_ended", &Json::obj().with("phase", "cancelled"), false), None);
    }

    #[test]
    fn keyframe_round_trips() {
        let line = keyframe(1, &Flat, BlockPos { x: 0, y: 64, z: 0 }, 2, 2, 1, true);
        let j = Json::parse(&line).unwrap();
        let palette: Vec<&str> = j.get("palette").unwrap().as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        let cells = decode_cells(j.s("cells").unwrap());
        assert_eq!(cells.len(), 5 * 4 * 5);
        // Lowest two layers (y 62, 63) are stone, the rest air.
        assert!(cells[..50].iter().all(|&i| palette[i] == "stone"));
        assert!(cells[50..].iter().all(|&i| palette[i] == "air"));
    }

    #[test]
    fn stamp_formats_utc() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_797_545_683_000), "20261217-221443");
        assert_eq!(slug("campaign-no route!"), "campaign-no-route-");
    }
}
