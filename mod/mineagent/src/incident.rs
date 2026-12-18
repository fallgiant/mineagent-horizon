//! Game speed control and flight-recorder incidents: the parts of those features that touch the
//! file system or the game's chat. The recorder itself lives in `mineagent_core::blackbox`.

use mineagent_core::blackbox::{self, FORMAT, WINDOW_TICKS};
use mineagent_core::Json;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Keep this many incident folders per instance; older ones are deleted.
const KEEP_INCIDENTS: usize = 30;

const MOD_TOML: &str = include_str!("../horizon-mod.toml");

fn toml_value(key: &str) -> Option<&'static str> {
    MOD_TOML.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"'))
    })
}

pub fn build_info() -> Json {
    Json::obj()
        .with("portCommit", blackbox::BUILD_COMMIT.trim())
        .with("modVersion", toml_value("version").unwrap_or("?"))
        .with("brainVersion", mineagent_core::brain::VERSION)
        .with("horizonCommit", toml_value("horizon").unwrap_or("?"))
        .with("mixinsCommit", toml_value("mixins").unwrap_or("?"))
        .with("game", toml_value("game").unwrap_or("?"))
}

// ------------------------------------------------------------------ speed

/// Tick rates the keys step through (20 is normal speed).
const LADDER: [f32; 10] = [2.0, 5.0, 10.0, 20.0, 40.0, 60.0, 100.0, 200.0, 400.0, 1000.0];

/// The game speed MineAgent asked for, and the one the server confirmed. The bot's own clock
/// (`Snapshot::millis`, which every brain timer reads) runs at `scale()`: at 2x the game ticks
/// twice as fast and the bot's timers count twice as fast, so a run behaves as it would at 1x.
pub struct Speed {
    pub rate: f32,
    pub frozen: bool,
    /// Last rate and freeze state the server confirmed (a `minecraft:ticking_state` packet after
    /// our command). Until then the clock keeps the previous scale, so a refused `/tick`
    /// (no cheats) never desynchronises the bot.
    pub confirmed_rate: f32,
    pub confirmed_frozen: bool,
    awaiting: Option<(f32, bool)>,
    /// The launch manifest's tickRate was applied for this world join.
    pub manifest_applied: bool,
}

impl Default for Speed {
    fn default() -> Self {
        Speed { rate: 20.0, frozen: false, confirmed_rate: 20.0, confirmed_frozen: false, awaiting: None, manifest_applied: false }
    }
}

fn fmt_rate(r: f32) -> String {
    if r.fract() == 0.0 { format!("{}", r as i64) } else { format!("{r:.1}") }
}

impl Speed {
    /// Commands for a change, and the reply. `action`: up, down, reset, freeze, unfreeze,
    /// toggle_freeze, step, sprint, query; or `rate` / `multiplier`.
    pub fn change(&mut self, args: &Json) -> Result<(Vec<String>, Json), String> {
        let mut cmds = Vec::new();
        let action = args.s("action").unwrap_or("");
        let target = if let Some(r) = args.f("rate") {
            Some(r as f32)
        } else {
            args.f("multiplier").map(|m| (m * 20.0) as f32)
        };
        if let Some(r) = target {
            if !(1.0..=10000.0).contains(&r) || !r.is_finite() {
                return Err("rate must be 1 to 10000 ticks per second (multiplier 0.05 to 500)".into());
            }
            self.rate = r;
            cmds.push(format!("/tick rate {}", fmt_rate(r)));
        } else {
            match action {
                "up" => {
                    self.rate = LADDER.iter().copied().find(|&r| r > self.rate + 0.01).unwrap_or(LADDER[LADDER.len() - 1]);
                    cmds.push(format!("/tick rate {}", fmt_rate(self.rate)));
                }
                "down" => {
                    self.rate = LADDER.iter().rev().copied().find(|&r| r < self.rate - 0.01).unwrap_or(LADDER[0]);
                    cmds.push(format!("/tick rate {}", fmt_rate(self.rate)));
                }
                "reset" => {
                    self.rate = 20.0;
                    cmds.push("/tick rate 20".into());
                    if self.frozen {
                        self.frozen = false;
                        cmds.push("/tick unfreeze".into());
                    }
                }
                "freeze" => {
                    self.frozen = true;
                    cmds.push("/tick freeze".into());
                }
                "unfreeze" => {
                    self.frozen = false;
                    cmds.push("/tick unfreeze".into());
                }
                "toggle_freeze" => {
                    self.frozen = !self.frozen;
                    cmds.push(if self.frozen { "/tick freeze" } else { "/tick unfreeze" }.into());
                }
                "step" => cmds.push(format!("/tick step {}", args.i("ticks").unwrap_or(1).max(1))),
                "sprint" => cmds.push(format!("/tick sprint {}", args.i("ticks").unwrap_or(1200).max(1))),
                "" | "query" => {}
                other => return Err(format!("unknown action {other}: use up, down, reset, freeze, unfreeze, step, sprint or query")),
            }
        }
        if !cmds.is_empty() && !matches!(action, "step" | "sprint") {
            self.awaiting = Some((self.rate, self.frozen));
        }
        Ok((cmds, self.status()))
    }

