//! MineAgent for Horizon: the native client mod.
//!
//! Every client tick the adapter reads the local player, nearby entities and blocks through the
//! client host, hands a `Snapshot` to the brain (`mineagent-core`), and applies the brain's
//! `Controls` with vanilla inputs only: key mappings (`set_mapping_down` / `click_mapping`),
//! `set_local_rotation`, `select_hotbar_slot`, inventory-menu clicks and chat. The server sees an
//! ordinary client.
//!
//! Control: a Unix socket per game instance at
//! `$XDG_RUNTIME_DIR/horizon-mineagent/<instance>.sock` (JSON lines:
//! `{"id":1,"tool":"baritone.goto","arguments":{...}}` → `{"id":1,"result":{...}}`), with a
//! registry file `<instance>.json` beside it. The `mineagent-horizon` MCP server finds instances
//! through those files.

mod incident;
mod tick_cache;
use tick_cache::TickCache;
use mineagent_core::blocks::{classify, BlockInfo, BlockView};
use mineagent_core::brain::Brain;
use mineagent_core::geom::{BlockPos, Vec3};
use mineagent_core::snapshot::{Action, ChatLine, Controls, Crosshair, EntityInfo, InvOp, Item, MenuView, RecipeInfo, Snapshot};
use mineagent_core::Json;
use mod_api::{BlockState, ClientChatReceivedEvent, ClientHost, ClientPacketEvent, ClientTickPreEvent, Flow, GuiRenderPostEvent, Hooks, KeyConflictContext, KeyRegistration, Registrar, RegistrationContext, Identifier, ItemStack, LevelRef, MenuClick, MouseButton, ServerboundPlayPacket, SwapWith};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Client reads the mod API answers only on servers, copied in each client tick by the `feed`
/// mixin (`src/mixins/feed.rs`, a HEAD mixin on the client tick's window lead): the local
/// inventory by `Inventory` slot number (0–35 main, 36–39 feet to head, 40 off hand) and the
/// health of every mob the client tracks, by network id.
pub mod feed {
    use std::collections::HashMap;
    use std::sync::Mutex;

    // Pinned Horizon item_sync::from_network stores even a damage-only
    // update in StackData.wire. StackData equality omits that field, so
    // also check its raw patch in case an unknown component was not decoded.
    pub fn plain_wear(damage: u32, default_data: bool, wire: Option<&[u8]>) -> bool {
        if !default_data { return false; }
        let Some(bytes) = wire else { return true; };
        // horizon-protocol 26.3 reads one add, no removals, DAMAGE (3),
        // then a length-prefixed VarInt. Wood and stone need at most two bytes.
        match bytes {
            [1, 0, 3, 1, n] => damage < 128 && u32::from(*n) == damage,
            [1, 0, 3, 2, lo, hi] => (128..16384).contains(&damage)
                && *lo == (damage as u8 | 0x80) && *hi == (damage >> 7) as u8,
            _ => false,
        }
    }

    #[derive(Default, Clone)]
    pub struct Feed {
        /// Slot, item ID, count, damage and whether the stack has no extra components.
        pub slots: Vec<(u32, String, u32, u32, bool)>,
        pub selected: u32,
        /// Network id → (health, in its death animation, species-specific flag).
        pub mob_health: HashMap<u32, (f32, bool, bool, bool)>,
        pub dragon_id: Option<u32>,
        pub breath: Option<Breath>,
        pub crystals: Vec<(u32,[f64;3])>,
        pub eyes: Vec<(u32, [f64; 3], [f64; 3])>,
        pub players: Vec<(u32,u128,String)>,
        pub frame: Option<PlayerFrame>,
        /// Bumped on every publish, so a reader can tell a live feed from a stale one.
        pub serial: u64,
    }

    #[derive(Clone)]
    pub struct PlayerFrame {
        pub sneaking: bool,
        pub hurt_time: u32,
        pub difficulty: u8,
        pub absorption: f32,
        pub integrated: bool,
        pub fleet_lab: bool,
        pub dragon_phase: Option<u8>,
        /// Visible area effects only, with no owner, damage or victim data.
        pub clouds: Vec<(u32, [f64; 3], f32)>,
        pub dimension: String,
        pub day_time: i64,
        pub can_sleep_now: bool,
        pub sleeping_head: Option<[i32; 3]>,
        pub mounted: Option<u32>,
        pub boats: Vec<Boat>,
    }

    #[derive(Clone)]
    pub struct Boat {
        pub empty: bool,
        pub id: u32,
        pub kind: String,
        pub position: [f64; 3],
        pub velocity: [f64; 3],
        pub yaw: f32,
    }

    /// The local player's air, fluid and motion state, which the mod API reads only on servers.
    #[derive(Clone, Copy, Debug)]
    pub struct Breath {
        pub air: i32,
        pub gliding: bool,
        pub eye_in_water: bool,
        pub in_water: bool,
        pub fire_ticks: i32,
        pub in_lava: bool,
        pub on_ground: bool,
        pub velocity: [f64; 3],
        pub fall_distance: f64,
    }

    // The tick lead and the native hook both run on the client game thread.
    // A client_frame or the adapter snapshot's tick is not evidence of an
    // advancing world tick. Keep the unmodified values used by ctl state.
    pub struct CourseFrame {
        pub tick: u64,
        pub position: [f64; 3],
        pub velocity: [f64; 3],
        pub health: f32,
        pub grounded: bool,
        pub effects: bool,
    }

    thread_local! {
        static COURSE: std::cell::RefCell<Option<Vec<CourseFrame>>> = const { std::cell::RefCell::new(None) };
    }

    pub fn course_sample(read: impl FnOnce() -> Option<CourseFrame>) {
        COURSE.with_borrow_mut(|slot| {
            let Some(frames) = slot else { return };
            // Fail closed on lost scope, overflow or abandoned capture.
            if frames.len() < 64 && let Some(frame) = read() {
                frames.push(frame);
            } else {
                *slot = None;
            }
        });
    }

    pub(super) fn course(action: &str) -> Option<Vec<super::Json>> {
        COURSE.with_borrow_mut(|slot| match action {
            "start" => {
                *slot = Some(Vec::new());
                Some(Vec::new())
            }
            "read" => Some(slot.as_mut()?.drain(..).map(|f| {
                super::Json::obj().with("tick", f.tick).with("position", f.position)
                    .with("velocity", f.velocity).with("health", f.health)
                    .with("on_ground", f.grounded).with("effects", f.effects)
            }).collect()),
            _ => {
                *slot = None;
                None
            }
        })
    }

    static FEED: Mutex<Option<Feed>> = Mutex::new(None);

    /// Called by the mixin helper on the game thread.
    pub fn publish(slots: Vec<(u32, String, u32, u32, bool)>, selected: u32, mobs: Vec<(u32, f32, bool, bool, bool)>, breath: Option<Breath>, crystals:Vec<(u32,[f64;3])>, players:Vec<(u32,u128,String)>, dragon_id:Option<u32>, eyes: Vec<(u32, [f64; 3], [f64; 3])>, frame: Option<PlayerFrame>) {
        let mut g = FEED.lock().unwrap_or_else(|e| e.into_inner());
        let serial = g.as_ref().map(|f| f.serial + 1).unwrap_or(1);
        *g = Some(Feed { slots, selected, dragon_id, mob_health: mobs.into_iter().map(|(id, hp, dying, flag, using)| (id, (hp, dying, flag, using))).collect(), breath, crystals, players, serial, eyes, frame });
    }

    pub fn read() -> Option<Feed> {
        FEED.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn serial() -> u64 {
        FEED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |f| f.serial)
    }
}

const ENTITY_RADIUS: f64 = 48.0;
/// Cells around the player re-read after an authoritative block packet (reach plus margin).
const UPDATE_RADIUS: i32 = 5;

struct Request {
    tool: String,
    args: Json,
    reply: Sender<Json>,
}

#[derive(Default)]
struct Mod {
    state: Mutex<Option<State>>,
    overlay: Mutex<Overlay>,
    speed: Mutex<incident::Speed>,
    /// The incident key was pressed; saved on the next tick.
    save_key: std::sync::atomic::AtomicBool,
}

/// The in-game debug overlay: toggled with the `debug_overlay` key mapping (F8 by default,
/// rebindable under Options > Controls > MineAgent) or the `mineagent.debug_overlay` socket tool.
/// World lines and the activity label are refreshed once per client tick.
#[derive(Default)]
struct Overlay {
    enabled: bool,
    title: String,
    strokes: Vec<mod_api::WorldLine>,
    /// Diagnostics: bound-key presses heard and toggles made.
    presses: u64,
}

const MOD_ID: &str = "mineagent";
const OVERLAY_KEY: &str = "debug_overlay";
const SPEED_UP_KEY: &str = "speed_up";
const SPEED_DOWN_KEY: &str = "speed_down";
const SPEED_RESET_KEY: &str = "speed_reset";
const INCIDENT_KEY: &str = "save_incident";
const MOD_KEYS: [&str; 5] = [OVERLAY_KEY, SPEED_UP_KEY, SPEED_DOWN_KEY, SPEED_RESET_KEY, INCIDENT_KEY];

// Exactly one sequence number per completed adapter pass, including
// repeated game tick numbers. Serialize context only on record changes
// and overruns. Keep a single copy when several metrics peak together.
#[derive(Default)]
struct TickTiming {
    last: [u64; 3],
    peaks: [u64; 3],
    completed: u64,
    slow: u64,
    peak_seq: [u64; 3],
    slow_seq: u64,
    records: Vec<(u64, Json)>,
}

impl TickTiming {
    fn observe(&mut self, snapshot: u64, brain: u64, elapsed: Duration, context: impl FnOnce() -> Json) {
        self.completed += 1;
        self.last = [snapshot, brain, elapsed.as_micros() as u64];
        let mut capture = false;
        for i in 0..3 {
            if self.completed == 1 || self.last[i] > self.peaks[i] {
                self.peaks[i] = self.last[i];
                self.peak_seq[i] = self.completed;
                capture = true;
            }
        }
        if elapsed > Duration::from_millis(50) {
            self.slow += 1;
            self.slow_seq = self.completed;
            capture = true;
        }
        if capture {
            let detail = context().with("sequence", self.completed)
                .with("snapshotUs", self.last[0]).with("brainUs", self.last[1]).with("tickUs", self.last[2]);
            self.records.retain(|(seq, _)| self.peak_seq.contains(seq) || self.slow_seq == *seq);
            self.records.push((self.completed, detail));
        }
    }

    fn detail(&self) -> Json {
        Json::obj().with("completedTicks", self.completed).with("ticksOver50ms", self.slow)
            .with("peakSnapshotSequence", self.peak_seq[0])
            .with("peakBrainSequence", self.peak_seq[1])
            .with("peakTickSequence", self.peak_seq[2])
            .with("lastOver50msSequence", self.slow_seq)
            .with("contexts", self.records.iter().map(|(_, row)| row.clone()).collect::<Vec<_>>())
    }
}

struct State {
    brain: Brain,
    requests: Receiver<Request>,
    /// Wall-clock milliseconds when the mod started: snapshot time is monotonic but dated, so
    /// event and trace timestamps are real times rather than 1970.
    wall0: u64,
    chat_in: Vec<ChatLine>,
    /// A block_update / section_blocks_update packet arrived since the last tick.
    pkt_update: bool,
    /// A block_changed_ack arrived since the last tick.
    pkt_ack: bool,
    /// Cell states around the player as of the last tick.
    known: HashMap<BlockPos, BlockState>,
    /// Cells changed by client prediction, waiting for the server's acknowledgement.
    pending: HashMap<BlockPos, u64>,
    info_cache: RefCell<HashMap<BlockState, BlockInfo>>,
    tick_cache: TickCache<BlockState>,
    /// Keys the mod holds down (released when the brain goes idle).
    held: HashMap<&'static str, bool>,
    // Last tick and lifetime high-water marks for each client-thread phase.
    timing: TickTiming,
    fullbright_pending: bool,
    last_controls: String,
    use_clicks: u64,
    click_ys: Vec<f64>,
    recipe_epoch: Option<mod_api::WorldEpoch>,
    action_errors: Vec<String>,
    inv_menu: Option<mod_api::MenuRef>,
    inv_queue: VecDeque<InvOp>,
    /// New inventory requests wait until the feed reaches this publish.
    inv_settle_serial: u64,
    frame_serial: u64,
    opened_inventory: bool,
    fall_start_y: Option<f64>,
    was_active: bool,
    last: Option<Snapshot>,
    /// Flight recorder: the last 5 minutes, saved as an incident on death or failure.
    recorder: mineagent_core::blackbox::Recorder,
    /// Chat commands (speed changes) and an action-bar line waiting for a mutable host.
    pending_cmds: Vec<String>,
    pending_bar: Option<String>,
    /// The bot's clock: real time scaled by the confirmed game speed (see `incident::Speed`).
    clock_ms: f64,
    clock_last: Instant,
    clock_game_time: bool,
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("horizon-mineagent")
}