    /// The server sent its ticking state: what we asked for took effect.
    pub fn confirm(&mut self) {
        if let Some((rate, frozen)) = self.awaiting.take() {
            self.confirmed_rate = rate;
            self.confirmed_frozen = frozen;
        }
    }

    /// Whether the game runs at its normal speed (then everything stays exactly as without
    /// this feature: vanilla client pacing, the bot's clock on real time).
    pub fn normal(&self) -> bool {
        !self.confirmed_frozen && (self.confirmed_rate - 20.0).abs() < 0.01
    }

    /// How long a client tick lasts (the `tick_target_millis` hook): the server's confirmed
    /// rate, also above 20 where vanilla keeps its client at 20 a second. With both sides at
    /// the same rate the game is fast-forwarded, not changed. None: leave vanilla's.
    pub fn client_tick_millis(&self) -> Option<f32> {
        (!self.normal() && !self.confirmed_frozen).then(|| 1000.0 / self.confirmed_rate)
    }

    /// The speed multiplier the bot's clock reports (1 at normal speed).
    pub fn scale(&self) -> f64 {
        if self.confirmed_frozen { 0.0 } else { self.confirmed_rate as f64 / 20.0 }
    }

    pub fn status(&self) -> Json {
        Json::obj()
            .with("rate", self.rate as f64)
            .with("multiplier", (self.rate / 20.0) as f64)
            .with("frozen", self.frozen)
            .with("confirmedRate", self.confirmed_rate as f64)
            .with("confirmedFrozen", self.confirmed_frozen)
            .with("awaitingConfirmation", self.awaiting.is_some())
            .with("botClockScale", self.scale())
            .with("clientTickMillis", self.client_tick_millis().map(|m| Json::from(m as f64)).unwrap_or(Json::Null))
            .with("botClock", if self.normal() { "real time" } else { "game time: 50 ms per client tick" })
            .with("note", "Rate as MineAgent set it; the bot's timers follow the confirmed rate. /tick changes made elsewhere are not seen, and /tick sprint is not speed-matched.")
    }

    pub fn label(&self) -> String {
        let mult = self.rate / 20.0;
        let m = if mult >= 1.0 { format!("{}x", fmt_rate(mult)) } else { format!("{mult:.2}x") };
        format!("MineAgent: game speed {m} ({} ticks/s){}", fmt_rate(self.rate), if self.frozen { ", frozen" } else { "" })
    }
}