fn instance_name() -> String {
    for key in ["MINEAGENT_INSTANCE", "INST_ID"] {
        if let Ok(v) = std::env::var(key) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    std::env::current_dir()
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "horizon".into())
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

/// Accept socket connections; each line is a request answered on the game thread.
fn serve(listener: UnixListener, tx: Sender<Request>) {
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let tx = tx.clone();
        std::thread::spawn(move || handle(conn, tx));
    }
}

fn handle(conn: UnixStream, tx: Sender<Request>) {
    let Ok(mut out) = conn.try_clone() else { return };
    let reader = BufReader::new(conn);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match Json::parse(&line) {
            Err(e) => Json::obj().with("error", Json::obj().with("code", "invalid_json").with("message", e)),
            Ok(req) => {
                let id = req.get("id").cloned().unwrap_or(Json::Null);
                let tool = req.s("tool").unwrap_or("").to_string();
                let args = req.get("arguments").cloned().unwrap_or(Json::obj());
                let (rtx, rrx) = mpsc::channel();
                let result = if tx.send(Request { tool, args, reply: rtx }).is_err() {
                    Json::obj().with("error", "game_stopped")
                } else {
                    rrx.recv_timeout(Duration::from_secs(15)).unwrap_or_else(|_| Json::obj().with("error", "game_timeout").with("message", "The game did not tick within 15 s"))
                };
                Json::obj().with("id", id).with("result", result)
            }
        };
        if writeln!(out, "{reply}").is_err() {
            return;
        }
    }
}

impl State {
    fn start() -> Option<State> {
        let instance = sanitize(&instance_name());
        let dir = runtime_dir();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let sock = dir.join(format!("{instance}.sock"));
        // A live socket means another game already plays this instance: don't steal it.
        if UnixStream::connect(&sock).is_ok() {
            eprintln!("mineagent: {} is in use; control socket not started", sock.display());
            return None;
        }
        let _ = std::fs::remove_file(&sock);
        let listener = match UnixListener::bind(&sock) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("mineagent: cannot bind {}: {e}", sock.display());
                return None;
            }
        };
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("mineagent-socket".into()).spawn(move || serve(listener, tx)).ok()?;
        let epoch = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
        let mut brain = Brain::new(&instance, epoch);
        // Trust and persisted goal from the instance's own folder.
        if let Ok(text) = std::fs::read_to_string(config_path()) {
            if let Ok(j) = Json::parse(&text) {
                brain.trust = mineagent_core::chat::TrustConfig::from_json(&j);
            }
        }
        if let Ok(text) = std::fs::read_to_string(goal_path()) {
            if let Ok(j) = Json::parse(&text) {
                brain.goals = mineagent_core::agent::goals::Goals::from_json(&j);
            }
        }
        let registry = Json::obj()
            .with("instance", instance.as_str())
            .with("socket", sock.to_string_lossy().as_ref())
            .with("pid", std::process::id())
            .with("gameDir", game_dir().to_string_lossy().as_ref())
            .with("version", mineagent_core::brain::VERSION);
        let _ = std::fs::write(dir.join(format!("{instance}.json")), registry.to_string());
        eprintln!("mineagent: control socket {}", sock.display());
        Some(State {
            brain,
            requests: rx,
            wall0: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            chat_in: Vec::new(),
            pkt_update: false,
            pkt_ack: false,
            known: HashMap::new(),
            pending: HashMap::new(),
            info_cache: RefCell::new(HashMap::new()),
            tick_cache: TickCache::default(),
            held: HashMap::new(),
            timing: TickTiming::default(),
            fullbright_pending: std::env::var_os("MINEAGENT_FULLBRIGHT").as_deref() != Some(std::ffi::OsStr::new("0")),
            last_controls: String::new(),
            use_clicks: 0,
            click_ys: Vec::new(),
            recipe_epoch: None,
            action_errors: Vec::new(),
            inv_menu: None,
            inv_queue: VecDeque::new(),
            inv_settle_serial: 0,
            frame_serial: 0,
            opened_inventory: false,
            fall_start_y: None,
            was_active: false,
            last: None,
            recorder: Default::default(),
            pending_cmds: Vec::new(),
            pending_bar: None,
            clock_ms: 0.0,
            clock_last: Instant::now(),
            clock_game_time: false,
        })
    }
}

/// `text` cut with an ellipsis to fit `max` GUI pixels.
fn fit_text(width: impl Fn(&str) -> f32, text: &str, max: f32) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() && width(&out) + 6.0 > max {
        out.pop();
    }
    out.push('…');
    out
}

/// The overlay's current binding as Controls names it (`key.keyboard.f8`).
fn host_key_name(host: &dyn ClientHost) -> String {
    host.mod_key(MOD_ID, OVERLAY_KEY).map(|(k, _)| k).unwrap_or_else(|| "unbound".into())
}

/// Game commands for MineAgent itself (game speed): through this game's Horizon control socket
/// when it has one (console rights: works in single player without cheats), else as chat.
fn run_commands(host: &mut dyn ClientHost, cmds: Vec<String>) {
    let socket = runtime_dir().join(format!("{}.control.sock", sanitize(&instance_name())));
    if cmds.is_empty() || incident::control_commands(&socket, cmds.clone()) {
        return;
    }
    for cmd in cmds {
        if let Err(e) = host.send_chat(&cmd) {
            eprintln!("mineagent: {cmd} refused: {e}");
        }
    }
}

fn game_dir() -> PathBuf {
    std::env::var_os("INST_DIR").map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_default()
}
fn config_path() -> PathBuf {
    game_dir().join("config").join("mineagent.json")
}
fn goal_path() -> PathBuf {
    game_dir().join("config").join("mineagent-goal.json")
}

/// Save the flight recorder as an incident folder. Gathers the status and a final keyframe here
/// (a few milliseconds, once); writing and compressing happen on a background thread.
#[allow(clippy::too_many_arguments)]
fn save_incident(brain: &mut Brain, rec: &mut mineagent_core::blackbox::Recorder, timing: Json, speed: Json,
    s: &Snapshot, world: &HostWorld, reason: &str, detail: Json, note: Option<&str>) -> Json {
    use mineagent_core::blackbox as bb;
    let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let gd = game_dir();
    let run = incident::manifest(&gd);
    let folder = if s.integrated { incident::world_folder(&gd, &run) } else { None };
    let mut call = |tool: &str, args: Json| brain.call(tool, &args, s, world);
    let state = call("game.get_state", Json::obj().with("entities", true));
    let campaign = call("agent.campaign_status", Json::obj());
    let status = Json::obj()
        .with("campaign", campaign.clone())
        .with("mission", call("agent.mission_status", Json::obj()))
        .with("goal", call("agent.goal_get", Json::obj()))
        .with("survival", call("agent.survival_status", Json::obj()))
        .with("navigation", call("baritone.get_status", Json::obj()))
        .with("combat", call("combat.get_status", Json::obj()));
    let trace = call("agent.trace_tail", Json::obj().with("limit", 200));
    let events: Vec<(String, Json)> = {
        let all = &brain.events.events;
        all.iter().skip(all.len().saturating_sub(25)).map(|e| (e.kind.clone(), e.data.clone())).collect()
    };
    let mut lines = rec.lines();
    if s.in_world {
        lines.push(bb::keyframe(rec.seq, world, s.feet(), 12, 6, 6, true));
    }
    let root = incident::incidents_dir(&gd);
    let base = format!("{}-{}", bb::stamp(wall), bb::slug(reason));
    let mut dir = root.join(&base);
    let mut k = 2;
    while dir.exists() {
        dir = root.join(format!("{base}-{k}"));
        k += 1;
    }
    let saved_at = mineagent_core::agent::iso(wall);
    let build = incident::build_info();
    let recorded = rec.first_seq().map(|f| rec.seq + 1 - f).unwrap_or(0);
    let summary = Json::obj()
        .with("format", "mineagent-incident/1")
        .with("reason", reason)
        .with("detail", detail)
        .with("note", note.map(Json::from).unwrap_or(Json::Null))
        .with("savedAt", saved_at.as_str())
        .with("instance", brain.instance.as_str())
        .with("gameDir", gd.to_string_lossy().as_ref())
        .with("build", build.clone())
        .with("run", run.clone())
        .with("world", Json::obj()
            .with("integrated", s.integrated).with("dimension", s.dimension.as_str())
            .with("difficulty", s.difficulty as u32).with("dayTime", s.day_time.map(Json::from).unwrap_or(Json::Null))
            .with("player", s.player_name.as_str()).with("uuid", s.player_uuid.as_str())
            .with("folder", folder.as_ref().map(|f| Json::from(f.to_string_lossy().as_ref())).unwrap_or(Json::Null)))
        .with("speed", speed)
        .with("state", state.clone())
        .with("status", status)
        .with("trace", trace)
        .with("recorder", Json::obj()
            .with("windowTicks", bb::WINDOW_TICKS).with("recordedTicks", recorded)
            .with("lines", lines.len()).with("bytesInMemory", rec.bytes())
            .with("clock", "ms fields are the bot's clock: real milliseconds at normal speed, game time (50 per client tick) while sped up or slowed down"))
        .with("timing", timing)
        .with("timelineFormat", bb::FORMAT);
    let readme = incident::readme(&incident::ReadmeFacts {
        reason, saved_at: &saved_at, instance: &brain.instance, build: &build, run: &run, state: &state,
        campaign: &campaign, events, recorded_ticks: recorded, world_folder: folder.as_deref(),
    });
    let level_dat = folder.as_ref().map(|f| f.join("level.dat")).filter(|p| p.exists());
    let path = dir.to_string_lossy().into_owned();
    incident::write_async(incident::Draft { dir, summary, readme, lines, level_dat });
    rec.mark_saved();
    Json::obj().with("saved", path).with("reason", reason).with("recordedTicks", recorded)
}

/// The client's displayed level, as a `BlockView`.
struct HostWorld<'a> {
    host: &'a dyn ClientHost,
    level: Option<LevelRef>,
    cache: &'a RefCell<HashMap<BlockState, BlockInfo>>,
    states: Option<&'a TickCache<BlockState>>,
}

impl HostWorld<'_> {
    fn state(&self, p: BlockPos) -> Option<BlockState> {
        let fetch = || self.level?.block_state(self.host, [p.x, p.y, p.z]);
        match self.states {
            Some(cache) => cache.read(p, fetch),
            None => fetch(),
        }
    }
}

impl BlockView for HostWorld<'_> {
    fn state_string(&self, p:BlockPos) -> Option<String> {
        let state = self.state(p)?;
        self.host.block_state_string(state)
    }
    fn block(&self, p: BlockPos) -> Option<BlockInfo> {
        let state = self.state(p)?;
        if let Some(info) = self.cache.borrow().get(&state) {
            return Some(info.clone());
        }
        let name = self.host.block_state_string(state)?;
        let info = classify(&name);
        self.cache.borrow_mut().insert(state, info.clone());
        Some(info)
    }
}