/// Run game commands through Horizon's control socket, on a background thread (the game answers
/// it on its own thread, so the game thread must never wait for it). Commands sent this way run
/// with the integrated server's console rights, so `/tick` works in a world without cheats.
/// False when there is no socket; the caller then sends them as chat (operator rights needed).
pub fn control_commands(socket: &Path, cmds: Vec<String>) -> bool {
    if cmds.is_empty() || !socket.exists() {
        return false;
    }
    let socket = socket.to_path_buf();
    std::thread::Builder::new()
        .name("mineagent-control".into())
        .spawn(move || {
            use std::io::{BufRead, BufReader};
            let Ok(stream) = std::os::unix::net::UnixStream::connect(&socket) else {
                eprintln!("mineagent: cannot reach {}", socket.display());
                return;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            let Ok(mut reader) = stream.try_clone().map(BufReader::new) else { return };
            let mut writer = stream;
            for cmd in cmds {
                let line = format!("command {}", cmd.trim_start_matches('/'));
                if writeln!(writer, "{line}").is_err() {
                    return;
                }
                let mut reply = String::new();
                if reader.read_line(&mut reply).is_err() {
                    return;
                }
                if reply.contains("Unknown or incomplete") || reply.contains("\"error\"") {
                    eprintln!("mineagent: {cmd} -> {}", reply.trim());
                }
            }
        })
        .is_ok()
}

// ------------------------------------------------------------------ run manifest

/// `<game dir>/mineagent-run.json`, written by `mineagent play` at launch: seed, world,
/// package commit and the rest of what it took to start this run.
pub fn manifest(game_dir: &Path) -> Json {
    std::fs::read_to_string(game_dir.join("mineagent-run.json"))
        .ok()
        .and_then(|t| Json::parse(&t).ok())
        .unwrap_or(Json::Null)
}

/// The single-player world folder being played: the manifest's world, else the save whose
/// session.lock changed last.
pub fn world_folder(game_dir: &Path, manifest: &Json) -> Option<PathBuf> {
    let saves = game_dir.join("saves");
    if let Some(w) = manifest.s("world") {
        let p = saves.join(w);
        if p.join("level.dat").exists() {
            return Some(p);
        }
    }
    std::fs::read_dir(&saves)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let lock = e.path().join("session.lock");
            let t = std::fs::metadata(&lock).and_then(|m| m.modified()).ok()?;
            Some((t, e.path()))
        })
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

// ------------------------------------------------------------------ incidents

pub fn incidents_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("mineagent").join("incidents")
}

/// Everything an incident needs, gathered on the game thread; written by `write_async`.
pub struct Draft {
    pub dir: PathBuf,
    pub summary: Json,
    pub readme: String,
    pub lines: Vec<String>,
    pub level_dat: Option<PathBuf>,
}

/// Write the incident on a background thread: the game never waits for the disk or gzip.
pub fn write_async(d: Draft) {
    let _ = std::thread::Builder::new().name("mineagent-incident".into()).spawn(move || {
        if let Err(e) = write(&d) {
            eprintln!("mineagent: incident {} not saved: {e}", d.dir.display());
        } else {
            eprintln!("mineagent: incident saved to {}", d.dir.display());
        }
        if let Some(root) = d.dir.parent() {
            prune(root);
        }
    });
}

fn write(d: &Draft) -> std::io::Result<()> {
    std::fs::create_dir_all(&d.dir)?;
    // The timeline first: incident.json names it, so a reader never finds a summary without it.
    let gz = d.dir.join("timeline.jsonl.gz");
    let compressed = Command::new("gzip")
        .args(["-c", "-6"])
        .stdin(Stdio::piped())
        .stdout(std::fs::File::create(&gz)?)
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| {
            {
                let mut stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
                for l in &d.lines {
                    stdin.write_all(l.as_bytes())?;
                    stdin.write_all(b"\n")?;
                }
            }
            let ok = child.wait()?.success();
            if ok { Ok(()) } else { Err(std::io::Error::other("gzip failed")) }
        });
    let timeline = if compressed.is_ok() {
        "timeline.jsonl.gz"
    } else {
        let _ = std::fs::remove_file(&gz);
        let mut f = std::io::BufWriter::new(std::fs::File::create(d.dir.join("timeline.jsonl"))?);
        for l in &d.lines {
            f.write_all(l.as_bytes())?;
            f.write_all(b"\n")?;
        }
        f.flush()?;
        "timeline.jsonl"
    };
    let mut summary = d.summary.clone();
    let mut files = Json::obj().with("timeline", timeline).with("readme", "README.md");
    if let Some(src) = &d.level_dat {
        if std::fs::copy(src, d.dir.join("level.dat")).is_ok() {
            files.set("levelDat", "level.dat");
        }
    }
    summary.set("files", files);
    std::fs::write(d.dir.join("incident.json"), pretty(&summary, 0))?;
    std::fs::write(d.dir.join("README.md"), d.readme.replace("{TIMELINE}", timeline))?;
    Ok(())
}