fn feed_item(id: &str, count: u32, damage: u32, plain: bool) -> Item {
    let mut item = Item::new(id, count);
    item.damage = damage;
    item.plain_stack = plain;
    item.plain_pick &= plain;
    item.plain_tool &= plain;
    item
}

fn item_of(host: &dyn ClientHost, stack: &ItemStack) -> Item {
    let id = stack.item().id(host);
    let mut item = Item::new(&id, stack.count());
    item.damage = stack.damage();
    item.plain_stack = stack.components().is_none() && !stack.provenance_flagged();
    item.plain_tool &= item.plain_stack;
    item.plain_pick &= item.plain_stack;
    if item.max_damage == 0 {
        item.max_damage = mineagent_core::inventory::default_max_damage(&id);
    }
    item
}

fn menu_view(host: &dyn ClientHost, kind: Option<String>) -> Option<MenuView> {
    let menu = host.screen_menu()?;
    // MenuRef::kind is server-only. ScreenIdentity omits the type for the player's own grid.
    let kind = kind.unwrap_or_else(|| "inventory".into());
    let count = menu.slot_count(host)?;
    let container = if kind == "inventory" { 9 } else { count.checked_sub(36)? };
    let stack = |item: ItemStack| item_of(host, &item);
    let mut slots = Vec::with_capacity(count);
    for i in 0..count {
        slots.push(menu.slot(host, i)?.map(stack));
    }
    Some(MenuView { kind, slots, container, carried: menu.carried(host)?.map(stack) })
}

fn crafting_recipes(host: &dyn ClientHost) -> Arc<Vec<RecipeInfo>> {
    let recipes = host.recipes_of_type("minecraft:crafting");
    Arc::new(recipes.iter().filter_map(|r| {
        // Dynamic crafting rules have no fixed output. The SDK expands tags and omits
        // blank pattern cells, so repeated ingredients still consume one item per cell.
        let result = r.results.first()?;
        let pattern = r.json.get("pattern").and_then(|p| p.as_array());
        let height = pattern.map_or(0, |rows| rows.len() as u8);
        let width = pattern.and_then(|rows| rows.first()).and_then(|row| row.as_str())
            .map_or(0, |row| row.chars().count() as u8);
        Some(RecipeInfo {
            id: r.id.clone(),
            result: result.item().id(host).to_string(),
            result_count: result.count(),
            ingredients: r.ingredients.iter().map(|i| {
                let mut options: Vec<_> = i.items.iter().cloned().collect();
                options.sort_unstable();
                options
            }).collect(),
            width,
            height,
        })
    }).collect())
}

// The client tick lead publishes once per step. Ignore repeated samples and
// dimension transitions so stale data cannot confirm a dismount or wake-up.
fn observe_player_frame(s: &mut Snapshot, f: &feed::Feed, serial: &mut u64) {
    if f.serial <= *serial { return; }
    *serial = f.serial;
    let Some(frame) = f.frame.as_ref().filter(|r| !s.dimension.is_empty() && r.dimension == s.dimension) else {
        return;
    };
    s.sneaking = frame.sneaking;
    s.hurt_time = frame.hurt_time;
    s.difficulty = frame.difficulty;
    if frame.absorption.is_finite() && frame.absorption >= 0. {
        s.absorption = frame.absorption;
    }
    s.integrated = frame.integrated;
    s.fleet_lab = frame.integrated && frame.fleet_lab;
    if s.integrated && s.dimension == "minecraft:the_end" {
        s.dragon_phase = frame.dragon_phase.filter(|p| *p <= 10);
    }
    s.day_time = Some(frame.day_time.rem_euclid(24_000) as u32);
    s.can_sleep_now = Some(frame.can_sleep_now);
    s.sleeping_head = frame.sleeping_head.map(|[x, y, z]| BlockPos::new(x, y, z));
    for boat in &frame.boats {
        let Ok(id) = i32::try_from(boat.id) else { continue };
        let pos = Vec3::from_arr(boat.position);
        let vel = Vec3::from_arr(boat.velocity);
        if !pos.is_finite() || !vel.is_finite() || pos.distance(s.pos) > ENTITY_RADIUS { continue; }
        // Prefer the current SDK pose when both channels name this hull.
        // Ignore an old feed id already reused by a different entity.
        if let Some(e) = s.entities.iter_mut().find(|e| e.id == id) {
            if e.kind.is_empty() || matches!(e.kind.as_str(), "minecraft:boat" | "minecraft:chest_boat") {
                e.kind.clone_from(&boat.kind);
            }
            if e.kind != boat.kind { continue; }
            if e.width <= 0. { e.width = 1.375; }
            if e.height <= 0. { e.height = 0.5625; }
        } else {
            // Vanilla AbstractBoat dimensions apply to all wood and raft variants.
            s.entities.push(EntityInfo {
                id, uuid: id.to_string(), kind: boat.kind.clone(), pos, vel,
                width: 1.375, height: 0.5625, alive: true, ..Default::default()
            });
        }
        if boat.empty && frame.mounted != Some(boat.id) && s.entity(id).is_some_and(|e| e.alive) {
            s.empty_boat_ids.push(id);
        }
        if frame.mounted == Some(boat.id) {
            s.vehicle = Some(boat.kind.clone());
            s.vehicle_yaw = boat.yaw.is_finite().then_some(boat.yaw);
        }
    }
    if let Some(mounted) = frame.mounted {
        let Ok(id) = i32::try_from(mounted) else { return };
        s.vehicle_id = Some(id);
        if s.vehicle.is_none() {
            s.vehicle = s.entity(id).map(|e| e.kind.clone()).filter(|kind| !kind.is_empty());
        }
        // A passenger update can precede the tracked entity. Do not infer
        // an empty seat or borrow the identity of the nearest boat.
        if s.vehicle.is_none() { return; }
    }
    s.vehicle_observed = true;
}

// The pinned client entity list omits clouds. Merge after tracked entities
// and players, so an older cloud can never shadow an authoritative handle.
// integrated is set only for a fresh matching player frame on this tick.
fn observe_end_clouds(s: &mut Snapshot, f: &feed::Feed, local_id: u32) {
    if !s.integrated || s.dimension != "minecraft:the_end" || !s.pos.is_finite() { return; }
    let Some(frame) = f.frame.as_ref().filter(|v| v.integrated && v.dimension == s.dimension) else { return };
    for &(raw, xyz, radius) in &frame.clouds {
        let Ok(id) = i32::try_from(raw) else { continue };
        let pos = Vec3::from_arr(xyz);
        if id <= 0 || raw == local_id || !pos.is_finite() || pos.distance(s.pos) > ENTITY_RADIUS
            || !radius.is_finite() || radius <= 0. || radius > 32.
            || frame.mounted == Some(raw) || f.players.iter().any(|p| p.0 == raw)
            || f.dragon_id.is_some_and(|root| root > 0 && raw >= root && raw - root <= 8)
            || s.entity(id).is_some()
        { continue; }
        // Not a combat target. Keep the target UUID, health and hostility unset.
        s.entities.push(EntityInfo {
            id, kind: "minecraft:area_effect_cloud".into(), pos,
            width: 2. * f64::from(radius), height: 0.5, alive: true,
            ..Default::default()
        });
    }
}

// The local hurt animation lasts several ticks. Report a loss only once,
// independent of that timer. Absorption expiring alone is not a hit.
fn observed_damage(prev: &Snapshot, now: &Snapshot) -> f32 {
    if !prev.in_world || !now.in_world || prev.dead || prev.dimension != now.dimension
        || now.dimension.is_empty() || now.player_uuid.is_empty() || prev.player_uuid != now.player_uuid
        || prev.tick.checked_add(1) != Some(now.tick)
        || ![prev.health, prev.absorption, now.health, now.absorption].into_iter()
            .all(|v| v.is_finite() && v >= 0.)
    {
        return 0.;
    }
    let absorbed = if now.hurt_time > 0 { (prev.absorption - now.absorption).max(0.) } else { 0. };
    (prev.health - now.health + absorbed).max(0.)
}