/// Delete all but the newest `KEEP_INCIDENTS` folders (names start with a UTC timestamp).
fn prune(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    let mut dirs: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    while dirs.len() > KEEP_INCIDENTS {
        let old = dirs.remove(0);
        let _ = std::fs::remove_dir_all(old);
    }
}

/// The newest incident folders, newest first.
pub fn list(game_dir: &Path, limit: usize) -> Json {
    let root = incidents_dir(game_dir);
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    dirs.sort();
    dirs.reverse();
    let mut out = Json::arr();
    for d in dirs.into_iter().take(limit) {
        out.push(d.to_string_lossy().as_ref());
    }
    out
}

/// Indented JSON, for the one file people and agents open first.
fn pretty(j: &Json, depth: usize) -> String {
    let pad = |d: usize| "  ".repeat(d);
    match j {
        Json::Arr(v) if !v.is_empty() && v.iter().any(|x| matches!(x, Json::Obj(_) | Json::Arr(_))) => {
            let items: Vec<String> = v.iter().map(|x| format!("{}{}", pad(depth + 1), pretty(x, depth + 1))).collect();
            format!("[\n{}\n{}]", items.join(",\n"), pad(depth))
        }
        Json::Obj(m) if !m.is_empty() => {
            let items: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{}{}: {}", pad(depth + 1), Json::from(k.as_str()), pretty(v, depth + 1)))
                .collect();
            format!("{{\n{}\n{}}}", items.join(",\n"), pad(depth))
        }
        other => other.to_string(),
    }
}

/// Short text for one event in the README.
fn brief(j: &Json, max: usize) -> String {
    let mut s = j.to_string();
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push('…');
    }
    s
}

pub struct ReadmeFacts<'a> {
    pub reason: &'a str,
    pub saved_at: &'a str,
    pub instance: &'a str,
    pub build: &'a Json,
    pub run: &'a Json,
    pub state: &'a Json,
    pub campaign: &'a Json,
    pub events: Vec<(String, Json)>,
    pub recorded_ticks: u64,
    pub world_folder: Option<&'a Path>,
}

pub fn readme(f: &ReadmeFacts) -> String {
    let opt = |j: &Json, k: &str| j.get(k).filter(|v| !v.is_null()).map(|v| match v.as_str() { Some(s) => s.to_string(), None => v.to_string() });
    let mut o = String::new();
    o.push_str(&format!("# MineAgent incident: {}\n\n", f.reason));
    o.push_str(&format!("- Saved: {} (UTC)\n- Instance: {}\n", f.saved_at, f.instance));
    o.push_str(&format!(
        "- Build: port commit `{}`, Horizon `{}`, mod {} / brain {}\n",
        opt(f.build, "portCommit").unwrap_or_default(),
        opt(f.build, "horizonCommit").unwrap_or_default(),
        opt(f.build, "modVersion").unwrap_or_default(),
        opt(f.build, "brainVersion").unwrap_or_default()
    ));
    if f.run.is_null() {
        o.push_str("- Run settings: not recorded (the game was not started with `mineagent play`); seed and world options are in level.dat when present\n");
    } else {
        for (k, label) in [
            ("seed", "Seed"),
            ("world", "World"),
            ("newWorld", "New world"),
            ("creative", "Creative"),
            ("server", "Server"),
            ("tickRate", "Tick rate at launch"),
            ("nativeVersion", "Native build"),
            ("packageName", "Package"),
            ("launchedAt", "Launched"),
        ] {
            if let Some(v) = opt(f.run, k) {
                o.push_str(&format!("- {label}: {v}\n"));
            }
        }
    }
    if let Some(w) = f.world_folder {
        o.push_str(&format!("- World folder: {}\n", w.display()));
    }
    o.push_str("\n## At the moment of saving\n\n");
    for (k, label) in [("dimension", "Dimension"), ("position", "Position"), ("health", "Health"), ("food", "Food"), ("inWorld", "In world")] {
        if let Some(v) = opt(f.state, k) {
            o.push_str(&format!("- {label}: {v}\n"));
        }
    }
    for (k, label) in [("phase", "Campaign phase"), ("stage", "Stage"), ("active", "Campaign active")] {
        if let Some(v) = opt(f.campaign, k) {
            o.push_str(&format!("- {label}: {v}\n"));
        }
    }
    o.push_str(&format!("\n## Last brain events (newest last)\n\n"));
    if f.events.is_empty() {
        o.push_str("(none)\n");
    }
    for (kind, data) in &f.events {
        o.push_str(&format!("- `{kind}` {}\n", brief(data, 220)));
    }
    o.push_str(&format!(
        "\n## Files\n\n\
- `incident.json`: everything known at saving time: build and run settings, final game state, campaign/mission/goal/navigation/combat/survival status and the last 200 controller decisions (`trace`).\n\
- `{{TIMELINE}}`: the last {} recorded ticks (up to {} = 5 minutes at 20 ticks/s), one JSON object per line. Read with `zcat {{TIMELINE}} | head`, or e.g. `zcat {{TIMELINE}} | jq -c 'select(.t==\"ev\")'` for the events only, `select(.t==\"p\")` for the player track.\n\
- `level.dat` (when present): the world's own settings, including the seed (`Data.WorldGenSettings.seed`) and game rules; gzip-compressed NBT.\n\n\
## Timeline format\n\n{}\n\n\
## Reproducing\n\n\
Use the same port commit and Horizon build (above). With the packaged CLI: `mineagent play --new-world --seed <seed>` (plus `--creative` if it was), then the same goal or scenario. The player track's first lines give the start position; `t=k` keyframes give the terrain around it.\n",
        f.recorded_ticks, WINDOW_TICKS, FORMAT
    ));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_ladder_and_bounds() {
        let mut s = Speed::default();
        let (c, _) = s.change(&Json::obj().with("action", "up")).unwrap();
        assert_eq!(c, vec!["/tick rate 40"]);
        s.change(&Json::obj().with("action", "down")).unwrap();
        s.change(&Json::obj().with("action", "down")).unwrap();
        assert_eq!(s.rate, 10.0);
        let (c, _) = s.change(&Json::obj().with("multiplier", 2.5)).unwrap();
        assert_eq!(c, vec!["/tick rate 50"]);
        assert!(s.change(&Json::obj().with("rate", 0.5)).is_err());
        assert_eq!(s.scale(), 1.0, "unconfirmed changes keep the clock");
        assert!(s.normal() && s.client_tick_millis().is_none());
        s.confirm();
        assert_eq!(s.scale(), 2.5);
        assert_eq!(s.client_tick_millis(), Some(20.0));
        s.change(&Json::obj().with("action", "freeze")).unwrap();
        s.confirm();
        assert_eq!(s.scale(), 0.0);
        assert_eq!(s.client_tick_millis(), None, "frozen: vanilla pacing");
        let (c, _) = s.change(&Json::obj().with("action", "reset")).unwrap();
        assert_eq!(c, vec!["/tick rate 20", "/tick unfreeze"]);
    }

    #[test]
    fn pretty_is_valid_json() {
        let j = Json::obj().with("a", Json::arr()).with("b", Json::obj().with("c", vec![Json::obj().with("d", 1)]));
        assert_eq!(Json::parse(&pretty(&j, 0)).unwrap(), j);
    }
}