fn snapshot(st: &mut State, host: &mut dyn ClientHost) -> Snapshot {
    // The bot's clock. At normal speed it is real time, as it always was. At any other speed it
    // is game time, 50 ms per client tick: with the client paced to the server's rate, every
    // brain timer then counts the same game ticks it would at 1x, so a 2x run plays the same.
    let now = Instant::now();
    st.clock_ms += if st.clock_game_time { 50.0 } else { now.duration_since(st.clock_last).as_secs_f64() * 1000.0 };
    st.clock_last = now;
    let mut s = Snapshot { millis: st.wall0 + st.clock_ms as u64, max_air: 300, eye_height: 1.62, ..Snapshot::default() };
    s.tick = st.last.as_ref().map(|l| l.tick + 1).unwrap_or(0);
    s.action_errors = std::mem::take(&mut st.action_errors);
    let current = host.current_screen();
    let screen = current.as_ref().map(|sc| sc.id.clone());
    s.screen_open = screen.is_some();
    s.screen = screen.clone();
    let Some(player) = host.local_player() else {
        st.frame_serial = feed::serial();
        return s;
    };
    let me = player.entity();
    let Some(pos) = me.position(host) else {
        st.frame_serial = feed::serial();
        return s;
    };
    s.in_world = true;
    if st.recipe_epoch != Some(me.epoch()) { st.frame_serial = feed::serial(); }
    s.menu = menu_view(host, current.and_then(|sc| sc.menu));
    s.inventory_pending = st.opened_inventory || !st.inv_queue.is_empty()
        || feed::serial() < st.inv_settle_serial;
    s.recipes = st.last.as_ref().filter(|l| st.recipe_epoch == Some(me.epoch()) && !l.recipes.is_empty())
        .map(|l| Arc::clone(&l.recipes)).unwrap_or_else(|| crafting_recipes(host));
    st.recipe_epoch = Some(me.epoch());
    s.crosshair = match host.crosshair_target() {
        Some(mod_api::CrosshairTarget::Block { pos, hit, .. }) => Some(Crosshair::Block {
            pos: BlockPos::new(pos.x, pos.y, pos.z), face: hit.face,
        }),
        Some(mod_api::CrosshairTarget::Entity { entity, .. }) => Some(Crosshair::Entity { id: entity.id() as i32 }),
        _ => None,
    };
    s.pos = Vec3::from_arr(pos);
    s.vel = me.velocity(host).map(Vec3::from_arr).unwrap_or_default();
    if let Some([yaw, pitch]) = me.rotation(host) {
        s.yaw = yaw;
        s.pitch = pitch;
    }
    s.eye_height = me.eye_height(host).unwrap_or(1.62);
    s.on_ground = me.on_ground(host).unwrap_or(false);
    s.in_water = me.is_in_water(host).unwrap_or(false);
    s.in_lava = me.is_in_lava(host).unwrap_or(false);
    s.eye_in_water = matches!(me.eye_fluid(host), Some(Some(ref f)) if f.contains("water"));
    s.on_fire = me.fire_ticks(host).unwrap_or(0) > 0 && !s.in_water;
    s.air = me.air_supply(host).unwrap_or(300);
    s.sprinting = me.is_sprinting(host).unwrap_or(false);
    s.player_name = player.name(host).or_else(|| me.name(host)).unwrap_or_default();
    s.player_uuid = format!("{:032x}", player.uuid());
    s.dimension = player.dimension(host).map(|d| d.to_string()).unwrap_or_default();
    if let Some(living) = host.living(me) {
        s.health = living.health(host).unwrap_or(20.0);
        s.max_health = living.max_health(host).unwrap_or(20.0);
        s.absorption = living.absorption(host).unwrap_or(0.0);
        s.gliding = living.is_gliding(host).unwrap_or(false);
        s.blocking = living.is_blocking(host).unwrap_or(false);
        // The active hand is available on the client. The remaining-use
        // timer can be absent even when the shield is actively blocking.
        s.using_item = living.used_item_hand(host).is_some();
        s.attacker = living.last_attacker(host).map(|e| e.id() as i32);
    }
    s.dead = s.health <= 0.0 || screen.as_deref() == Some("death");
    // Horizon reports "dead" on the vanilla death screen. Keep the campaign
    // gate strict when the player is alive or a different menu is open.
    if s.health <= 0.0 && screen.as_deref() == Some("dead") {
        s.screen = Some("death".into());
    }
    if let Some(food) = player.food(host) {
        s.food = food.level.max(0) as u32;
        s.saturation = food.saturation;
    }
    s.creative = player.is_creative(host).unwrap_or(false);
    s.selected = player.selected_slot(host).unwrap_or(0) as u8;
    s.attack_strength = host.local_attack_strength_scale(0.0).unwrap_or(1.0);
    s.attack_delay = host.local_attack_strength_delay().unwrap_or(12.5);
    s.inventory = vec![None; 41];
    // `inventory_slots` is a server read (None on a client), so the slots come from the feed
    // mixin; the server read stays as a fallback for a game where the mixin did not apply.
    let fed = feed::read();
    if let Some(f) = &fed {
        for (i, id, count, damage, plain) in &f.slots {
            if (*i as usize) < 41 {
                s.inventory[*i as usize] = Some(feed_item(id, *count, *damage, *plain));
            }
        }
        s.selected = f.selected as u8;
        // The SDK's air read is server-only and its fallback of 300 hid drowning entirely.
        if let Some(b) = f.breath {
            s.air = b.air;
            s.gliding = b.gliding;
            s.eye_in_water = b.eye_in_water;
            s.in_water = b.in_water;
            s.on_fire = b.fire_ticks > 0 && !s.in_water;
            s.in_lava = b.in_lava;
            s.on_ground = b.on_ground;
            s.vel = Vec3::from_arr(b.velocity);
        }
    } else if let Some(slots) = player.inventory_slots(host) {
        for (i, stack) in slots {
            if (i as usize) < 41 {
                s.inventory[i as usize] = Some(item_of(host, &stack));
            }
        }
    }
    s.entity_reach = 3.0;
    s.block_reach = 4.5;
    // The client's entity on_ground read can be false for the local player while it stands:
    // also accept resting vertical velocity with a collision box right under the feet.
    if !s.on_ground && s.vel.y <= 0.0 && s.vel.y > -0.1 {
        if let Some(level) = player.level(host) {
            let world = HostWorld { host, level: Some(level), cache: &st.info_cache, states: None };
            for (dx, dz) in [(-0.29, -0.29), (-0.29, 0.29), (0.29, -0.29), (0.29, 0.29)] {
                let below = Vec3::new(s.pos.x + dx, s.pos.y - 0.05, s.pos.z + dz).block();
                if let Some(b) = world.block(below) {
                    let top = below.y as f64 + b.collision.min(1.0) as f64;
                    if b.collision > 0.0 && (s.pos.y - top).abs() < 0.06 {
                        s.on_ground = true;
                    }
                }
            }
        }
    }
    // Fall distance, tracked from the highest point since last on ground / in water.
    if s.on_ground || s.in_water || s.in_lava {
        st.fall_start_y = None;
    } else {
        let top = st.fall_start_y.get_or_insert(s.pos.y);
        if s.pos.y > *top {
            *top = s.pos.y;
        }
        s.fall_distance = (*top - s.pos.y).max(0.0) as f32;
    }
    if let Some(b) = fed.as_ref().and_then(|f| f.breath) {
        s.fall_distance = s.fall_distance.max(b.fall_distance as f32);
    }
    // Entities.
    if let Some(level) = player.level(host) {
        let r = ENTITY_RADIUS;
        let min = [s.pos.x - r, s.pos.y - r, s.pos.z - r];
        let max = [s.pos.x + r, s.pos.y + r, s.pos.z + r];
        for e in level.entities_in(host, min, max).unwrap_or_default() {
            if e.id() == me.id() {
                continue;
            }
            let Some(p) = e.position(host) else { continue };
            let kind = e.kind(host).map(|k| k.id(host)).unwrap_or_default();
            let mut info = EntityInfo { id: e.id() as i32, kind: kind.clone(), pos: Vec3::from_arr(p), alive: true, ..EntityInfo::default() };
            info.vel = e.velocity(host).map(Vec3::from_arr).unwrap_or_default();
            // The SDK supplies no reliable velocity for multipart hits.
            // Derive short-horizon lead from consecutive client positions.
            if kind == "minecraft:ender_dragon"
                && let Some(prev) = st.last.as_ref().filter(|p| p.dimension == s.dimension)
                && let Some(part) = prev.entity(info.id).filter(|p| p.kind == kind)
                && let Some(dt @ 1..=3) = s.tick.checked_sub(prev.tick)
            {
                let v = info.pos.sub(part.pos).scale(1. / dt as f64);
                if v.is_finite() && v.length() < 2. {
                    info.vel = v.scale(0.75).add(part.vel.scale(0.25));
                }
            }
            if let Some([w, h]) = e.dimensions(host) {
                info.width = w;
                info.height = h;
            }
            info.name = e.name(host);
            info.is_player = kind == "minecraft:player";
            info.hostile = host.entity_type_is_enemy(&kind)
                && !(kind == "minecraft:enderman" && matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end"));
            // Entity UUIDs are a server read in this SDK; the client names entities by network id.
            info.uuid = format!("{}", e.id());
            if let Some(living) = host.living(e) {
                info.health = living.health(host);
                info.alive = living.alive(host).unwrap_or(true);
                info.blocking = living.is_blocking(host).unwrap_or(false);
            }
            // `living.health` is a server read for other entities: the feed has the client's copy
            // of every tracked mob's health and death animation, which is how a kill is observed.
            if let Some((hp, dying, flag, using)) = fed.as_ref().and_then(|f| f.mob_health.get(&(e.id() as u32)).copied()) {
                // Client living metadata exposes active use, not a shot timer.
                info.using_item = Some(using);
                // Enderman DATA_CREEPY is the client's visible anger flag.
                // Do not mistake a neutral bystander for the source of breath damage.
                if kind == "minecraft:enderman" && matches!(s.dimension.as_str(), "the_end" | "minecraft:the_end") {
                    info.hostile = flag;
                }
                if info.health.is_none() {
                    info.health = Some(hp);
                }
                if dying || hp <= 0.0 {
                    info.alive = false;
                    info.health = Some(info.health.unwrap_or(0.0).min(0.0));
                }
            }
            s.entities.push(info);
        }
        if let Some(feed)=fed.as_ref() {
            observe_player_frame(&mut s, feed, &mut st.frame_serial);
            if let Some(root) = feed.dragon_id.filter(|id| *id != 0 && *id <= i32::MAX as u32 - 8) {
                track_dragon_parts(&mut s.entities, root as i32);
            }
            let crystal_radius = match s.dimension.as_str() {
                "minecraft:the_end" | "the_end" => 86.0,
                _ => ENTITY_RADIUS,
            };
            for &(id,xyz) in &feed.crystals {
                let pos=Vec3::from_arr(xyz);
                if id!=0 && pos.distance(s.pos)<=crystal_radius && s.entity(id as i32).is_none() {
                    s.entities.push(EntityInfo{id:id as i32,uuid:id.to_string(),kind:"minecraft:end_crystal".into(),pos,width:2.,height:2.,alive:true,..Default::default()});
                }
            }
            for &(id, xyz, velocity) in &feed.eyes {
                let pos = Vec3::from_arr(xyz);
                let vel = Vec3::from_arr(velocity);
                if id > 0 && id <= i32::MAX as u32 && pos.is_finite() && vel.is_finite()
                    && pos.distance(s.pos) <= ENTITY_RADIUS && s.entity(id as i32).is_none()
                {
                    s.entities.push(EntityInfo {
                        id: id as i32, uuid: id.to_string(), kind: "minecraft:eye_of_ender".into(),
                        pos, vel, width: 0.25, height: 0.25, alive: true, ..Default::default()
                    });
                }
            }
            for (id,uuid,name) in &feed.players {
                let uid=format!("{uuid:032x}");
                s.players.push((uid.clone(),name.clone()));
                if let Some(e)=s.entities.iter_mut().find(|e|e.id==*id as i32) {
                    e.uuid=uid;
                    e.name=Some(name.clone());
                    e.is_player=true;
                }
            }
            observe_end_clouds(&mut s, feed, me.id());
        }
        // Block updates. Cells near the player are compared with last tick's states. A change
        // that comes with a block_update / section_blocks_update packet is the server's and is
        // reported. A change with no such packet is the client's own prediction (a break or a
        // placement): it waits until a later block_changed_ack, when the client has replaced
        // its predictions with the server's states, and only then is reported. First reads of a
        // cell (joining, walking into range) only seed the baseline.
        let update = std::mem::take(&mut st.pkt_update);
        let ack = std::mem::take(&mut st.pkt_ack);
        let f = s.pos.block();
        let mut now_known = HashMap::with_capacity(st.known.len());
        for dy in -UPDATE_RADIUS..=UPDATE_RADIUS {
            for dz in -UPDATE_RADIUS..=UPDATE_RADIUS {
                for dx in -UPDATE_RADIUS..=UPDATE_RADIUS {
                    let p = f.offset(dx, dy, dz);
                    let Some(state) = level.block_state(host, [p.x, p.y, p.z]) else { continue };
                    if let Some(old) = st.known.get(&p) {
                        if *old != state {
                            if update && !st.pending.contains_key(&p) {
                                if let Some(name) = host.block_state_string(state) {
                                    s.block_updates.push((p, name));
                                }
                            } else {
                                st.pending.entry(p).or_insert(s.tick);
                            }
                        }
                    }
                    now_known.insert(p, state);
                }
            }
        }
        st.known = now_known;
        if ack {
            // Predictions from earlier ticks are resolved by now; same-tick ones wait.
            let tick = s.tick;
            let resolved: Vec<BlockPos> = st.pending.iter().filter(|(_, t)| **t < tick).map(|(p, _)| *p).collect();
            for p in resolved {
                st.pending.remove(&p);
                if let Some(state) = level.block_state(host, [p.x, p.y, p.z]) {
                    if let Some(name) = host.block_state_string(state) {
                        s.block_updates.push((p, name));
                    }
                }
            }
        }
        // Forget predictions that left the area or never got an answer.
        let tick = s.tick;
        st.pending.retain(|p, t| tick - *t < 200 && p.dist_sqr(f) <= (UPDATE_RADIUS as i64 + 2).pow(2) * 3);
    } else {
        st.frame_serial = feed::serial();
    }
    if s.attacker.is_none() {
        s.attacker = inferred_attacker(&s, st.last.as_ref()).or_else(|| {
            nether_enderman_attacker(&s, st.last.as_ref()?, fed.as_ref()?)
        });
    }
    s.chat = std::mem::take(&mut st.chat_in);
    s
}

// The Nether uses static enemy types for route avoidance. Never infer a
// hit from those flags. DATA_CREEPY alone can also mean anger at another
// entity. Require an isolated melee hit and recheck the client anger bit
// on every frame while preserving contact through shield blocks.
fn nether_enderman_attacker(s: &Snapshot, last: &Snapshot, feed: &feed::Feed) -> Option<i32> {
    if !s.in_world || !last.in_world || !s.integrated || !last.integrated || s.dead || last.dead || s.creative
        || !s.pos.is_finite() || !matches!(s.dimension.as_str(), "minecraft:the_nether" | "the_nether")
        || last.dimension != s.dimension || last.tick.checked_add(1) != Some(s.tick)
        || s.in_lava || s.on_fire || s.air <= 0
        || s.players.iter().any(|(id, _)| id.is_empty() || !id.eq_ignore_ascii_case(&s.player_uuid))
    { return None; }
    let mut candidate = None;
    for e in &s.entities {
        if e.is_player || e.short_kind() == "player" { return None; }
        if !e.alive || e.pos.distance_sqr(s.pos) > 12. * 12. { continue; }
        if e.short_kind() != "enderman" {
            if e.hostile || e.fuse_lit || e.targeting_me
                || matches!(e.short_kind(), "arrow" | "spectral_arrow" | "fireball" | "small_fireball" | "trident")
            { return None; }
            continue;
        }
        if !feed.mob_health.get(&(e.id as u32)).is_some_and(|&(hp, dying, angry, _)|
            hp > 0. && !dying && angry) { continue; }
        if candidate.is_some() || e.custom_named || e.tamed || !e.hostile || e.uuid.is_empty()
            || !e.pos.is_finite() || e.pos.distance_sqr(s.pos) > 4.5 * 4.5
        { return None; }
        let prev = last.entity(e.id)?;
        if prev.uuid != e.uuid || !prev.alive || prev.short_kind() != "enderman" { return None; }
        let hit = s.hurt_time > 0 && s.health < last.health - 0.01 && last.fall_distance < 3.
            && !last.in_lava && !last.on_fire
            && e.pos.distance_sqr(s.pos) <= 3.25 * 3.25;
        if hit || last.attacker == Some(e.id) { candidate = Some(e.id); }
        else { return None; }
    }
    candidate
}

// The server may withhold last_attacker. Never let unrelated damage turn
// a neutral bystander into ten seconds of automatic retaliation.
fn inferred_attacker(s: &Snapshot, previous: Option<&Snapshot>) -> Option<i32> {
    let last = previous?;
    if !s.in_world || !last.in_world || last.dimension != s.dimension || last.dead || s.dead
        || s.in_lava || s.on_fire || s.air <= 0 || !(last.fall_distance < 3.0 && s.health < last.health - 0.01)
    {
        return None;
    }
    let near = |max: f64, ranged: bool| {
        s.entities.iter()
            .filter(|e| s.automatic_threat(e) && e.short_kind() != "ender_dragon")
            .filter(|e| !ranged || matches!(e.short_kind(),
                "skeleton" | "stray" | "bogged" | "pillager" | "blaze" | "ghast" | "witch" | "drowned"))
            .map(|e| (e.pos.distance(s.pos), e.id))
            .filter(|(d, _)| *d <= max)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    };
    near(4.5, false).or_else(|| near(16.0, true))
}

// Only the eight actual dragon parts are pickable. The much larger root
// hitbox otherwise occludes its own head and triggers an escape as if
// several separate mobs had surrounded the player.
fn track_dragon_parts(entities: &mut Vec<EntityInfo>, root: i32) {
    let dragon = |e: &EntityInfo| e.short_kind() == "ender_dragon" && !e.is_player;
    if !entities.iter().any(|e| dragon(e) && e.id == root + 1) {
        return;
    }
    entities.retain(|e| !(dragon(e) && e.id == root));
    let mut first = None;
    let mut head = None;
    for (index, e) in entities.iter_mut().enumerate() {
        if dragon(e) && (root + 1..=root + 8).contains(&e.id) {
            first.get_or_insert(index);
            e.hostile = e.id == root + 1;
            if e.hostile {
                head = Some(index);
            }
        }
    }
    if let (Some(a), Some(b)) = (first, head) {
        entities.swap(a, b);
    }
}

#[test]
fn dragon_parts_keep_real_boxes_and_only_one_threat() {
    let mut entities: Vec<_> = (225..=233).rev()
        .map(|id| EntityInfo { id, kind: "minecraft:ender_dragon".into(), hostile:true, ..Default::default() }).collect();
    entities.push(EntityInfo { id:12, kind:"minecraft:zombie".into(), hostile:true, ..Default::default() });
    track_dragon_parts(&mut entities, 225);
    assert_eq!(entities[0].id, 226);
    assert_eq!(entities.len(), 9);
    assert_eq!(entities.iter().filter(|e| e.hostile).count(), 2);
    assert!(!entities.iter().any(|e| e.id == 225));
}

/// Player inventory indices are stable, but each open menu has its own slot numbering.
fn menu_slot(view: &MenuView, index: usize) -> Option<usize> {
    let inventory = view.kind == "inventory";
    let main = view.container;
    match index {
        0..=8 => Some(main + 27 + index),
        9..=35 => Some(main + (index - 9)),
        36..=39 if inventory => Some(8 - (index - 36)),
        40 if inventory => Some(45),
        _ => None,
    }
}

fn set_key(st: &mut State, host: &mut dyn ClientHost, key: &'static str, down: bool) {
    let was = st.held.get(key).copied().unwrap_or(false);
    if was != down {
        let _ = host.set_mapping_down(key, down);
        st.held.insert(key, down);
    }
}

fn release_all(st: &mut State, host: &mut dyn ClientHost) {
    let keys: Vec<&'static str> = st.held.iter().filter(|(_, d)| **d).map(|(k, _)| *k).collect();
    for k in keys {
        let _ = host.set_mapping_down(k, false);
        st.held.insert(k, false);
    }
}

fn apply(st: &mut State, host: &mut dyn ClientHost, c: &Controls, s: &Snapshot) {
    // Chat and respawn work in any state.
    for line in &c.chat {
        if let Err(e) = host.send_chat(line) {
            eprintln!("mineagent: chat refused: {e}");
        }
    }
    if c.respawn && s.dead {
        // ServerboundClientCommand PERFORM_RESPAWN (action 0), as the death screen sends it.
        if let Ok(id) = Identifier::parse("minecraft:client_command") {
            let _ = host.send_packet(ServerboundPlayPacket::new(id, vec![0]));
        }
    }
    for action in &c.actions {
        let result = match action {
            Action::OpenInventory => {
                st.opened_inventory = false; // The workshop owns this screen until CloseScreen.
                host.open_inventory().then_some(()).ok_or_else(|| "open_inventory: refused".to_owned())
            }
            Action::CloseScreen => {
                st.opened_inventory = false;
                st.inv_queue.clear();
                host.close_screen().then_some(()).ok_or_else(|| "close_screen: refused".to_owned())
            }
            Action::PlaceRecipe { recipe, all } => {
                // Book numbers are server-specific and can change on any unlock or reload.
                host.recipe_book_ids(recipe).first().copied()
                    .ok_or_else(|| format!("place_recipe: {recipe} is absent from the recipe book"))
                    .and_then(|id| host.place_recipe(id, *all).map_err(|e| format!("place_recipe: {recipe}: {e}")))
            }
        };
        if let Err(e) = result {
            st.action_errors.push(e);
        }
    }
    // Controllers re-request a move every tick until they see it done, and a queued move takes
    // a tick or two (open the screen, click). Taking requests only once the queue is empty and
    // the feed shows the last click keeps a duplicate swap from undoing the first one.
    let settled = feed::serial() >= st.inv_settle_serial;
    if st.inv_queue.is_empty() && (settled || c.inventory.len()>1) && !c.inventory.is_empty() {
        st.inv_menu = host.screen_menu();
        st.inv_queue.extend(c.inventory.iter().cloned());
    }
    if !st.inv_queue.is_empty() || !c.inventory.is_empty() {
        if !st.inv_queue.is_empty() && settled {
            if c.actions.is_empty() {
                run_inventory(st, host, s.menu.as_ref());
            } else {
                // An earlier action may have opened or closed the screen this tick.
                let view = menu_view(host, host.current_screen().and_then(|sc| sc.menu));
                run_inventory(st, host, view.as_ref());
            }
        }
        release_all(st, host);
        return;
    }
    if st.opened_inventory {
        if st.inv_menu.is_none() || host.screen_menu() == st.inv_menu {
            host.close_screen();
        }
        st.opened_inventory = false;
        release_all(st, host);
        return;
    }
    // Closing a screen resets key mappings to the physical keyboard, so keys recorded as held
    // may be up in the game: forget them and press again what this tick wants down.
    if st.last.as_ref().is_some_and(|l| l.screen.is_some()) && s.screen.is_none() {
        st.held.clear();
    }
    if !c.active {
        if st.was_active {
            release_all(st, host);
            st.was_active = false;
        }
        return;
    }
    st.was_active = true;
    if let (Some(yaw), Some(pitch)) = (c.yaw.or(Some(s.yaw)), c.pitch.or(Some(s.pitch))) {
        if c.yaw.is_some() || c.pitch.is_some() {
            let _ = host.set_local_rotation(yaw, pitch);
        }
    }
    if let Some(slot) = c.select {
        if slot != s.selected {
            let _ = host.select_hotbar_slot(slot);
        }
    }
    set_key(st, host, "key.forward", c.forward > 0.3);
    set_key(st, host, "key.back", c.forward < -0.3);
    set_key(st, host, "key.left", c.strafe > 0.3);
    set_key(st, host, "key.right", c.strafe < -0.3);
    set_key(st, host, "key.jump", c.jump);
    set_key(st, host, "key.sneak", c.sneak);
    set_key(st, host, "key.sprint", c.sprint);
    set_key(st, host, "key.attack", c.attack_hold);
    set_key(st, host, "key.use", c.use_hold);
    if c.attack_click {
        let _ = host.click_mapping("key.attack");
    }
    if c.use_click {
        let _ = host.click_mapping("key.use");
    }
}

/// Raw menu clicks belong to the original window. Only inventory-index operations
/// may open the player's screen on demand.
fn run_inventory(st: &mut State, host: &mut dyn ClientHost, view: Option<&MenuView>) {
    let current = host.screen_menu();
    if st.inv_menu.is_some() && st.inv_menu != current {
        st.inv_queue.clear();
        st.opened_inventory = false;
        st.action_errors.push("inventory: menu changed".into());
        return;
    }
    if matches!(st.inv_queue.front(), Some(InvOp::Close)) {
        st.inv_queue.pop_front();
        if host.current_screen().is_some() && !host.close_screen() {
            st.action_errors.push("close_screen: refused".into());
        }
        st.opened_inventory = false;
        st.inv_menu = None;
        return;
    }
    let (Some(menu), Some(view)) = (current, view) else {
        if !matches!(st.inv_queue.front(), Some(InvOp::QuickMoveMenu { .. } | InvOp::ClickMenu { .. }))
            && host.current_screen().is_none() && !st.opened_inventory && host.open_inventory()
        {
            st.opened_inventory = true;
            st.inv_menu = host.screen_menu();
            return;
        }
        st.inv_queue.clear();
        st.action_errors.push("inventory: no supported menu".into());
        return;
    };
    if st.opened_inventory && view.kind != "inventory" {
        st.opened_inventory = false;
        st.inv_queue.clear();
        st.action_errors.push("inventory: expected the player inventory".into());
        return;
    }
    st.inv_menu = Some(menu);
    let Some(op) = st.inv_queue.pop_front() else { return };
    let click = match op {
        InvOp::Swap { index, hotbar } => menu_slot(view, index).map(|slot| MenuClick::Swap {
            slot, with: if hotbar == 40 { SwapWith::Offhand } else { SwapWith::Hotbar(hotbar) },
        }),
        InvOp::QuickMove { index } => menu_slot(view, index).map(|slot| MenuClick::QuickMove { slot }),
        InvOp::QuickMoveMenu { slot } => Some(MenuClick::QuickMove { slot }),
        InvOp::ClickMenu { slot, right } => Some(MenuClick::Pickup {
            slot: Some(slot), button: if right { MouseButton::Right } else { MouseButton::Left },
        }),
        InvOp::Throw { index, all } => menu_slot(view, index).map(|slot| MenuClick::Throw { slot, whole_stack: all }),
        InvOp::Close => unreachable!("handled before requiring a menu"),
    };
    if !click.is_some_and(|click| menu.click(host, &[click])) {
        st.inv_queue.clear();
        st.action_errors.push("inventory: click refused".into());
    }
    // Without a feed (the mixin did not apply) there is nothing to wait for.
    let serial = feed::serial();
    st.inv_settle_serial = if serial == 0 { 0 } else { serial + 2 };
}

impl Mod {
    /// Change the game speed now (keys, chat command, launch manifest): sends the `/tick`
    /// commands and shows the new speed in the action bar.
    fn speed_now(&self, host: &mut dyn ClientHost, args: &Json) {
        let (cmds, label) = match self.speed.lock() {
            Ok(mut sp) => match sp.change(args) {
                Ok((cmds, _)) => (cmds, sp.label()),
                Err(e) => (Vec::new(), format!("MineAgent: {e}")),
            },
            Err(_) => return,
        };
        run_commands(host, cmds);
        let _ = host.show_action_bar(mod_api::Text::literal(label));
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let mut guard = self.state.lock().ok()?;
        if guard.is_none() {
            *guard = Some(State::start()?);
        }
        guard.as_mut().map(f)
    }
}

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        r.register_key_mapping(
            KeyRegistration::new(OVERLAY_KEY, "key.keyboard.f8")
                .label("MineAgent debug overlay")
                .category("MineAgent")
                .context(KeyConflictContext::InGame),
        );
        for (name, key, label) in [
            (SPEED_UP_KEY, "key.keyboard.right.bracket", "MineAgent: faster game (tick rate up)"),
            (SPEED_DOWN_KEY, "key.keyboard.left.bracket", "MineAgent: slower game (tick rate down)"),
            (SPEED_RESET_KEY, "key.keyboard.backslash", "MineAgent: normal game speed"),
            (INCIDENT_KEY, "key.keyboard.f9", "MineAgent: save the last 5 minutes (incident)"),
        ] {
            r.register_key_mapping(
                KeyRegistration::new(name, key).label(label).category("MineAgent").context(KeyConflictContext::InGame),
            );
        }
    }

    fn register_client_commands(&self, _: &mut dyn ClientHost, event: &mut mod_api::RegisterClientCommandsEvent<'_>) {
        event.commands.push(mod_api::Command::new("mineagent-overlay"));
        event.commands.push(mod_api::Command::new("mineagent-speed"));
        event.commands.push(mod_api::Command::new("mineagent-incident"));
    }

    /// `/mineagent-overlay` toggles the debug overlay from chat, for keyboards where F8 is taken.
    /// `/mineagent-speed up|down|reset|freeze|unfreeze|step [N]|sprint [N]|<rate>|x<multiplier>`
    /// changes the game speed; `/mineagent-incident [note]` saves the flight recorder now.
    fn command(&self, host: &mut dyn ClientHost, event: &mut mod_api::CommandEvent<'_>) -> Flow {
        let line = event.command.trim();
        let (head, rest) = line.split_once(' ').map(|(h, r)| (h, r.trim())).unwrap_or((line, ""));
        if head == "mineagent-speed" {
            let mut words = rest.split_whitespace();
            let first = words.next().unwrap_or("query");
            let args = if let Some(m) = first.strip_prefix('x').and_then(|m| m.parse::<f64>().ok()) {
                Json::obj().with("multiplier", m)
            } else if let Ok(r) = first.parse::<f64>() {
                Json::obj().with("rate", r)
            } else {
                let mut a = Json::obj().with("action", first);
                if let Some(n) = words.next().and_then(|n| n.parse::<i64>().ok()) {
                    a.set("ticks", n);
                }
                a
            };
            self.speed_now(host, &args);
            return Flow::Cancel;
        }
        if head == "mineagent-incident" {
            self.save_key.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = host.show_action_bar(mod_api::Text::literal("MineAgent: saving the last 5 minutes..."));
            return Flow::Cancel;
        }
        if line != "mineagent-overlay" {
            return Flow::Continue;
        }
        if let Ok(mut o) = self.overlay.lock() {
            o.enabled = !o.enabled;
            o.strokes.clear(); o.title.clear();
        }
        Flow::Cancel
    }

    fn input_key(&self, host: &mut dyn ClientHost, event: &mut mod_api::InputKeyEvent<'_>) {
        if event.action != mod_api::KeyAction::Press || !host.playing() {
            return;
        }
        let hit = |name: &str| {
            host.mod_key(MOD_ID, name)
                .is_some_and(|(bound, modifiers)| event.key == bound && event.modifiers & modifiers.bits == modifiers.bits)
        };
        let speed = if hit(SPEED_UP_KEY) {
            Some("up")
        } else if hit(SPEED_DOWN_KEY) {
            Some("down")
        } else if hit(SPEED_RESET_KEY) {
            Some("reset")
        } else {
            None
        };
        let save = hit(INCIDENT_KEY);
        let overlay = hit(OVERLAY_KEY);
        if let Some(action) = speed {
            self.speed_now(host, &Json::obj().with("action", action));
            return;
        }
        if save {
            self.save_key.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = host.show_action_bar(mod_api::Text::literal("MineAgent: saving the last 5 minutes..."));
            return;
        }
        if !overlay {
            return;
        }
        if let Ok(mut o) = self.overlay.lock() {
            o.presses += 1;
            o.enabled = !o.enabled;
            o.strokes.clear(); o.title.clear();
        }
    }

    /// Fast-forward: pace the client's ticks to the server's confirmed `/tick rate`, above 20
    /// too (vanilla keeps a client at 20 a second), so the player and the world speed up together.
    fn tick_target_millis(&self, _: &dyn ClientHost, event: &mut mod_api::TickTargetMillisEvent) {
        if let Ok(sp) = self.speed.try_lock()
            && let Some(ms) = sp.client_tick_millis()
        {
            event.millis = ms;
        }
    }

    fn render_level_stage(&self, _: &dyn ClientHost, event: &mut mod_api::RenderLevelStageEvent<'_>) {
        if event.stage != mod_api::RenderLevelStage::AfterLevel { return; }
        if let Ok(o) = self.overlay.try_lock() {
            if o.enabled && !o.strokes.is_empty() {
                let _ = event.draw.lines(&o.strokes);
            }
        }
    }

    fn gui_render_post(&self, _host: &dyn ClientHost, event: &mut GuiRenderPostEvent<'_>) {
        if event.gui_hidden { return; }
        let Ok(o) = self.overlay.try_lock() else { return };
        if !o.enabled || o.title.is_empty() { return; }
        let draw = &mut event.batch;
        let [w, _] = draw.size();
        if w < 64. { return; }
        let title = fit_text(|x| draw.text_width(x), &o.title, (w * 0.4).min(180.));
        let width = draw.text_width(&title) + 12.;
        let x = w - width - 5.;
        draw.fill([x, 5., width, 15.], 0xBE091821);
        draw.fill([x, 5., 2., 15.], if title.starts_with('!') {0xFFFF6975} else {0xFF49DFED});
        draw.text(&title, [x + 6., 9.], 0xFFF3FFFF, true);
    }

    fn client_disconnecting(&self, _host: &dyn ClientHost, _event: &mut mod_api::ClientDisconnectingEvent) {
        if let Ok(mut sp) = self.speed.lock() {
            *sp = incident::Speed::default();
        }
        self.with_state(|st| {
            let _ = feed::course("stop");
            st.brain.stop_all("world_left");
            st.inv_queue.clear();
            st.inv_menu = None;
            st.opened_inventory = false;
            st.last = None;
            st.frame_serial = feed::serial();
        });
    }

    fn client_tick_pre(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        // The toggle itself happens in `input_key`, which hears the window's and the control
        // socket's keys alike; drain the mapping's clicks so none pile up.
        for key in MOD_KEYS {
            while host.consume_click(MOD_ID, key) {}
        }
        self.with_state(|st| {
            let tick_start = Instant::now();
            st.clock_game_time = self.speed.lock().map(|sp| !sp.normal()).unwrap_or(false);
            let prior_epoch = st.recipe_epoch;
            let mut s = snapshot(st, host);
            if prior_epoch.is_some() && prior_epoch == st.recipe_epoch && let Some(prev) = &st.last {
                s.damage_taken = observed_damage(prev, &s);
            }
            // Use Horizon's video switch once per client. Respect manual changes
            // after joining and leave remote server policy to the host.
            if st.fullbright_pending && s.in_world && s.integrated {
                st.fullbright_pending = false;
                if !host.fullbright() {
                    let _ = host.set_fullbright(true);
                }
            }
            // A launch speed from `mineagent play --speed`, once per world join.
            if s.in_world && s.integrated {
                let rate = match self.speed.lock() {
                    Ok(mut sp) if !sp.manifest_applied => {
                        sp.manifest_applied = true;
                        incident::manifest(&game_dir()).f("tickRate").filter(|r| (r - 20.0).abs() > 0.01)
                    }
                    _ => None,
                };
                if let Some(r) = rate {
                    self.speed_now(host, &Json::obj().with("rate", r));
                }
            }
            let snapshot_us = tick_start.elapsed().as_micros() as u64;
            if let Ok(mut o) = self.overlay.lock() {
                if o.enabled {
                    let (title, strokes) = st.brain.visual_plan(&s);
                    o.title = title;
                    o.strokes.clear();
                    o.strokes.extend(strokes.into_iter().map(|(a, b, color, width)|
                        mod_api::WorldLine::new(a, b, color, width, mod_api::WorldDepth::Tested)));
                } else {
                    o.strokes.clear();
                    o.title.clear();
                }
            }
            if !s.in_world || prior_epoch != st.recipe_epoch {
                let _ = feed::course("stop");
            }
            // Chat lines first (they may start or stop work), then tool calls, then the tick.
            let level = host.local_player().and_then(|p| p.level(host));
            let brain_us;
            let before;
            let mut requests = 0u32;
            let controls = {
                let world = HostWorld { host, level, cache: &st.info_cache, states: None };
                for line in s.chat.clone() {
                    st.brain.on_chat(&line, &world);
                }
                while let Ok(req) = st.requests.try_recv() {
                    requests += 1;
                    if req.tool == "mineagent.debug_overlay" {
                        // {"enabled": true|false} sets it; no argument toggles. Returns the rows shown.
                        let r = match self.overlay.lock() {
                            Ok(mut o) => {
                                o.enabled = req.args.b("enabled").unwrap_or(!o.enabled);
                                o.strokes.clear(); o.title.clear();
                                Json::obj().with("enabled", o.enabled).with("key", host_key_name(world.host)).with("keyPresses", o.presses)
                            }
                            Err(_) => Json::obj().with("error", "overlay_unavailable"),
                        };
                        let _ = req.reply.send(r);
                        continue;
                    }
                    if req.tool == "mineagent.game_speed" {
                        let r = match self.speed.lock() {
                            Ok(mut sp) => match sp.change(&req.args) {
                                Ok((cmds, status)) => {
                                    if !cmds.is_empty() {
                                        st.pending_bar = Some(sp.label());
                                    }
                                    let sent = Json::from(cmds.clone());
                                    st.pending_cmds.extend(cmds);
                                    status.with("sent", sent).with("inWorld", s.in_world).with("integrated", s.integrated)
                                }
                                Err(e) => Json::obj().with("error", "invalid_arguments").with("message", e),
                            },
                            Err(_) => Json::obj().with("error", "speed_unavailable"),
                        };
                        let _ = req.reply.send(r);
                        continue;
                    }
                    if req.tool == "mineagent.incident_save" {
                        let reason = mineagent_core::blackbox::slug(req.args.s("reason").unwrap_or("manual"));
                        let speed = self.speed.lock().map(|sp| sp.status()).unwrap_or_default();
                        let r = save_incident(&mut st.brain, &mut st.recorder, st.timing.detail(), speed, &s, &world, &reason,
                            Json::obj().with("source", "tool"), req.args.s("note"));
                        st.pending_bar = Some(format!("MineAgent: incident saved ({reason})"));
                        let _ = req.reply.send(r);
                        continue;
                    }
                    if req.tool == "mineagent.recorder_status" {
                        let rec = &st.recorder;
                        let gd = game_dir();
                        let r = Json::obj()
                            .with("recordedTicks", rec.first_seq().map(|f| rec.seq + 1 - f).unwrap_or(0))
                            .with("windowTicks", mineagent_core::blackbox::WINDOW_TICKS)
                            .with("lines", rec.len()).with("bytesInMemory", rec.bytes())
                            .with("incidentsSaved", rec.incidents_saved)
                            .with("incidentsDir", incident::incidents_dir(&gd).to_string_lossy().as_ref())
                            .with("recent", incident::list(&gd, req.args.i("limit").unwrap_or(10).clamp(1, 100) as usize))
                            .with("build", incident::build_info())
                            .with("speed", self.speed.lock().map(|sp| sp.status()).unwrap_or_default());
                        let _ = req.reply.send(r);
                        continue;
                    }
                    let mut r = st.brain.call(&req.tool, &req.args, &s, &world);
                    if matches!(req.tool.as_str(),"agent.stop"|"agent.campaign_cancel"|"agent.mission_cancel") || req.tool=="agent.job_cancel" && r.s("state")==Some("cancelled") {
                        st.inv_queue.clear();
                        st.inv_menu=None;
                        st.inv_settle_serial=0;
                    }
                    if req.tool == "mineagent.bridge_status" {
                        if let Some(action) = req.args.s("course")
                            && s.in_world
                            && matches!(st.brain.instance.as_str(), "mineagent-qa" | "mineagent-lab-2" | "mineagent-lab-3" | "mineagent-lab-4" | "mineagent-lab-5")
                        {
                            r.set("course", feed::course(action));
                        }
                        let held: Vec<&str> = st.held.iter().filter(|(_, d)| **d).map(|(k, _)| *k).collect();
                        r.set("adapter", Json::obj().with("held", held.join(",")).with("fullbright", world.host.fullbright())
                            .with("snapshotUs", st.timing.last[0]).with("brainUs", st.timing.last[1]).with("tickUs", st.timing.last[2])
                            .with("peakSnapshotUs", st.timing.peaks[0]).with("peakBrainUs", st.timing.peaks[1]).with("peakTickUs", st.timing.peaks[2])
                            .with("timingDetail", st.timing.detail())
                            .with("sneaking", s.sneaking).with("hurtTime", s.hurt_time)
                            .with("damageTaken", s.damage_taken).with("difficulty", s.difficulty as u32)
                            .with("vehicleObserved", s.vehicle_observed).with("vehicle", s.vehicle.clone())
                            .with("vehicleId", s.vehicle_id).with("vehicleYaw", s.vehicle_yaw)
                            .with("lastControls", st.last_controls.as_str()).with("invQueue", st.inv_queue.len()).with("useClicks", st.use_clicks).with("clickYs", format!("{:.2?}", st.click_ys)).with(
                            "motion",
                            format!("velY={:.2} fall={:.1} ground={} lava={} water={} fire={} air={}", s.vel.y, s.fall_distance, s.on_ground, s.in_lava, s.in_water, s.on_fire, s.air),
                        ));
                    }
                    let _ = req.reply.send(r);
                }
                // Horizon drops the player during a dimension transfer. Actual disconnects
                // invalidate st.last synchronously above. Process cancellation even in transit,
                // but never advance or apply controls against a missing player.
                if !s.in_world && st.last.as_ref().is_some_and(|prev|
                    prev.in_world && s.millis.saturating_sub(prev.millis) < 15_000)
                {
                    st.inv_queue.clear();
                    st.inv_menu = None;
                    st.opened_inventory = false;
                    st.known.clear();
                    st.pending.clear();
                    return;
                }
                before = st.brain.timing_lane();
                let started = Instant::now();
                // Only this synchronous planning pass is read-only. Keep the
                // snapshot, prediction/ack scan, tools and input application
                // outside its lifetime. A repeated tick number is a new pass.
                let world = HostWorld { states: Some(st.tick_cache.begin()), ..world };
                let controls = mineagent_core::path::with_tick_budget(Duration::from_millis(6),
                    || st.brain.tick(&s, &world));
                brain_us = started.elapsed().as_micros() as u64;
                // Flight recorder: after the brain, so this tick's events and inputs are in it.
                let lane = st.brain.timing_lane();
                st.recorder.record(&s, &controls, lane,
                    st.brain.events.events.iter().map(|e| (e.id, e.kind.as_str(), &e.data)), lane.0 != "idle", &world);
                if self.save_key.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    st.recorder.request("manual-key", Json::obj().with("source", "key"));
                }
                for (reason, detail) in std::mem::take(&mut st.recorder.triggers) {
                    let speed = self.speed.lock().map(|sp| sp.status()).unwrap_or_default();
                    let r = save_incident(&mut st.brain, &mut st.recorder, st.timing.detail(), speed, &s, &world, &reason, detail, None);
                    st.pending_bar = Some(format!("MineAgent: incident saved ({reason}): {}", r.s("saved").unwrap_or("?")));
                }
                controls
            };
            run_commands(host, std::mem::take(&mut st.pending_cmds));
            if let Some(bar) = st.pending_bar.take() {
                let _ = host.show_action_bar(mod_api::Text::literal(bar));
            }
            if st.brain.goals_dirty {
                st.brain.goals_dirty = false;
                let _ = std::fs::create_dir_all(goal_path().parent().unwrap());
                let _ = std::fs::write(goal_path(), st.brain.goals.to_json().to_string());
            }
            if s.in_world {
                st.last_controls = format!(
                    "active={} attack_hold={} attack_click={} use_click={} pitch={:?} select={:?} inv={} fwd={} sneak={}",
                    controls.active, controls.attack_hold, controls.attack_click, controls.use_click, controls.pitch, controls.select, controls.inventory.len(), controls.forward, controls.sneak
                );
                if controls.use_click {
                    st.use_clicks += 1;
                    st.click_ys.push(s.pos.y);
                    if st.click_ys.len() > 6 {
                        st.click_ys.remove(0);
                    }
                }
                apply(st, host, &controls, &s);
            }
            st.timing.observe(snapshot_us, brain_us, tick_start.elapsed(), || {
                st.brain.timing_context()
                    .with("brainTerrain", st.tick_cache.report())
                    .with("tick", s.tick).with("millis", s.millis).with("inWorld", s.in_world)
                    .with("dimension", s.dimension.as_str()).with("position", s.feet().arr())
                    .with("beforePhase", before.0).with("beforeTask", before.1)
                    .with("beforeMove", before.2).with("requests", requests)
            });
            st.last = Some(s);
        });
    }

    fn recipes_received(&self, _host: &mut dyn ClientHost, _event: &mut mod_api::RecipesReceivedEvent<'_>) {
        self.with_state(|st| st.recipe_epoch = None);
    }

    fn client_chat_received(&self, host: &mut dyn ClientHost, event: &mut ClientChatReceivedEvent<'_>) -> Flow {
        let text = event.message.plain();
        let body = event.player_message.map(|m| m.body.clone());
        let whisper = event.chat_type.is_some_and(|t| t.contains("msg_command_incoming"));
        let sender = (event.sender != 0).then_some(event.sender);
        let name = sender.and_then(|u| host.player(u)).and_then(|p| p.name(host).or_else(|| p.entity().name(host))).or_else(|| {
            // "<Name> body" or "Name whispers to you: body"
            let t = text.trim();
            if let Some(rest) = t.strip_prefix('<') {
                rest.split_once('>').map(|(n, _)| n.to_string())
            } else {
                t.split_once(' ').map(|(n, _)| n.to_string())
            }
        });
        let line = ChatLine {
            sender_uuid: sender.map(|u| format!("{u:032x}")),
            sender_name: if event.system { None } else { name },
            text: body.unwrap_or(text),
            system: event.system,
            whisper,
        };
        self.with_state(|st| {
            if st.chat_in.len() < 64 {
                st.chat_in.push(line);
            }
        });
        Flow::Continue
    }

    fn client_packet(&self, _host: &mut dyn ClientHost, event: &mut ClientPacketEvent<'_>) {
        let id = event.packet.id.to_string();
        match id.as_str() {
            "minecraft:block_update" | "minecraft:section_blocks_update" => {
                self.with_state(|st| st.pkt_update = true);
            }
            "minecraft:block_changed_ack" => {
                self.with_state(|st| st.pkt_ack = true);
            }
            "minecraft:ticking_state" => {
                if let Ok(mut sp) = self.speed.lock() {
                    sp.confirm();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_is_a_single_observation_even_during_a_long_hurt_animation() {
        let prev = Snapshot {
            tick: 10, in_world: true, player_uuid: "solo".into(), dimension: "minecraft:the_end".into(),
            health: 20., absorption: 2., ..Default::default()
        };
        let mut now = prev.clone();
        now.tick += 1;
        now.absorption = 0.;
        assert_eq!(observed_damage(&prev, &now), 0.);
        now.hurt_time = 10;
        assert_eq!(observed_damage(&prev, &now), 2.);
        now.health = 17.5;
        assert_eq!(observed_damage(&prev, &now), 4.5);
        let mut later = now.clone();
        later.hurt_time = 9;
        later.tick += 1;
        assert_eq!(observed_damage(&now, &later), 0.);
        now.hurt_time = 0;
        assert_eq!(observed_damage(&prev, &now), 2.5);
        for change in 0..5 {
            let mut stale = prev.clone();
            match change {
                0 => stale.tick -= 1,
                1 => stale.dimension = "minecraft:overworld".into(),
                2 => stale.player_uuid = "visitor".into(),
                3 => stale.dead = true,
                _ => stale.health = f32::NAN,
            }
            assert_eq!(observed_damage(&stale, &now), 0.);
        }
    }

    #[test]
    fn timing_keeps_independent_peak_ticks_and_every_slow_count() {
        let mut t = TickTiming::default();
        t.observe(123, 40, Duration::from_millis(50), || Json::obj().with("tick", 91));
        assert_eq!(t.slow, 0);
        t.observe(110, 30, Duration::from_millis(49), || panic!("ordinary pass must not allocate context"));
        t.observe(5, 58_000, Duration::from_millis(59), || Json::obj().with("tick", 91));
        t.observe(11, 52_000, Duration::from_millis(53), || Json::obj().with("tick", 92));
        assert_eq!(t.peak_seq, [1, 3, 3]);
        assert_eq!(t.peaks, [123, 58_000, 59_000]);
        assert_eq!((t.completed, t.slow, t.slow_seq), (4, 2, 4));
        let report = t.detail();
        let rows = report.get("contexts").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].i("sequence"), Some(3));
        assert_eq!(rows[1].i("tick"), Some(91));
        assert_eq!(rows[1].i("brainUs"), Some(58_000));
        for _ in 0..100 {
            t.observe(1000, 100, Duration::from_nanos(50_000_001), Json::obj);
        }
        assert_eq!(t.slow, 102);
        assert_eq!(t.peak_seq, [5, 3, 3]);
        assert_eq!(t.records.len(), 3);
        assert_eq!(t.records.last().unwrap().0, 104);
    }

    #[test]
    fn solo_nether_anger_needs_a_hit_and_expires_when_contact_is_lost() {
        let mut feed = feed::Feed::default();
        let mut last = Snapshot { in_world:true, integrated:true, dimension:"minecraft:the_nether".into(),
            health:20., air:300, ..Default::default() };
        for id in [1,2] {
            last.entities.push(EntityInfo {id, uuid:id.to_string(), kind:"minecraft:enderman".into(),
                hostile:true, alive:true, pos:Vec3::new(id as f64, 0., 0.), ..Default::default()});
            feed.mob_health.insert(id as u32, (40.,false,id == 1,false));
        }
        let mut s = last.clone();
        s.tick += 1;
        assert_eq!(nether_enderman_attacker(&s, &last, &feed), None);
        s.health = 16.22;
        s.hurt_time = 10;
        assert_eq!(nether_enderman_attacker(&s, &last, &feed), Some(1));
        feed.mob_health.get_mut(&2).unwrap().2 = true;
        assert_eq!(nether_enderman_attacker(&s, &last, &feed), None);
        feed.mob_health.get_mut(&2).unwrap().2 = false;
        s.attacker = Some(1);
        let mut next = s.clone();
        next.tick += 1;
        next.attacker = None;
        assert_eq!(nether_enderman_attacker(&next, &s, &feed), Some(1));
        next.players.push(("another".into(), "player".into()));
        assert_eq!(nether_enderman_attacker(&next, &s, &feed), None);
        next.players.clear();
        feed.mob_health.get_mut(&1).unwrap().2 = false;
        assert_eq!(nether_enderman_attacker(&next, &s, &feed), None);
    }

    #[test]
    fn unrelated_damage_never_provokes_a_neutral_piglin() {
        let last = Snapshot { in_world: true, dimension: "minecraft:the_nether".into(), health: 20., air: 300, ..Default::default() };
        let mut s = last.clone();
        s.health = 18.;
        let mob = |id, kind: &str, d| EntityInfo { id, kind: kind.into(), hostile: true, alive: true,
            pos: Vec3::new(d, 0., 0.), ..Default::default() };
        s.entities = vec![mob(1, "minecraft:zombified_piglin", 4.), mob(2, "minecraft:piglin", 12.)];
        assert_eq!(inferred_attacker(&s, Some(&last)), None);
        s.entities.push(mob(3, "minecraft:blaze", 11.));
        assert_eq!(inferred_attacker(&s, Some(&last)), Some(3));
        s.entities[1].pos.x = 3.;
        s.inventory = vec![None; 41];
        s.inventory[36] = Some(feed_item("minecraft:golden_boots", 1, 0, false));
        assert_eq!(inferred_attacker(&s, Some(&last)), Some(3));
        s.entities[0].targeting_me = true;
        assert_eq!(inferred_attacker(&s, Some(&last)), Some(1));
        s.dimension = "minecraft:overworld".into();
        assert_eq!(inferred_attacker(&s, Some(&last)), None);
    }

    #[test]
    fn worn_picks_accept_only_default_components_and_exact_wire_damage() {
        assert!(feed::plain_wear(57, true, None));
        assert!(feed::plain_wear(57, true, Some(&[1, 0, 3, 1, 57])));
        for n in 128..=130 {
            let patch = [1, 0, 3, 2, n as u8, 1];
            assert!(feed::plain_wear(n, true, Some(&patch)));
            assert!(!feed::plain_wear(n, false, Some(&patch)));
            assert!(!feed::plain_wear(n + 1, true, Some(&patch)));
        }
        for patch in [&[1, 0, 4, 1, 57][..], &[2, 0, 3, 1, 57, 4, 0],
                      &[1, 1, 3, 1, 57, 4], &[1, 0, 3, 2, 185, 0], &[1, 0, 3, 1, 57, 0]] {
            assert!(!feed::plain_wear(57, true, Some(patch)));
        }
    }

    #[test]
    fn emergency_tool_feed_preserves_damage_and_requires_plain_cheap_pick() {
        assert!(feed_item("minecraft:cobblestone", 12, 0, true).plain_stack);
        assert!(!feed_item("minecraft:cobblestone", 12, 0, false).plain_stack);
        let pick = feed_item("minecraft:stone_pickaxe", 1, 128, true);
        assert!(pick.plain_pick);
        assert_eq!(pick.damage, 128);
        assert!(!feed_item("minecraft:stone_pickaxe", 1, 128, false).plain_pick);
        assert!(!feed_item("minecraft:iron_pickaxe", 1, 248, true).plain_pick);
    }

    #[test]
    fn end_clouds_are_local_fresh_nearby_and_do_not_replace_targets() {
        let mut f = feed::Feed {
            serial: 1, dragon_id: Some(100), players: vec![(11, 0, "player".into())],
            frame: Some(feed::PlayerFrame {
                sneaking: false, hurt_time: 0, difficulty: 2, absorption: 0.,
                dimension: "minecraft:the_end".into(), mounted: None, boats: vec![],
                integrated: true, fleet_lab: false, dragon_phase: None,
                day_time: 0, can_sleep_now: false, sleeping_head: None,
                clouds: vec![
                    (7, [3., 0., 4.], 4.25), (7, [8.; 3], 2.),
                    (8, [0.; 3], 1.), (9, [48., 0., 0.], 3.), (10, [48.01, 0., 0.], 3.),
                    (0, [0.; 3], 1.), (u32::MAX, [0.; 3], 1.), (11, [0.; 3], 3.),
                    (12, [0.; 3], 3.), (108, [0.; 3], 1.), (13, [f64::NAN; 3], 2.),
                    (14, [0.; 3], f32::INFINITY), (15, [0.; 3], 0.), (16, [0.; 3], 32.1),
                ],
            }),
            ..Default::default()
        };
        let mut serial = 0;
        let mut read = |feed: &feed::Feed, dim: &str| {
            let mut s = Snapshot { dimension: dim.into(), ..Default::default() };
            s.entities.push(EntityInfo { id: 8, kind: "minecraft:end_crystal".into(), ..Default::default() });
            observe_player_frame(&mut s, feed, &mut serial);
            observe_end_clouds(&mut s, feed, 12);
            s
        };
        let s = read(&f, "minecraft:the_end");
        assert_eq!(s.entities.len(), 3);
        assert_eq!(s.entity(8).unwrap().short_kind(), "end_crystal");
        assert_eq!(s.entity(9).unwrap().width, 6.);
        let c = s.entity(7).unwrap();
        assert_eq!(c.kind, "minecraft:area_effect_cloud");
        assert_eq!(c.pos, Vec3::new(3.,0.,4.));
        assert_eq!((c.width,c.height), (8.5,0.5));
        assert!(c.alive && !c.hostile && !c.is_player && c.uuid.is_empty() && c.health.is_none());
        assert_eq!(read(&f, "minecraft:the_end").entities.len(), 1);
        f.serial += 1;
        f.frame.as_mut().unwrap().integrated = false;
        assert_eq!(read(&f, "minecraft:the_end").entities.len(), 1);
        f.serial += 1;
        f.frame.as_mut().unwrap().integrated = true;
        assert_eq!(read(&f, "minecraft:overworld").entities.len(), 1);
        f.serial += 1;
        f.frame.as_mut().unwrap().dimension = "minecraft:overworld".into();
        assert_eq!(read(&f, "minecraft:overworld").entities.len(), 1);
    }

    #[test]
    fn sleep_and_survival_signals_require_a_fresh_frame_in_the_same_dimension() {
        let mut f = feed::Feed {
            serial: 1,
            frame: Some(feed::PlayerFrame {
                sneaking: true, hurt_time: 8, difficulty: 3, absorption: 2.,
                dimension: "minecraft:overworld".into(), mounted: None, boats: vec![],
                integrated: true, fleet_lab: false, dragon_phase: None, clouds: vec![],
                day_time: 38_500, can_sleep_now: true, sleeping_head: Some([-12, 64, 3]),
            }),
            ..Default::default()
        };
        let mut serial = 0;
        let mut read = |feed: &feed::Feed| {
            let mut s = Snapshot { dimension: "minecraft:overworld".into(), ..Default::default() };
            observe_player_frame(&mut s, feed, &mut serial);
            assert_eq!(s.integrated, s.day_time.is_some());
            assert_eq!((s.sneaking, s.hurt_time, s.difficulty, s.absorption),
                if s.integrated { (true, 8, 3, 2.) } else { (false, 0, 0, 0.) });
            assert!(!s.fleet_lab);
            (s.day_time, s.can_sleep_now, s.sleeping_head)
        };
        assert_eq!(read(&f), (Some(14_500), Some(true), Some(BlockPos::new(-12, 64, 3))));
        assert_eq!(read(&f), (None, None, None));
        f.serial += 1;
        let frame = f.frame.as_mut().unwrap();
        frame.day_time = 48_000;
        frame.can_sleep_now = false;
        frame.sleeping_head = None;
        assert_eq!(read(&f), (Some(0), Some(false), None));
        f.serial += 1;
        f.frame.as_mut().unwrap().dimension = "minecraft:the_end".into();
        assert_eq!(read(&f), (None, None, None));
        f.frame.as_mut().unwrap().dimension = "minecraft:overworld".into();
        assert_eq!(read(&f), (None, None, None));
        f.serial += 1;
        f.frame = None;
        assert_eq!(read(&f), (None, None, None));
    }

    #[test]
    fn ride_observation_requires_new_matching_feed_and_exact_passenger_id() {
        let snapshot = || Snapshot { dimension: "minecraft:overworld".into(), yaw: 13., ..Default::default() };
        let hull = |id, x, yaw| feed::Boat {
            empty: id != 9, id, position: [x, 0., 0.], velocity: [0., 0., 0.1], yaw, kind: "minecraft:oak_boat".into(),
        };
        let mut f = feed::Feed {
            serial: 1,
            frame: Some(feed::PlayerFrame {
                sneaking: false, hurt_time: 0, difficulty: 2, absorption: 0.,
                dimension: "minecraft:overworld".into(), mounted: Some(8),
                integrated: true, fleet_lab: false, dragon_phase: None, clouds: vec![],
                day_time: 0, can_sleep_now: false, sleeping_head: None,
                boats: vec![hull(7, 0., 0.), hull(8, 1., -78.), hull(9, 3., 45.), hull(10, 64., 45.)],
            }),
            ..Default::default()
        };
        let mut serial = 0;
        let mut s = snapshot();
        s.entities.push(EntityInfo { id: 7, kind: "minecraft:boat".into(), alive: true, ..Default::default() });
        observe_player_frame(&mut s, &f, &mut serial);
        assert!(s.vehicle_observed);
        assert_eq!(s.vehicle.as_deref(), Some("minecraft:oak_boat"));
        assert_eq!((s.vehicle_id, s.vehicle_yaw), (Some(8), Some(-78.)));
        assert_eq!(s.entities.len(), 3);
        assert_eq!(s.empty_boat_ids, vec![7]);
        assert_eq!(s.entity(7).unwrap().kind, "minecraft:oak_boat");
        assert_eq!(s.entity(8).unwrap().width, 1.375);
        let mut s = snapshot();
        observe_player_frame(&mut s, &f, &mut serial);
        assert!(!s.vehicle_observed && s.entities.is_empty() && s.empty_boat_ids.is_empty());
        f.serial += 1;
        f.frame.as_mut().unwrap().mounted = Some(12);
        let mut s = snapshot();
        observe_player_frame(&mut s, &f, &mut serial);
        assert!(!s.vehicle_observed && s.vehicle_id == Some(12) && s.vehicle_yaw.is_none());
        f.serial += 1;
        f.frame.as_mut().unwrap().mounted = None;
        let mut s = snapshot();
        observe_player_frame(&mut s, &f, &mut serial);
        assert!(s.vehicle_observed && s.vehicle.is_none() && s.vehicle_id.is_none());
        f.serial += 1;
        f.frame.as_mut().unwrap().dimension = "minecraft:the_end".into();
        let mut s = snapshot();
        observe_player_frame(&mut s, &f, &mut serial);
        assert!(!s.vehicle_observed && s.entities.is_empty() && s.empty_boat_ids.is_empty());
    }

    #[test]
    fn course_capture_is_lazy_drained_and_bounded() {
        let sample = || Some(feed::CourseFrame {
            tick: 41, position: [0.; 3], velocity: [0.; 3],
            health: 20., grounded: true, effects: false,
        });
        feed::course_sample(|| panic!("idle capture read the world"));
        assert!(feed::course("start").unwrap().is_empty());
        feed::course_sample(sample);
        assert_eq!(feed::course("read").unwrap()[0].i("tick"), Some(41));
        assert!(feed::course("read").unwrap().is_empty());
        feed::course_sample(sample);
        feed::course_sample(|| None);
        assert!(feed::course("read").is_none());
        assert!(feed::course("start").is_some());
        for _ in 0..65 {
            feed::course_sample(sample);
        }
        assert!(feed::course("read").is_none());
        feed::course_sample(|| panic!("expired capture read the world"));
    }

    #[test]
    fn inventory_indices_follow_the_open_menu() {
        for (kind, container, main) in [
            ("inventory", 9, 9),
            ("minecraft:crafting", 10, 10),
            ("minecraft:furnace", 3, 3),
            ("minecraft:generic_9x3", 27, 27),
        ] {
            let menu = MenuView { kind: kind.into(), container, ..MenuView::default() };
            for i in 0..36 {
                assert_eq!(menu_slot(&menu, (i + 9) % 36), Some(main + i));
            }
            for (index, slot) in [(36, 8), (39, 5), (40, 45)] {
                assert_eq!(menu_slot(&menu, index), (kind == "inventory").then_some(slot));
            }
            assert_eq!(menu_slot(&menu, 41), None);
        }
    }
}
