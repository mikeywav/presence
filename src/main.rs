// Presence – Custom Discord Game Status
// made by mikey.wav · Discord: @mikey.wav · GitHub: https://github.com/mikeywav/

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const AUTOSTART_ARG: &str = "--autostart";
const CREDIT_NAME: &str = "mikey.wav";
const DISCORD_HANDLE: &str = "@mikey.wav";
const GITHUB_URL: &str = "https://github.com/mikeywav/";
/// Fester Hover-Text auf dem großen Bild – nicht in der App änderbar
const CREDIT_HOVER: &str = "made by mikey.wav · github.com/mikeywav";
/// Ohne eigenes Bild: Icon der Discord-Application (sieht aus wie Discords Standardbild,
/// ist aber hoverbar -> Credits). Hat die App kein Icon: Presence-Logo.
const CREDIT_IMAGE: &str = "https://raw.githubusercontent.com/mikeywav/presence/main/assets/icon.png";

/// Holt das Icon der Application öffentlich von Discord (ohne Login)
fn fetch_app_icon(id: &str) -> Option<String> {
    let body = ureq::get(&format!("https://discord.com/api/v10/applications/{id}/rpc"))
        .timeout(Duration::from_secs(5))
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let hash = v["icon"].as_str()?;
    Some(format!("https://cdn.discordapp.com/app-icons/{id}/{hash}.png?size=512"))
}

/// Discord-Limits pro Feld – zu lange Texte lassen Discord den ganzen Status verwerfen
const MAX_TEXT: usize = 128;
const MAX_BUTTON: usize = 32;
const MAX_URL: usize = 512;
const MAX_IMAGE: usize = 256;
/// Wie oft der Hintergrund-Thread den Status erneuert / neu verbindet
const HEARTBEAT: Duration = Duration::from_secs(15);
/// Im Musik-Modus: wie oft der aktuelle Song abgefragt wird
const MUSIC_POLL: Duration = Duration::from_secs(4);
/// Verbindung zu Discord regelmäßig frisch aufbauen (falls Discord den Status still verliert)
const RECONNECT_EVERY: Duration = Duration::from_secs(10 * 60);
/// Meldet sich der Hintergrund-Thread so lange nicht, wird er ersetzt
const WATCHDOG_LIMIT: Duration = Duration::from_secs(60);

// ───────────────────────────── Sprache ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
enum Lang {
    #[default]
    De,
    En,
}

fn tr(l: Lang, de: &'static str, en: &'static str) -> &'static str {
    if l == Lang::En {
        en
    } else {
        de
    }
}

// ───────────────────────────── Daten ─────────────────────────────

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Preset {
    name: String,
    details: String,
    state: String,
    large_image: String,
    large_text: String,
    small_image: String,
    small_text: String,
    button1_label: String,
    button1_url: String,
    button2_label: String,
    button2_url: String,
    show_elapsed: bool,
    /// Ausgedachte Laufzeit, bei der der Timer startet (z.B. 777 Std)
    elapsed_hours: u32,
    elapsed_minutes: u32,
    party_size: u32,
    party_max: u32,

    // Musik-Modus: läuft Musik (Spotify, Mintify, …), wird der Status durch den Song ersetzt
    music_mode: bool,
    /// Vorlagen mit Platzhaltern {title} {artist} {album} {app}; leer = Standard
    music_details: String,
    music_state: String,
    music_large_text: String,
    /// Album-Cover automatisch suchen (sonst dein großes Bild)
    music_no_cover: bool,
    /// "Spielt" statt "Hört" anzeigen
    music_as_playing: bool,
    /// Songfortschritt ausblenden
    music_no_progress: bool,
    /// Nur diesen Player für den Musik-Modus nutzen (leer = alle)
    music_player: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    client_id: String,
    presets: Vec<Preset>,
    last: Preset,
    /// Wurde der Status beim letzten Mal aktiv gesetzt? Dann beim Start wiederherstellen.
    active: bool,
    lang: Lang,
    /// Application ID sichtbar? (Standard: zensiert)
    show_id: bool,
}

fn config_path() -> PathBuf {
    let mut p = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    p.push("presence");
    let _ = std::fs::create_dir_all(&p);
    p.push("config.json");
    p
}

fn load_config() -> Config {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn make_autolaunch() -> Option<AutoLaunch> {
    let exe = std::env::current_exe().ok()?;
    AutoLaunchBuilder::new()
        .set_app_name("Presence")
        .set_app_path(exe.to_str()?)
        .set_args(&[AUTOSTART_ARG])
        .build()
        .ok()
}

// ───────────────────────────── Musik ─────────────────────────────

#[derive(Clone)]
struct Track {
    title: String,
    artist: String,
    album: String,
    app: String,
    pos: i64,
    dur: i64,
}

/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" / "Spotify.exe" -> "Spotify"
fn clean_app(id: &str) -> String {
    let s = id.rsplit('!').next().unwrap_or(id);
    let s = s.trim_end_matches(".exe").trim_end_matches(".EXE");
    let s = s.rsplit('\\').next().unwrap_or(s);
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Liest den aktuell laufenden Song aus den Windows-Mediensteuerungen
/// (das gleiche, was Windows beim Lautstärke-Overlay anzeigt). Funktioniert mit
/// Spotify, Mintify und jedem Player, der sich bei Windows als Mediaplayer meldet.
#[cfg(windows)]
fn now_playing(filter: &str) -> Option<Track> {
    let filter = filter.trim().to_lowercase();
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as Mgr,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as St,
    };
    let mgr = Mgr::RequestAsync().ok()?.get().ok()?;
    let mut list = Vec::new();
    if let Ok(cur) = mgr.GetCurrentSession() {
        list.push(cur);
    }
    if let Ok(all) = mgr.GetSessions() {
        for i in 0..all.Size().unwrap_or(0) {
            if let Ok(s) = all.GetAt(i) {
                list.push(s);
            }
        }
    }
    for s in list {
        let playing = s
            .GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .map(|st| st == St::Playing)
            .unwrap_or(false);
        if !playing {
            continue;
        }
        // Nur der ausgewählte Player (z.B. "spotify") zählt
        let app = s
            .SourceAppUserModelId()
            .map(|h| clean_app(&h.to_string()))
            .unwrap_or_default();
        if !filter.is_empty() && !app.to_lowercase().contains(&filter) {
            continue;
        }
        let Ok(props) = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else { continue };
        let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
        let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();

        let (mut pos, mut dur) = (0i64, 0i64);
        if let Ok(tl) = s.GetTimelineProperties() {
            let p = tl.Position().map(|x| x.Duration).unwrap_or(0) / 10_000_000;
            let start = tl.StartTime().map(|x| x.Duration).unwrap_or(0) / 10_000_000;
            let end = tl.EndTime().map(|x| x.Duration).unwrap_or(0) / 10_000_000;
            // Position stimmt nur zum Zeitpunkt LastUpdatedTime -> auf "jetzt" hochrechnen
            let last = tl.LastUpdatedTime().map(|x| x.UniversalTime).unwrap_or(0);
            let now_ft = (now() + 11_644_473_600) * 10_000_000;
            let drift = if last > 0 { (now_ft - last).max(0) / 10_000_000 } else { 0 };
            dur = (end - start).max(0);
            pos = (p - start + drift).clamp(0, dur);
        }
        return Some(Track { title, artist, album, app, pos, dur });
    }
    None
}

#[cfg(not(windows))]
fn now_playing(_filter: &str) -> Option<Track> {
    None
}

/// Alle Player, die Windows gerade als Mediaplayer kennt (für die Auswahl)
#[cfg(windows)]
fn list_players() -> Vec<String> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Mgr;
    let mut out: Vec<String> = Vec::new();
    let Some(mgr) = Mgr::RequestAsync().ok().and_then(|op| op.get().ok()) else { return out };
    if let Ok(all) = mgr.GetSessions() {
        for i in 0..all.Size().unwrap_or(0) {
            if let Ok(s) = all.GetAt(i) {
                let app = s
                    .SourceAppUserModelId()
                    .map(|h| clean_app(&h.to_string()))
                    .unwrap_or_default();
                if !app.is_empty() && !out.iter().any(|a| a.eq_ignore_ascii_case(&app)) {
                    out.push(app);
                }
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn list_players() -> Vec<String> {
    Vec::new()
}

/// Player-Liste im Hintergrund holen (WinRT braucht einen eigenen Thread)
fn refresh_players(target: Arc<Mutex<Vec<String>>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            );
        }
        let list = list_players();
        if let Ok(mut t) = target.lock() {
            *t = list;
        }
        ctx.request_repaint();
    });
}

/// Sucht das Album-Cover über die öffentliche iTunes-Suche (kein Account nötig)
fn lookup_cover(artist: &str, title: &str) -> Option<String> {
    let term = format!("{artist} {title}");
    let body = ureq::get("https://itunes.apple.com/search")
        .query("term", term.trim())
        .query("entity", "song")
        .query("limit", "1")
        .timeout(Duration::from_secs(5))
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    let url = v["results"][0]["artworkUrl100"].as_str()?;
    Some(url.replace("100x100bb", "512x512bb"))
}

fn fill(tpl: &str, t: &Track) -> String {
    tpl.replace("{title}", &t.title)
        .replace("{artist}", &t.artist)
        .replace("{album}", &t.album)
        .replace("{app}", &t.app)
}

/// Discord: 2–128 Zeichen pro Textfeld. Leer bleibt leer (Feld wird weggelassen).
fn fit(s: &str) -> String {
    let s = s.trim();
    let n = s.chars().count();
    if n == 0 {
        String::new()
    } else if n == 1 {
        format!("{s} ♪")
    } else {
        s.chars().take(128).collect()
    }
}

fn or_default<'a>(s: &'a str, d: &'a str) -> &'a str {
    if s.trim().is_empty() {
        d
    } else {
        s
    }
}

struct MusicView {
    details: String,
    state: String,
    image: Option<String>,
    hover: String,
    start: i64,
    end: i64,
}

impl MusicView {
    fn new(p: &Preset, t: &Track, covers: &mut HashMap<String, Option<String>>, fallback: &str) -> Self {
        let own_image = Some(p.large_image.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some(fallback.to_string()));
        let image = if p.music_no_cover {
            own_image
        } else {
            covers
                .entry(format!("{}|{}", t.artist, t.title))
                .or_insert_with(|| lookup_cover(&t.artist, &t.title))
                .clone()
                .or(own_image)
        };
        let (start, end) = if t.dur > 0 {
            let s = now() - t.pos;
            (s, s + t.dur)
        } else {
            (0, 0)
        };
        Self {
            details: fit(&fill(or_default(&p.music_details, "{title}"), t)),
            state: fit(&fill(or_default(&p.music_state, "{artist}"), t)),
            hover: CREDIT_HOVER.to_string(),
            image,
            start,
            end,
        }
    }

    /// Ändert sich nur bei Songwechsel / Spulen -> sonst kein unnötiges Update
    fn key(&self) -> String {
        format!("{}|{}|{}|{:?}|{}", self.details, self.state, self.hover, self.image, self.start / 3)
    }
}

// ──────────────────────── Hintergrund-Thread ────────────────────────

enum Cmd {
    Apply { id: String, preset: Preset, started: i64 },
    Clear,
    Quit,
}

#[derive(Clone, Default)]
enum Status {
    #[default]
    Ready,
    NeedId,
    BadId,
    Waiting(String),
    Active,
    Music(String),
    Removed,
    Lost,
}

fn status_text(l: Lang, s: &Status) -> String {
    match s {
        Status::Ready => tr(l, "Bereit", "Ready").into(),
        Status::NeedId => tr(l, "Erst Application ID eintragen", "Enter your Application ID first").into(),
        Status::BadId => tr(
            l,
            "Application ID ungültig – nur Ziffern (17–20), nicht Token oder Public Key!",
            "Invalid Application ID – digits only (17–20), not the token or public key!",
        )
        .into(),
        Status::Waiting(e) => format!(
            "{} · {e}",
            tr(
                l,
                "Discord nicht gefunden – läuft die Desktop-App (nicht als Admin)? Neuer Versuch in 15s",
                "Discord not found – is the desktop app running (not as admin)? Retrying in 15s",
            )
        ),
        Status::Active => tr(l, "Status aktiv ✔ (läuft im Hintergrund)", "Status active ✔ (running in background)").into(),
        Status::Music(t) => format!("🎵 {t}"),
        Status::Removed => tr(l, "Status entfernt", "Status cleared").into(),
        Status::Lost => tr(l, "Verbindung verloren – verbinde neu …", "Connection lost – reconnecting …").into(),
    }
}

#[derive(Default)]
struct Shared {
    status: Status,
    connected: bool,
    /// Was gerade im Musik-Modus an Discord geschickt wurde (für die Live-Vorschau)
    music: Option<MusicSnap>,
    /// Lebenszeichen des Hintergrund-Threads (für den Wächter)
    beat: Option<Instant>,
}

#[derive(Clone)]
struct MusicSnap {
    hover: String,
    details: String,
    state: String,
    image: Option<String>,
    start: i64,
    end: i64,
    listening: bool,
}

/// Kürzt auf max. `n` Zeichen (Discord lehnt sonst den GANZEN Status still ab)
fn clip(s: &str, n: usize) -> &str {
    let s = s.trim();
    match s.char_indices().nth(n) {
        Some((i, _)) => s[..i].trim_end(),
        None => s,
    }
}

/// Hover-Text fürs große Bild: immer die Credits
fn hover_text(_p: &Preset) -> &'static str {
    CREDIT_HOVER
}

fn ok_len(s: &str) -> bool {
    s.trim().chars().count() >= 2
}

fn add_buttons<'a>(mut act: activity::Activity<'a>, p: &'a Preset) -> activity::Activity<'a> {
    let mut buttons = Vec::new();
    for (l, u) in [
        (&p.button1_label, &p.button1_url),
        (&p.button2_label, &p.button2_url),
    ] {
        if !l.trim().is_empty() && u.trim().starts_with("http") {
            // Discord-Limit: Button-Text max. 32 Zeichen, URL max. 512
            buttons.push(activity::Button::new(clip(l, MAX_BUTTON), clip(u, MAX_URL)));
        }
    }
    if !buttons.is_empty() {
        act = act.buttons(buttons);
    }
    act
}

fn build_activity<'a>(p: &'a Preset, started: i64, fallback: &'a str) -> activity::Activity<'a> {
    let mut act = activity::Activity::new();
    if ok_len(&p.details) {
        act = act.details(clip(&p.details, MAX_TEXT));
    }
    if ok_len(&p.state) {
        act = act.state(clip(&p.state, MAX_TEXT));
    }

    let mut assets = activity::Assets::new();
    let mut has_assets = false;
    {
        // Kein eigenes Bild -> Presence-Logo, damit die Credits beim Hovern immer erscheinen
        let img = if p.large_image.trim().is_empty() { fallback } else { clip(&p.large_image, MAX_IMAGE) };
        assets = assets.large_image(img);
        let h = hover_text(p);
        if !h.is_empty() {
            assets = assets.large_text(h);
        }
        has_assets = true;
    }
    if !p.small_image.trim().is_empty() {
        assets = assets.small_image(clip(&p.small_image, MAX_IMAGE));
        has_assets = true;
        if ok_len(&p.small_text) {
            assets = assets.small_text(clip(&p.small_text, MAX_TEXT));
        }
    }
    if has_assets {
        act = act.assets(assets);
    }

    if p.show_elapsed {
        act = act.timestamps(activity::Timestamps::new().start(started));
    }

    if p.party_max > 0 && p.party_size > 0 {
        act = act.party(
            activity::Party::new()
                .id("presence-party")
                .size([p.party_size.min(p.party_max) as i32, p.party_max as i32]),
        );
    }
    add_buttons(act, p)
}

fn build_music_activity<'a>(p: &'a Preset, v: &'a MusicView) -> activity::Activity<'a> {
    let mut act = activity::Activity::new();
    if !p.music_as_playing {
        act = act.activity_type(activity::ActivityType::Listening);
    }
    if !v.details.is_empty() {
        act = act.details(&v.details);
    }
    if !v.state.is_empty() {
        act = act.state(&v.state);
    }

    let mut assets = activity::Assets::new();
    let mut has_assets = false;
    if let Some(img) = &v.image {
        assets = assets.large_image(clip(img, MAX_IMAGE));
        if !v.hover.is_empty() {
            assets = assets.large_text(&v.hover);
        }
        has_assets = true;
    }
    if !p.small_image.trim().is_empty() {
        assets = assets.small_image(clip(&p.small_image, MAX_IMAGE));
        has_assets = true;
        if ok_len(&p.small_text) {
            assets = assets.small_text(clip(&p.small_text, MAX_TEXT));
        }
    }
    if has_assets {
        act = act.assets(assets);
    }

    if !p.music_no_progress && v.end > 0 {
        act = act.timestamps(activity::Timestamps::new().start(v.start).end(v.end));
    }
    add_buttons(act, p)
}

/// Beendet Presence garantiert: Der Hintergrund-Thread bekommt kurz Zeit, den Status
/// sauber zu entfernen – hängt er, wird trotzdem beendet. (Discord entfernt den
/// Status sowieso, sobald die Verbindung zu ist.)
fn quit_app(tx: &Sender<Cmd>) {
    let _ = tx.send(Cmd::Quit);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(700));
        std::process::exit(0);
    });
}

/// Mit Discord verbinden, aber höchstens `secs` warten. Antwortet Discord nicht
/// (z.B. hängt beim Start), blockiert sonst der ganze Hintergrund-Thread.
fn connect_with_timeout(id: &str, secs: u64) -> Result<DiscordIpcClient, String> {
    let (tx, rx) = mpsc::channel();
    let id = id.to_string();
    std::thread::spawn(move || {
        let res = DiscordIpcClient::new(&id)
            .and_then(|mut c| {
                c.connect()?;
                Ok(c)
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(res);
    });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(r) => r,
        Err(_) => Err("Discord antwortet nicht / not responding".into()),
    }
}

/// Aktuellen Song abfragen, höchstens 3 Sekunden (manche Player hängen sonst)
fn now_playing_timeout(filter: String) -> Option<Track> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            );
        }
        let _ = tx.send(now_playing(&filter));
    });
    rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
}

/// Wächter: leitet Befehle an den Hintergrund-Thread weiter. Hängt der Thread
/// (meldet sich 60s nicht), startet er einen neuen und setzt den letzten Status
/// automatisch wieder – ganz ohne Neustart der App.
fn supervisor(rx: mpsc::Receiver<Cmd>, shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    let spawn = |shared: &Arc<Mutex<Shared>>, ctx: &egui::Context| -> Sender<Cmd> {
        let (tx, wrx) = mpsc::channel();
        if let Ok(mut s) = shared.lock() {
            s.beat = Some(Instant::now());
        }
        let (sh, c) = (shared.clone(), ctx.clone());
        std::thread::spawn(move || worker(wrx, sh, c));
        tx
    };
    let mut wtx = spawn(&shared, &ctx);
    let mut last_apply: Option<(String, Preset, i64)> = None;
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(cmd) => {
                match &cmd {
                    Cmd::Apply { id, preset, started } => {
                        last_apply = Some((id.clone(), preset.clone(), *started))
                    }
                    Cmd::Clear => last_apply = None,
                    Cmd::Quit => {}
                }
                let _ = wtx.send(cmd);
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = wtx.send(Cmd::Quit);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let stale = shared
            .lock()
            .ok()
            .and_then(|s| s.beat)
            .is_some_and(|b| b.elapsed() > WATCHDOG_LIMIT);
        if stale {
            // Hängenden Thread aufgeben, neuer übernimmt mit dem letzten Status
            wtx = spawn(&shared, &ctx);
            if let Some((id, preset, started)) = &last_apply {
                let _ = wtx.send(Cmd::Apply {
                    id: id.clone(),
                    preset: preset.clone(),
                    started: *started,
                });
            }
        }
    }
}

/// Hält die Verbindung zu Discord, erneuert den Status regelmäßig, verbindet
/// automatisch neu und ersetzt im Musik-Modus den Status durch den aktuellen Song.
fn worker(rx: mpsc::Receiver<Cmd>, shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }

    let mut client: Option<(String, DiscordIpcClient)> = None;
    let mut desired: Option<(String, Preset, i64)> = None;
    let mut covers: HashMap<String, Option<String>> = HashMap::new();
    // App-ID -> Icon-URL (einmal pro Application abfragen)
    let mut app_icons: HashMap<String, String> = HashMap::new();
    let mut last_key = String::new();
    let mut last_sent = Instant::now();

    let set = |status: Status, connected: bool| {
        if let Ok(mut s) = shared.lock() {
            s.status = status;
            s.connected = connected;
        }
        ctx.request_repaint();
    };

    let mut connected_at = Instant::now();

    loop {
        if let Ok(mut s) = shared.lock() {
            s.beat = Some(Instant::now());
        }
        let interval = match &desired {
            Some((_, p, _)) if p.music_mode && client.is_some() => MUSIC_POLL,
            _ => HEARTBEAT,
        };
        match rx.recv_timeout(interval) {
            Ok(Cmd::Apply { id, preset, started }) => {
                desired = Some((id, preset, started));
                last_key.clear();
            }
            Ok(Cmd::Clear) => {
                desired = None;
                last_key.clear();
                if let Some((_, c)) = client.as_mut() {
                    let _ = c.clear_activity();
                }
                if let Ok(mut sh) = shared.lock() {
                    sh.music = None;
                }
                set(Status::Removed, client.is_some());
                continue;
            }
            Ok(Cmd::Quit) => {
                if let Some((_, mut c)) = client.take() {
                    let _ = c.clear_activity();
                    let _ = c.close();
                }
                std::process::exit(0);
            }
            // Vom Wächter ersetzt -> diesen (alten) Thread still beenden
            Err(RecvTimeoutError::Disconnected) => {
                if let Some((_, mut c)) = client.take() {
                    let _ = c.close();
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }

        let Some((id, preset, started)) = desired.clone() else { continue };

        // Andere Application ID -> alte Verbindung schließen
        if client.as_ref().is_some_and(|(cid, _)| *cid != id) {
            if let Some((_, mut c)) = client.take() {
                let _ = c.close();
            }
        }

        // Alle 10 Minuten frisch verbinden und den Status neu setzen
        if client.is_some() && connected_at.elapsed() > RECONNECT_EVERY {
            if let Some((_, mut c)) = client.take() {
                let _ = c.close();
            }
        }

        if client.is_none() {
            match connect_with_timeout(&id, 6) {
                Ok(c) => {
                    client = Some((id.clone(), c));
                    connected_at = Instant::now();
                    last_key.clear();
                }
                Err(e) => {
                    set(Status::Waiting(e), false);
                    continue;
                }
            }
        }

        let track = if preset.music_mode { now_playing_timeout(preset.music_player.clone()) } else { None };
        let fallback = app_icons
            .entry(id.clone())
            .or_insert_with(|| fetch_app_icon(&id).unwrap_or_else(|| CREDIT_IMAGE.to_string()))
            .clone();
        let view = track.as_ref().map(|t| MusicView::new(&preset, t, &mut covers, &fallback));
        let key = view.as_ref().map(|v| v.key()).unwrap_or_else(|| "base".into());

        // Nichts geändert und letzte Aktualisierung frisch -> nicht spammen (Discord-Limit)
        if key == last_key && last_sent.elapsed() < HEARTBEAT {
            continue;
        }

        let (_, c) = client.as_mut().unwrap();
        let res = match &view {
            Some(v) => c.set_activity(build_music_activity(&preset, v)),
            None => c.set_activity(build_activity(&preset, started, &fallback)),
        };
        match res {
            Ok(_) => {
                last_key = key;
                last_sent = Instant::now();
                let st = match &track {
                    Some(t) if t.artist.is_empty() => Status::Music(t.title.clone()),
                    Some(t) => Status::Music(format!("{} – {}", t.title, t.artist)),
                    None => Status::Active,
                };
                if let Ok(mut sh) = shared.lock() {
                    sh.music = view.as_ref().map(|v| MusicSnap {
                        hover: v.hover.clone(),
                        details: v.details.clone(),
                        state: v.state.clone(),
                        image: v.image.clone(),
                        start: v.start,
                        end: if preset.music_no_progress { 0 } else { v.end },
                        listening: !preset.music_as_playing,
                    });
                }
                set(st, true);
            }
            Err(_) => {
                client = None;
                last_key.clear();
                set(Status::Lost, false);
            }
        }
    }
}

// ─────────────────────── Fenster ein-/ausblenden ───────────────────────
// Unter Windows direkt über die Win32-API: egui/winit verarbeitet keine Befehle mehr,
// sobald das Fenster versteckt ist – deshalb ließ es sich vorher nicht mehr öffnen.

static HWND: AtomicIsize = AtomicIsize::new(0);
/// Zeitpunkt (ms), an dem das Fenster zuletzt aus dem Tray geöffnet wurde
static LAST_SHOW: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn show_window(ctx: &egui::Context) {
    LAST_SHOW.store(now_ms(), Ordering::Relaxed);
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    let h = HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            ShowWindow(h as _, SW_RESTORE);
            ShowWindow(h as _, SW_SHOW);
            SetForegroundWindow(h as _);
        }
    }
    ctx.request_repaint();
}

#[cfg(windows)]
fn hide_window(_ctx: &egui::Context) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    let h = HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            ShowWindow(h as _, SW_HIDE);
        }
    }
}

/// Ist das Fenster sichtbar? (Nur dann laufen Animationen/Timer -> kein CPU-Verbrauch im Tray)
#[cfg(windows)]
fn window_visible() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    let h = HWND.load(Ordering::Relaxed);
    h == 0 || unsafe { IsWindowVisible(h as _) != 0 }
}

#[cfg(not(windows))]
fn window_visible() -> bool {
    true
}

#[cfg(not(windows))]
fn show_window(ctx: &egui::Context) {
    LAST_SHOW.store(now_ms(), Ordering::Relaxed);
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

#[cfg(not(windows))]
fn hide_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
}

// ─────────────────────── Nur eine Instanz ───────────────────────
// Prüft über einen systemweiten Mutex, ob Presence schon läuft. Wenn ja, wird das
// vorhandene Fenster (auch aus dem Tray) nach vorne geholt und dieser Start beendet.

fn window_title() -> String {
    format!("Presence – by {CREDIT_NAME}")
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// true = wir sind die einzige Instanz und dürfen starten
#[cfg(windows)]
fn ensure_single_instance(bring_to_front: bool) -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    let name = wide("Local\\Presence_mikeywav_SingleInstance");
    unsafe {
        // Handle bewusst nicht schließen: der Mutex lebt, solange das Programm läuft
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() || GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        if bring_to_front {
            let title = wide(&window_title());
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_RESTORE);
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn ensure_single_instance(_bring_to_front: bool) -> bool {
    true
}

// ─────────────────────── Startmenü-Verknüpfung ───────────────────────
// Legt "Presence" im Startmenü an (bzw. aktualisiert den Pfad bei jedem Start),
// damit die App in der Windows-Suche mit ihrem Icon auftaucht.

#[cfg(windows)]
fn ensure_start_menu_shortcut() {
    let Ok(exe) = std::env::current_exe() else { return };
    // Über den MSI-Installer installiert? Dann legt der Installer die Verknüpfung an.
    if exe.to_string_lossy().to_lowercase().contains("\\programs\\presence\\") {
        return;
    }
    let Some(mut lnk) = dirs::data_dir() else { return }; // %APPDATA%
    lnk.push(r"Microsoft\Windows\Start Menu\Programs\Presence.lnk");
    let Ok(mut link) = mslnk::ShellLink::new(&exe) else { return };
    // Nur der Pfad – ein ",0" dahinter macht den Pfad ungültig (leeres Icon in der Suche)
    link.set_icon_location(Some(exe.display().to_string()));
    if let Some(dir) = exe.parent() {
        link.set_working_dir(Some(dir.display().to_string()));
    }
    link.set_name(Some("Custom Discord Game Status – by mikey.wav".into()));
    let _ = link.create_lnk(&lnk);
}

#[cfg(not(windows))]
fn ensure_start_menu_shortcut() {}

// ───────────────────────────── Icon ─────────────────────────────

// Werden beim Build von build.rs aus assets/icon.png erzeugt
const ICON_32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_32.rgba"));
const ICON_64: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon_64.rgba"));

fn window_icon() -> egui::IconData {
    egui::IconData { rgba: ICON_64.to_vec(), width: 64, height: 64 }
}

// ───────────────────────────── Tray ─────────────────────────────

fn tray_icon_image() -> Option<tray_icon::Icon> {
    tray_icon::Icon::from_rgba(ICON_32.to_vec(), 32, 32).ok()
}

fn create_tray(ctx: egui::Context, tx: Sender<Cmd>, l: Lang) -> Option<TrayIcon> {
    let open = MenuItem::new(tr(l, "Öffnen", "Open"), true, None);
    let clear = MenuItem::new(tr(l, "Status entfernen", "Clear status"), true, None);
    let credit = MenuItem::new(format!("by {CREDIT_NAME} ({DISCORD_HANDLE})"), false, None);
    let quit = MenuItem::new(tr(l, "Beenden", "Quit"), true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &clear,
        &PredefinedMenuItem::separator(),
        &credit,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(format!("Presence – by {CREDIT_NAME}"))
        .with_icon(tray_icon_image()?)
        .build()
        .ok()?;

    let show = {
        let ctx = ctx.clone();
        move || show_window(&ctx)
    };

    let (open_id, clear_id, quit_id) = (open.id().clone(), clear.id().clone(), quit.id().clone());
    let show_menu = show.clone();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == open_id {
            show_menu();
        } else if e.id == clear_id {
            let _ = tx.send(Cmd::Clear);
        } else if e.id == quit_id {
            quit_app(&tx);
        }
    }));

    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            => show(),
            _ => {}
        }
    }));

    Some(tray)
}


// ───────────────────────────── Design ─────────────────────────────

const BG: egui::Color32 = egui::Color32::from_rgb(15, 16, 18);
const SIDEBAR: egui::Color32 = egui::Color32::from_rgb(20, 21, 24);
const CARD: egui::Color32 = egui::Color32::from_rgb(27, 28, 32);
const CARD_HI: egui::Color32 = egui::Color32::from_rgb(36, 37, 42);
const INPUT: egui::Color32 = egui::Color32::from_rgb(11, 11, 13);
const WIDGET: egui::Color32 = egui::Color32::from_rgb(40, 42, 47);
const BORDER: egui::Color32 = egui::Color32::from_rgb(44, 46, 52);
const TEXT: egui::Color32 = egui::Color32::from_rgb(236, 237, 241);
const MUTED: egui::Color32 = egui::Color32::from_rgb(148, 150, 160);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(87, 242, 135);

const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn mix(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)) as u8;
    egui::Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

fn apply_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = INPUT;
    v.faint_bg_color = CARD;
    v.window_rounding = egui::Rounding::same(12.0);
    v.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.30);
    v.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
    v.override_text_color = Some(TEXT);

    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.weak_bg_fill = CARD;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = WIDGET;
    v.widgets.inactive.weak_bg_fill = WIDGET;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = mix(WIDGET, TEXT, 0.10);
    v.widgets.hovered.weak_bg_fill = mix(WIDGET, TEXT, 0.10);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, mix(BORDER, ACCENT, 0.5));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5_f32, TEXT);
    v.widgets.active.bg_fill = mix(WIDGET, ACCENT, 0.25);
    v.widgets.active.weak_bg_fill = mix(WIDGET, ACCENT, 0.25);
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    v.widgets.open.weak_bg_fill = CARD_HI;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.rounding = egui::Rounding::same(8.0);
        w.expansion = 0.0;
    }
    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(8.0, 9.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 26.0;
    style.animation_time = 0.18;
    style
        .text_styles
        .insert(egui::TextStyle::Heading, egui::FontId::proportional(21.0));
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    ctx.set_style(style);
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD)
        .rounding(12.0)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(13.0).strong().color(MUTED));
    ui.add_space(2.0);
}

/// Textfeld mit Zeichenlimit und Zähler (wird rot, wenn zu lang)
fn field_limited(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str, max: usize) {
    ui.label(egui::RichText::new(label).color(MUTED));
    ui.horizontal(|ui| {
        let n = value.trim().chars().count();
        let w = (ui.available_width() - 44.0).max(80.0);
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .char_limit(max)
                .margin(egui::vec2(8.0, 5.0))
                .desired_width(w),
        );
        let color = if n >= max { egui::Color32::from_rgb(250, 166, 26) } else { MUTED };
        ui.label(egui::RichText::new(format!("{n}/{max}")).size(11.0).monospace().color(color));
    });
    ui.end_row();
}

#[allow(dead_code)]
fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(egui::RichText::new(label).color(MUTED));
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .margin(egui::vec2(8.0, 5.0))
            .desired_width(f32::INFINITY),
    );
    ui.end_row();
}

/// Animierter Schalter (statt Checkbox)
fn toggle(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let size = egui::vec2(36.0, 20.0);
        let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let text = ui.add(egui::Label::new(label).sense(egui::Sense::click()));
        if resp.clicked() || text.clicked() {
            *on = !*on;
            resp.mark_changed();
        }
        if resp.hovered() || text.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.16);
        let r = rect.height() / 2.0;
        ui.painter().rect_filled(rect, r, mix(WIDGET, ACCENT, t));
        let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), r - 3.0, mix(TEXT, BG, t * 0.85));
        resp
    })
    .inner
}

/// Großer grüner Hauptknopf
fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).strong().color(BG).size(15.0))
            .fill(ACCENT)
            .rounding(10.0)
            .min_size(egui::vec2(160.0, 36.0)),
    )
}

fn secondary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(14.0))
            .rounding(10.0)
            .min_size(egui::vec2(110.0, 36.0)),
    )
}

/// 777:26:03 wie in Discord
fn fmt_elapsed(secs: i64) -> String {
    let s = secs.max(0);
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn fmt_clock(secs: i64) -> String {
    let s = secs.max(0);
    format!("{:02}:{:02}", s / 60, s % 60)
}

// ─────────────────────── Live-Vorschau ───────────────────────

#[derive(Default, Clone)]
struct AppInfo {
    name: String,
    /// Asset-Name -> Bild-URL
    assets: HashMap<String, String>,
}

/// Holt Name und Bilder deiner Application öffentlich von Discord (ohne Login)
fn fetch_app_info(id: String, target: Arc<Mutex<AppInfo>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let get = |url: String| -> Option<serde_json::Value> {
            let body = ureq::get(&url)
                .timeout(Duration::from_secs(6))
                .call()
                .ok()?
                .into_string()
                .ok()?;
            serde_json::from_str(&body).ok()
        };
        let mut info = AppInfo::default();
        if let Some(v) = get(format!("https://discord.com/api/v10/applications/{id}/rpc")) {
            info.name = v["name"].as_str().unwrap_or_default().to_string();
        }
        if let Some(v) = get(format!("https://discord.com/api/v10/oauth2/applications/{id}/assets")) {
            for a in v.as_array().into_iter().flatten() {
                if let (Some(aid), Some(name)) = (a["id"].as_str(), a["name"].as_str()) {
                    info.assets.insert(
                        name.to_string(),
                        format!("https://cdn.discordapp.com/app-assets/{id}/{aid}.png"),
                    );
                }
            }
        }
        if let Ok(mut t) = target.lock() {
            *t = info;
        }
        ctx.request_repaint();
    });
}

struct CardData {
    header: String,
    bold: String,
    lines: Vec<String>,
    image: Option<String>,
    small_image: Option<String>,
    timer_start: Option<i64>,
    progress: Option<(i64, i64)>,
    buttons: Vec<String>,
}

fn resolve_image(key: &str, info: &AppInfo) -> Option<String> {
    let k = key.trim();
    if k.is_empty() {
        None
    } else if k.starts_with("http") {
        Some(k.to_string())
    } else {
        info.assets.get(k).cloned()
    }
}

fn image_box(ui: &mut egui::Ui, url: Option<&str>, size: f32, rounding: f32) -> egui::Rect {
    let img = match url {
        Some(u) => egui::Image::from_uri(u.to_string()),
        None => egui::Image::from_bytes("bytes://presence-icon.png", ICON_PNG),
    };
    ui.add(
        img.fit_to_exact_size(egui::vec2(size, size))
            .maintain_aspect_ratio(false)
            .rounding(rounding),
    )
    .rect
}

/// Nachbau der Discord-Aktivitätskarte
fn preview_card(ui: &mut egui::Ui, d: &CardData) {
    egui::Frame::none()
        .fill(CARD_HI)
        .rounding(12.0)
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(&d.header).size(13.0).strong());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let rect = image_box(ui, d.image.as_deref(), 86.0, 10.0);
                if let Some(small) = &d.small_image {
                    let c = rect.right_bottom() - egui::vec2(10.0, 10.0);
                    ui.painter().circle_filled(c, 15.0, CARD_HI);
                    let r = egui::Rect::from_center_size(c, egui::vec2(24.0, 24.0));
                    egui::Image::from_uri(small.clone())
                        .rounding(12.0)
                        .paint_at(ui, r);
                }
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(egui::RichText::new(&d.bold).size(15.0).strong());
                    for line in &d.lines {
                        ui.label(egui::RichText::new(line).size(13.0).color(mix(TEXT, MUTED, 0.3)));
                    }
                    if let Some(start) = d.timer_start {
                        ui.label(
                            egui::RichText::new(format!("🎮 {}", fmt_elapsed(now() - start)))
                                .monospace()
                                .color(ACCENT),
                        );
                    }
                    if let Some((start, end)) = d.progress {
                        let total = (end - start).max(1);
                        let pos = (now() - start).clamp(0, total);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(fmt_clock(pos)).size(12.0).monospace());
                            let w = (ui.available_width() - 50.0).max(60.0);
                            let (r, _) = ui.allocate_exact_size(egui::vec2(w, 4.0), egui::Sense::hover());
                            ui.painter().rect_filled(r, 2.0, WIDGET);
                            let mut filled = r;
                            filled.set_width(r.width() * pos as f32 / total as f32);
                            ui.painter().rect_filled(filled, 2.0, TEXT);
                            ui.label(egui::RichText::new(fmt_clock(total)).size(12.0).monospace());
                        });
                    }
                });
            });
            if !d.buttons.is_empty() {
                ui.add_space(6.0);
                for b in &d.buttons {
                    ui.add_sized(
                        egui::vec2(ui.available_width(), 30.0),
                        egui::Button::new(egui::RichText::new(b).size(13.0)).fill(WIDGET).rounding(8.0),
                    );
                }
            }
        });
}

// ───────────────────────────── Updates ─────────────────────────────

const RELEASES_API: &str = "https://api.github.com/repos/mikeywav/presence/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/mikeywav/presence/releases/latest";
/// Wie oft im Hintergrund nach Updates gesucht wird
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone)]
struct UpdateInfo {
    version: String,
    msi_url: Option<String>,
    page: String,
}

#[derive(Clone, Default, PartialEq)]
enum UpdState {
    #[default]
    Idle,
    Downloading,
    Failed(String),
}

fn parse_ver(s: &str) -> Vec<u32> {
    s.trim().trim_start_matches('v').split('.').map(|x| x.parse().unwrap_or(0)).collect()
}

/// Fragt das neueste GitHub-Release ab. Some(..) nur, wenn es neuer ist als diese Version.
fn check_update() -> Result<Option<UpdateInfo>, String> {
    let body = ureq::get(RELEASES_API)
        .set("User-Agent", "presence-app")
        .set("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(8))
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("no release")?;
    if parse_ver(tag) <= parse_ver(env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let msi_url = v["assets"].as_array().into_iter().flatten().find_map(|a| {
        let name = a["name"].as_str()?;
        if name.ends_with(".msi") && !name.contains("Personal") {
            a["browser_download_url"].as_str().map(String::from)
        } else {
            None
        }
    });
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches('v').to_string(),
        msi_url,
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
    }))
}

/// Lädt den neuen Installer herunter, startet ihn und beendet Presence
fn install_update(url: String, state: Arc<Mutex<UpdState>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let set = |st: UpdState| {
            if let Ok(mut s) = state.lock() {
                *s = st;
            }
            ctx.request_repaint();
        };
        set(UpdState::Downloading);
        let path = std::env::temp_dir().join("Presence-update.msi");
        let result = (|| -> Result<(), String> {
            let resp = ureq::get(&url)
                .set("User-Agent", "presence-app")
                .timeout(Duration::from_secs(180))
                .call()
                .map_err(|e| e.to_string())?;
            let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
            std::io::copy(&mut resp.into_reader(), &mut file).map_err(|e| e.to_string())?;
            drop(file);
            std::process::Command::new("msiexec")
                .arg("/i")
                .arg(&path)
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(())
        })();
        match result {
            // Installer läuft -> Presence beenden, damit die Datei ersetzt werden kann
            Ok(()) => {
                std::thread::sleep(Duration::from_millis(800));
                std::process::exit(0);
            }
            Err(e) => set(UpdState::Failed(e)),
        }
    });
}

// ───────────────────────────── UI ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Status,
    Media,
    Music,
    Extras,
}

struct App {
    cfg: Config,
    cur: Preset,
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    started_at: i64,
    selected: Option<usize>,
    autolaunch: Option<AutoLaunch>,
    autostart_on: bool,
    was_minimized: bool,
    tab: Tab,
    tab_changed: f64,
    toast: Option<(String, f64)>,
    app_info: Arc<Mutex<AppInfo>>,
    info_for: String,
    /// Erkannte Player für die Auswahl im Musik-Tab
    players: Arc<Mutex<Vec<String>>>,
    update: Arc<Mutex<Option<UpdateInfo>>>,
    upd_state: Arc<Mutex<UpdState>>,
    /// Meldungen vom manuellen Update-Check (werden als Toast gezeigt)
    upd_msg: Arc<Mutex<Option<String>>>,
    _tray: Option<TrayIcon>,
}

fn valid_id(id: &str) -> bool {
    id.len() >= 17 && id.chars().all(|c| c.is_ascii_digit())
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let cfg = load_config();
        let cur = cfg.last.clone();

        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        {
            let shared = shared.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || supervisor(rx, shared, ctx));
        }

        let tray = create_tray(ctx.clone(), tx.clone(), cfg.lang);
        let autolaunch = make_autolaunch();
        let autostart_on = autolaunch
            .as_ref()
            .and_then(|a| a.is_enabled().ok())
            .unwrap_or(false);

        let app = Self {
            cfg,
            cur,
            tx,
            shared,
            started_at: now(),
            selected: None,
            autolaunch,
            autostart_on,
            was_minimized: false,
            tab: Tab::Status,
            tab_changed: 0.0,
            toast: None,
            app_info: Arc::new(Mutex::new(AppInfo::default())),
            info_for: String::new(),
            players: {
                let p = Arc::new(Mutex::new(Vec::new()));
                refresh_players(p.clone(), ctx.clone());
                p
            },
            update: Arc::new(Mutex::new(None)),
            upd_state: Arc::new(Mutex::new(UpdState::Idle)),
            upd_msg: Arc::new(Mutex::new(None)),
            _tray: tray,
        };

        // Letzten aktiven Status wiederherstellen (auch beim Autostart)
        if app.cfg.active && !app.cfg.client_id.trim().is_empty() {
            app.send_apply();
        }

        // Im Hintergrund nach Updates suchen: beim Start und dann alle 6 Stunden
        {
            let slot = app.update.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(10));
                if let Ok(Some(u)) = check_update() {
                    if let Ok(mut s) = slot.lock() {
                        *s = Some(u);
                    }
                    ctx.request_repaint();
                }
                std::thread::sleep(UPDATE_EVERY);
            });
        }
        app
    }

    fn save(&mut self) {
        self.cfg.last = self.cur.clone();
        if let Ok(s) = serde_json::to_string_pretty(&self.cfg) {
            let _ = std::fs::write(config_path(), s);
        }
    }

    fn set_status(&self, st: Status) {
        if let Ok(mut s) = self.shared.lock() {
            s.status = st;
            s.connected = false;
        }
    }

    fn toast(&mut self, ctx: &egui::Context, msg: &str) {
        self.toast = Some((msg.to_string(), ctx.input(|i| i.time)));
    }

    fn offset_secs(p: &Preset) -> i64 {
        p.elapsed_hours as i64 * 3600 + p.elapsed_minutes as i64 * 60
    }

    fn send_apply(&self) {
        let p = &self.cfg.last;
        let offset = Self::offset_secs(p);
        // Mit eigener Zeit: Timer beginnt bei genau dieser Zeit und zählt ab jetzt weiter
        let started = if offset > 0 { now() - offset } else { self.started_at };
        let _ = self.tx.send(Cmd::Apply {
            id: self.cfg.client_id.trim().to_string(),
            preset: p.clone(),
            started,
        });
    }

    fn apply(&mut self, ctx: &egui::Context) {
        let id = self.cfg.client_id.trim();
        if id.is_empty() {
            self.set_status(Status::NeedId);
            return;
        }
        if !valid_id(id) {
            self.set_status(Status::BadId);
            return;
        }
        self.cfg.active = true;
        self.save();
        self.send_apply();
        let l = self.cfg.lang;
        self.toast(ctx, tr(l, "✔ Status gesetzt", "✔ Status set"));
    }

    fn clear(&mut self, ctx: &egui::Context) {
        self.cfg.active = false;
        self.save();
        let _ = self.tx.send(Cmd::Clear);
        let l = self.cfg.lang;
        self.toast(ctx, tr(l, "Status entfernt", "Status cleared"));
    }

    fn set_autostart(&mut self, on: bool) {
        let Some(a) = self.autolaunch.as_ref() else { return };
        let _ = if on { a.enable() } else { a.disable() };
        self.autostart_on = a.is_enabled().unwrap_or(on);
    }

    /// Daten für die Vorschau: was gerade in Discord läuft (Musik) oder was im Editor steht
    fn card_data(&self) -> CardData {
        let l = self.cfg.lang;
        let info = self.app_info.lock().map(|i| i.clone()).unwrap_or_default();
        let app_name = if info.name.is_empty() {
            tr(l, "Deine App", "Your app").to_string()
        } else {
            info.name.clone()
        };
        let p = &self.cur;
        let buttons: Vec<String> = [(&p.button1_label, &p.button1_url), (&p.button2_label, &p.button2_url)]
            .iter()
            .filter(|(l, u)| !l.trim().is_empty() && u.trim().starts_with("http"))
            .map(|(l, _)| l.trim().to_string())
            .collect();
        let small_image = resolve_image(&p.small_image, &info);
        let music = self.shared.lock().ok().and_then(|s| s.music.clone());

        if let (true, Some(m)) = (p.music_mode, music) {
            let header = if m.listening {
                format!("{} {}", tr(l, "Hört", "Listening to"), app_name)
            } else {
                tr(l, "Spielt", "Playing").to_string()
            };
            let mut lines = vec![m.state.clone()];
            if m.image.is_some() {
                lines.push(m.hover.clone());
            }
            return CardData {
                header,
                bold: m.details.clone(),
                lines: lines.into_iter().filter(|s| !s.is_empty()).collect(),
                image: m.image.clone(),
                small_image,
                timer_start: None,
                progress: (m.end > 0).then_some((m.start, m.end)),
                buttons,
            };
        }

        let lines = [&p.details, &p.state]
            .iter()
            .filter(|s| ok_len(s))
            .map(|s| s.trim().to_string())
            .collect();
        let offset = Self::offset_secs(p);
        CardData {
            header: tr(l, "Spielt", "Playing").to_string(),
            bold: app_name,
            lines,
            image: resolve_image(&p.large_image, &info),
            small_image,
            timer_start: p.show_elapsed.then(|| if offset > 0 { now() - offset } else { self.started_at }),
            progress: None,
            buttons,
        }
    }

    // ── Bereiche ──

    fn sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let l = self.cfg.lang;
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            image_box(ui, None, 34.0, 8.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(egui::RichText::new("Presence").size(18.0).strong());
                ui.label(
                    egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(11.0)
                        .color(MUTED),
                );
            });
        });
        ui.add_space(14.0);
        section_title(ui, "PRESETS");

        let mut load = None;
        let mut delete = None;
        egui::ScrollArea::vertical().max_height((ui.available_height() - 210.0).max(60.0)).show(ui, |ui| {
            if self.cfg.presets.is_empty() {
                ui.label(
                    egui::RichText::new(tr(l, "Noch keine Presets", "No presets yet"))
                        .size(12.0)
                        .color(MUTED),
                );
            }
            for (i, p) in self.cfg.presets.iter().enumerate() {
                let selected = self.selected == Some(i);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
                let hovering = ui.rect_contains_pointer(rect);
                let hover = ui.ctx().animate_bool_with_time(resp.id, hovering || selected, 0.12);
                ui.painter().rect_filled(rect, 8.0, mix(SIDEBAR, CARD_HI, hover));
                if selected {
                    let bar = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 7.0), egui::vec2(3.0, 18.0));
                    ui.painter().rect_filled(bar, 2.0, ACCENT);
                }
                ui.painter().text(
                    rect.left_center() + egui::vec2(12.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &p.name,
                    egui::FontId::proportional(14.0),
                    if selected { TEXT } else { mix(MUTED, TEXT, hover) },
                );
                // Löschen-Knopf rechts, nur beim Hovern
                let del = egui::Rect::from_center_size(rect.right_center() - egui::vec2(16.0, 0.0), egui::vec2(22.0, 22.0));
                let del_resp = ui.interact(del, resp.id.with("del"), egui::Sense::click());
                if hover > 0.5 {
                    ui.painter().text(
                        del.center(),
                        egui::Align2::CENTER_CENTER,
                        "🗑",
                        egui::FontId::proportional(13.0),
                        if del_resp.hovered() { egui::Color32::from_rgb(237, 66, 69) } else { MUTED },
                    );
                }
                if del_resp.clicked() {
                    delete = Some(i);
                } else if resp.clicked() {
                    load = Some(i);
                }
                if hovering {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        });
        if let Some(i) = load {
            self.cur = self.cfg.presets[i].clone();
            self.selected = Some(i);
            let msg = format!("{} „{}“", tr(l, "Geladen:", "Loaded:"), self.cur.name);
            self.toast(ctx, &msg);
        }
        if let Some(i) = delete {
            self.cfg.presets.remove(i);
            self.selected = None;
            self.save();
        }

        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.cur.name)
                .hint_text(tr(l, "Name für Preset", "Preset name"))
                .margin(egui::vec2(8.0, 5.0))
                .desired_width(f32::INFINITY),
        );
        if ui
            .add_sized(
                egui::vec2(ui.available_width(), 30.0),
                egui::Button::new(tr(l, "💾  Speichern", "💾  Save")).rounding(8.0),
            )
            .clicked()
            && !self.cur.name.trim().is_empty()
        {
            let name = self.cur.name.clone();
            match self.cfg.presets.iter().position(|p| p.name == name) {
                Some(i) => self.cfg.presets[i] = self.cur.clone(),
                None => self.cfg.presets.push(self.cur.clone()),
            }
            self.selected = self.cfg.presets.iter().position(|p| p.name == name);
            self.save();
            self.toast(ctx, tr(l, "💾 Preset gespeichert", "💾 Preset saved"));
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(egui::RichText::new(format!("by {CREDIT_NAME}")).size(11.0).color(MUTED));
                ui.hyperlink_to(egui::RichText::new("GitHub").size(11.0), GITHUB_URL);
            });
            if ui
                .add(
                    egui::Label::new(
                        egui::RichText::new(tr(l, "⟳ Nach Updates suchen", "⟳ Check for updates"))
                            .size(12.0)
                            .color(MUTED),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.check_update_now(ctx);
            }
            ui.add_space(4.0);
            let before = self.cfg.lang;
            egui::ComboBox::from_id_salt("lang")
                .width(ui.available_width())
                .selected_text(match self.cfg.lang {
                    Lang::De => "🌐  Deutsch",
                    Lang::En => "🌐  English (US)",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.cfg.lang, Lang::De, "Deutsch");
                    ui.selectable_value(&mut self.cfg.lang, Lang::En, "English (US)");
                });
            if self.cfg.lang != before {
                self.save();
            }
            let mut on = self.autostart_on;
            ui.add_enabled_ui(self.autolaunch.is_some(), |ui| {
                if toggle(ui, &mut on, tr(l, "Mit Windows starten", "Start with Windows")).changed() {
                    self.set_autostart(on);
                }
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.lang;
        let tabs = [
            (Tab::Status, tr(l, "Status", "Status")),
            (Tab::Media, tr(l, "Bilder & Buttons", "Images & buttons")),
            (Tab::Music, tr(l, "🎵 Musik", "🎵 Music")),
            (Tab::Extras, tr(l, "Extras", "Extras")),
        ];
        let mut sel = None;
        let mut clicked = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for (t, name) in tabs {
                let active = self.tab == t;
                let r = ui.add(
                    egui::Label::new(
                        egui::RichText::new(name)
                            .size(14.5)
                            .strong()
                            .color(if active { TEXT } else { MUTED }),
                    )
                    .sense(egui::Sense::click()),
                );
                if r.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if r.clicked() {
                    clicked = Some(t);
                }
                if active {
                    sel = Some(r.rect);
                }
            }
        });
        if let Some(r) = sel {
            // Gleitender Unterstrich unter dem aktiven Tab
            let ctx = ui.ctx().clone();
            let x = ctx.animate_value_with_time(egui::Id::new("tab_x"), r.left(), 0.22);
            let w = ctx.animate_value_with_time(egui::Id::new("tab_w"), r.width(), 0.22);
            let line = egui::Rect::from_min_size(egui::pos2(x, r.bottom() + 5.0), egui::vec2(w, 2.5));
            ui.painter().rect_filled(line, 2.0, ACCENT);
        }
        if let Some(t) = clicked {
            if t != self.tab {
                self.tab = t;
                self.tab_changed = ui.ctx().input(|i| i.time);
            }
        }
        ui.add_space(12.0);
    }

    fn tab_status(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.lang;
        if self.cfg.client_id.trim().is_empty() {
            card(ui, |ui| {
                ui.label(egui::RichText::new(tr(l, "👋 Erste Einrichtung", "👋 First-time setup")).strong().size(15.0));
                ui.label(tr(
                    l,
                    "1. Discord Developer Portal öffnen → \"New Application\"",
                    "1. Open the Discord Developer Portal → \"New Application\"",
                ));
                ui.hyperlink_to("   discord.com/developers/applications", "https://discord.com/developers/applications");
                ui.label(tr(
                    l,
                    "2. Der Name der Application steht fett in deinem Status.",
                    "2. The application's name is the bold title in your status.",
                ));
                ui.label(tr(
                    l,
                    "3. Application ID unter \"General Information\" kopieren und unten einfügen.",
                    "3. Copy the Application ID from \"General Information\" and paste it below.",
                ));
            });
            ui.add_space(10.0);
        }
        card(ui, |ui| {
            section_title(ui, "DISCORD");
            egui::Grid::new("main").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label(egui::RichText::new("Application ID").color(MUTED));
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 38.0).max(80.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.cfg.client_id)
                            .password(!self.cfg.show_id)
                            .hint_text(tr(l, "aus dem Developer Portal", "from the Developer Portal"))
                            .margin(egui::vec2(8.0, 5.0))
                            .desired_width(w),
                    );
                    let (icon, tip) = if self.cfg.show_id {
                        ("🙈", tr(l, "ID zensieren", "Hide ID"))
                    } else {
                        ("👁", tr(l, "ID anzeigen", "Show ID"))
                    };
                    if ui.button(icon).on_hover_text(tip).clicked() {
                        self.cfg.show_id = !self.cfg.show_id;
                        self.save();
                    }
                });
                ui.end_row();
                field_limited(ui, tr(l, "Zeile 1", "Line 1"), &mut self.cur.details, tr(l, "z.B. Ranked Match", "e.g. Ranked Match"), MAX_TEXT);
                field_limited(ui, tr(l, "Zeile 2", "Line 2"), &mut self.cur.state, tr(l, "z.B. In der Lobby", "e.g. In the lobby"), MAX_TEXT);
            });
        });
    }

    fn tab_media(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.lang;
        card(ui, |ui| {
            section_title(ui, tr(l, "BILDER", "IMAGES"));
            egui::Grid::new("assets").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                field_limited(ui, tr(l, "Großes Bild", "Large image"), &mut self.cur.large_image,
                    tr(l, "Asset-Name oder https://…png", "asset name or https://…png"), MAX_IMAGE);
                field_limited(ui, tr(l, "Kleines Bild", "Small image"), &mut self.cur.small_image,
                    tr(l, "Asset-Name oder https://…png", "asset name or https://…png"), MAX_IMAGE);
                field_limited(ui, tr(l, "Hover (klein)", "Hover (small)"), &mut self.cur.small_text, "", MAX_TEXT);
            });
            let note = tr(l, "Hover übers große Bild zeigt immer: made by mikey.wav · github.com/mikeywav",
                "Hovering the large image always shows: made by mikey.wav · github.com/mikeywav");
            ui.label(egui::RichText::new(note).size(12.0).color(MUTED));
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            section_title(ui, "BUTTONS");
            egui::Grid::new("buttons").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                field_limited(ui, tr(l, "Button 1 Text", "Button 1 label"), &mut self.cur.button1_label, tr(l, "z.B. GitHub", "e.g. GitHub"), MAX_BUTTON);
                field_limited(ui, "Button 1 URL", &mut self.cur.button1_url, "https://…", MAX_URL);
                field_limited(ui, tr(l, "Button 2 Text", "Button 2 label"), &mut self.cur.button2_label, "", MAX_BUTTON);
                field_limited(ui, "Button 2 URL", &mut self.cur.button2_url, "https://…", MAX_URL);
            });
            ui.label(
                egui::RichText::new(tr(
                    l,
                    "Deine eigenen Buttons siehst du in Discord nicht – nur andere.",
                    "You can't see your own buttons in Discord – only others can.",
                ))
                .size(12.0)
                .color(MUTED),
            );
        });
    }

    fn tab_music(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.lang;
        card(ui, |ui| {
            toggle(
                ui,
                &mut self.cur.music_mode,
                tr(l, "Wenn Musik läuft: Status durch den Song ersetzen", "While music plays: replace status with the song"),
            );
            ui.label(
                egui::RichText::new(tr(
                    l,
                    "Funktioniert mit Spotify, Mintify und jedem Player, der bei Windows als Mediaplayer auftaucht.",
                    "Works with Spotify, Mintify and any player that shows up as a Windows media player.",
                ))
                .size(12.0)
                .color(MUTED),
            );
        });
        ui.add_space(10.0);
        ui.add_enabled_ui(self.cur.music_mode, |ui| {
            card(ui, |ui| {
                section_title(ui, tr(l, "AUSSEHEN", "LAYOUT"));
                egui::Grid::new("music").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    field_limited(ui, tr(l, "Zeile 1", "Line 1"), &mut self.cur.music_details, "{title}", MAX_TEXT);
                    field_limited(ui, tr(l, "Zeile 2", "Line 2"), &mut self.cur.music_state, "{artist}", MAX_TEXT);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(tr(l, "Platzhalter:", "Placeholders:")).size(12.0).color(MUTED));
                    for ph in ["{title}", "{artist}", "{album}", "{app}"] {
                        // Klick fügt den Platzhalter in Zeile 1 ein
                        if ui.small_button(ph).on_hover_text(tr(l, "In Zeile 1 einfügen", "Insert into line 1")).clicked() {
                            if self.cur.music_details.trim().is_empty() {
                                self.cur.music_details = "{title}".into();
                            }
                            self.cur.music_details.push(' ');
                            self.cur.music_details.push_str(ph);
                        }
                    }
                });
            });
            ui.add_space(10.0);
            card(ui, |ui| {
                section_title(ui, "PLAYER");
                let any = tr(l, "Alle Player", "Any player");
                let mut list = self.players.lock().map(|p| p.clone()).unwrap_or_default();
                let cur = self.cur.music_player.trim().to_string();
                if !cur.is_empty() && !list.iter().any(|a| a.eq_ignore_ascii_case(&cur)) {
                    list.push(cur.clone()); // gespeicherter Player, gerade nicht offen
                }
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("player")
                        .width((ui.available_width() - 44.0).max(120.0))
                        .selected_text(if cur.is_empty() { format!("🎧  {any}") } else { format!("🎧  {cur}") })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.cur.music_player, String::new(), any);
                            for p in &list {
                                ui.selectable_value(&mut self.cur.music_player, p.clone(), p);
                            }
                        });
                    if ui
                        .button("⟳")
                        .on_hover_text(tr(l, "Player neu suchen", "Refresh players"))
                        .clicked()
                    {
                        refresh_players(self.players.clone(), ui.ctx().clone());
                    }
                });
                ui.label(
                    egui::RichText::new(tr(
                        l,
                        "Nur der gewählte Player zählt – z.B. Spotify, dann wird YouTube im Browser ignoriert. \
                         Player nicht in der Liste? Einmal kurz Musik darin starten und ⟳ drücken.",
                        "Only the selected player counts – e.g. Spotify, so YouTube in the browser is ignored. \
                         Player missing? Play something in it briefly and press ⟳.",
                    ))
                    .size(12.0)
                    .color(MUTED),
                );
            });
            ui.add_space(10.0);
            card(ui, |ui| {
                section_title(ui, tr(l, "OPTIONEN", "OPTIONS"));
                let mut cover = !self.cur.music_no_cover;
                if toggle(ui, &mut cover, tr(l, "Album-Cover als Bild", "Album cover as image")).changed() {
                    self.cur.music_no_cover = !cover;
                }
                let mut listening = !self.cur.music_as_playing;
                if toggle(ui, &mut listening, tr(l, "Als „Hört“ statt „Spielt“", "Show as \"Listening\" instead of \"Playing\"")).changed() {
                    self.cur.music_as_playing = !listening;
                }
                let mut progress = !self.cur.music_no_progress;
                if toggle(ui, &mut progress, tr(l, "Songfortschritt anzeigen", "Show song progress")).changed() {
                    self.cur.music_no_progress = !progress;
                }
            });
        });
    }

    fn tab_extras(&mut self, ui: &mut egui::Ui) {
        let l = self.cfg.lang;
        card(ui, |ui| {
            section_title(ui, tr(l, "LAUFZEIT", "ELAPSED TIME"));
            toggle(ui, &mut self.cur.show_elapsed, tr(l, "Laufzeit anzeigen", "Show elapsed time"));
            ui.add_enabled_ui(self.cur.show_elapsed, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tr(l, "Startet bei", "Starts at")).color(MUTED));
                    ui.add(egui::DragValue::new(&mut self.cur.elapsed_hours).range(0..=99_999).suffix(tr(l, " Std", " h")));
                    ui.add(egui::DragValue::new(&mut self.cur.elapsed_minutes).range(0..=59).suffix(tr(l, " Min", " min")));
                    if ui.button(tr(l, "↺ Zurücksetzen", "↺ Reset")).clicked() {
                        self.started_at = now();
                        self.cur.elapsed_hours = 0;
                        self.cur.elapsed_minutes = 0;
                    }
                });
            });
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            section_title(ui, "PARTY");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.cur.party_size).range(0..=99));
                ui.label(egui::RichText::new(tr(l, "von", "of")).color(MUTED));
                ui.add(egui::DragValue::new(&mut self.cur.party_max).range(0..=99));
                ui.label(egui::RichText::new(tr(l, "(0 = aus)", "(0 = off)")).size(12.0).color(MUTED));
            });
        });
    }

    fn check_update_now(&self, ctx: &egui::Context) {
        let (slot, msg, ctx, l) = (self.update.clone(), self.upd_msg.clone(), ctx.clone(), self.cfg.lang);
        std::thread::spawn(move || {
            let text = match check_update() {
                Ok(Some(u)) => {
                    let t = format!("⬆ {} v{}", tr(l, "Update verfügbar:", "Update available:"), u.version);
                    if let Ok(mut s) = slot.lock() {
                        *s = Some(u);
                    }
                    t
                }
                Ok(None) => format!("✔ {} (v{})", tr(l, "Du hast die neueste Version", "You're up to date"), env!("CARGO_PKG_VERSION")),
                Err(_) => tr(l, "Update-Check fehlgeschlagen (offline?)", "Update check failed (offline?)").to_string(),
            };
            if let Ok(mut m) = msg.lock() {
                *m = Some(text);
            }
            ctx.request_repaint();
        });
    }

    /// Hinweis oben, wenn eine neue Version auf GitHub liegt
    fn update_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let l = self.cfg.lang;
        let Some(u) = self.update.lock().ok().and_then(|u| u.clone()) else { return };
        let state = self.upd_state.lock().map(|s| s.clone()).unwrap_or_default();
        let t = ctx.animate_bool_with_time(egui::Id::new("upd_banner"), true, 0.35);
        ui.set_opacity(t);
        egui::Frame::none()
            .fill(mix(CARD, ACCENT, 0.10))
            .rounding(12.0)
            .stroke(egui::Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.7)))
            .inner_margin(egui::Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "⬆  {} v{}  ({} v{})",
                            tr(l, "Neue Version verfügbar:", "New version available:"),
                            u.version,
                            tr(l, "du hast", "you have"),
                            env!("CARGO_PKG_VERSION")
                        ))
                        .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        match (&state, &u.msi_url) {
                            (UpdState::Downloading, _) => {
                                ui.label(tr(l, "Wird heruntergeladen …", "Downloading …"));
                                ui.spinner();
                            }
                            (_, Some(url)) => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(tr(l, "Jetzt updaten", "Update now")).strong().color(BG),
                                        )
                                        .fill(ACCENT)
                                        .rounding(8.0),
                                    )
                                    .clicked()
                                {
                                    install_update(url.clone(), self.upd_state.clone(), ctx.clone());
                                }
                                ui.hyperlink_to(tr(l, "Was ist neu?", "What's new?"), &u.page);
                            }
                            (_, None) => {
                                ui.hyperlink_to(tr(l, "Zum Download", "Download"), &u.page);
                            }
                        }
                    });
                });
                if let UpdState::Failed(e) = &state {
                    ui.label(
                        egui::RichText::new(format!("{} {e}", tr(l, "Update fehlgeschlagen:", "Update failed:")))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(250, 166, 26)),
                    );
                }
            });
        ui.set_opacity(1.0);
        ui.add_space(12.0);
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((msg, t0)) = self.toast.clone() else { return };
        let age = ctx.input(|i| i.time) - t0;
        const LIFE: f64 = 2.4;
        if age > LIFE {
            self.toast = None;
            return;
        }
        // Rein-/Rausgleiten mit Fade
        let fade_in = (age / 0.2).min(1.0) as f32;
        let fade_out = ((LIFE - age) / 0.35).min(1.0) as f32;
        let a = fade_in.min(fade_out);
        let ease = 1.0 - (1.0 - a).powi(3);
        let screen = ctx.screen_rect();
        let pos = egui::pos2(screen.center().x, screen.bottom() - 56.0 + (1.0 - ease) * 24.0);
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(pos)
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_opacity(a);
                egui::Frame::none()
                    .fill(CARD_HI)
                    .rounding(20.0)
                    .stroke(egui::Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.6)))
                    .inner_margin(egui::Margin::symmetric(16.0, 8.0))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 6.0),
                        blur: 18.0,
                        spread: 0.0,
                        color: egui::Color32::from_black_alpha(140),
                    })
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(msg).strong());
                    });
            });
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let l = self.cfg.lang;
        let time = ctx.input(|i| i.time);
        if let Some(m) = self.upd_msg.lock().ok().and_then(|mut m| m.take()) {
            self.toast(ctx, &m);
        }

        if self._tray.is_some() {
            // X-Button -> nur verstecken, Programm läuft im Tray weiter
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                hide_window(ctx);
            }
            // Minimieren (_) -> ins Tray. Nur beim echten Wechsel auf "minimiert"
            // und nicht direkt nach dem Öffnen aus dem Tray (Windows meldet den
            // Zustand verzögert, sonst klappt das Fenster sofort wieder zu).
            let minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
            let just_shown = now_ms().saturating_sub(LAST_SHOW.load(Ordering::Relaxed)) < 1500;
            if minimized && !self.was_minimized && !just_shown {
                hide_window(ctx);
            }
            self.was_minimized = minimized;
        }

        // Name + Bilder der Application für die Vorschau holen, sobald eine gültige ID drin ist
        let id = self.cfg.client_id.trim().to_string();
        if valid_id(&id) && id != self.info_for {
            self.info_for = id.clone();
            fetch_app_info(id, self.app_info.clone(), ctx.clone());
        }

        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(200.0)
            .frame(
                egui::Frame::none()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(14.0, 0.0))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| self.sidebar(ui, ctx));

        // Statuszeile mit (bei Verbindung) pulsierendem Punkt
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::none()
                    .fill(SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(14.0, 8.0))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                let (status, connected) = self
                    .shared
                    .lock()
                    .map(|s| (s.status.clone(), s.connected))
                    .unwrap_or_default();
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    let c = rect.center();
                    let on = ctx.animate_bool_with_time(egui::Id::new("conn"), connected, 0.4);
                    let color = mix(MUTED, ACCENT, on);
                    if connected {
                        let pulse = ((time * 2.2).sin() * 0.5 + 0.5) as f32;
                        ui.painter().circle_filled(c, 4.0 + 3.5 * pulse, ACCENT.gamma_multiply(0.25 * (1.0 - pulse)));
                    }
                    ui.painter().circle_filled(c, 4.0, color);
                    ui.label(egui::RichText::new(status_text(l, &status)).size(13.0));
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(22.0, 16.0)))
            .show(ctx, |ui| {
                // Sanftes Einblenden beim Start
                let fade = (time / 0.45).min(1.0) as f32;
                ui.set_opacity(fade);
                self.update_banner(ui, ctx);
                ui.set_opacity(fade);

                ui.columns(2, |cols| {
                    // ── Links: Editor ──
                    let ui = &mut cols[0];
                    self.tab_bar(ui);
                    let t = ((time - self.tab_changed) / 0.22).clamp(0.0, 1.0) as f32;
                    egui::ScrollArea::vertical().id_salt("editor").show(ui, |ui| {
                        ui.set_opacity(fade * t);
                        // Inhalt rutscht beim Tabwechsel leicht nach oben
                        ui.add_space((1.0 - t) * 10.0);
                        match self.tab {
                            Tab::Status => self.tab_status(ui),
                            Tab::Media => self.tab_media(ui),
                            Tab::Music => self.tab_music(ui),
                            Tab::Extras => self.tab_extras(ui),
                        }
                        ui.add_space(14.0);
                    });

                    // ── Rechts: Live-Vorschau + Aktionen ──
                    let ui = &mut cols[1];
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(tr(l, "LIVE-VORSCHAU", "LIVE PREVIEW")).size(13.0).strong().color(MUTED));
                    ui.add_space(6.0);
                    let data = self.card_data();
                    preview_card(ui, &data);
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, tr(l, "▶  Status setzen", "▶  Set status")).clicked() {
                            self.apply(ctx);
                        }
                        if secondary_button(ui, tr(l, "Entfernen", "Clear")).clicked() {
                            self.clear(ctx);
                        }
                    });
                    ui.add_space(6.0);
                    if ui
                        .add(egui::Label::new(
                            egui::RichText::new(tr(l, "⤵ Ins Tray (läuft weiter)", "⤵ To tray (keeps running)"))
                                .size(12.0)
                                .color(MUTED),
                        ).sense(egui::Sense::click()))
                        .clicked()
                        && self._tray.is_some()
                    {
                        hide_window(ctx);
                    }
                });

                if t_animating(time, self.tab_changed) || fade < 1.0 {
                    ctx.request_repaint();
                }
            });

        self.draw_toast(ctx);

        // Timer in der Vorschau / pulsierender Punkt: nur neu zeichnen, wenn sichtbar
        if window_visible() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        quit_app(&self.tx);
    }
}

fn t_animating(time: f64, changed: f64) -> bool {
    time - changed < 0.25
}

fn main() -> eframe::Result<()> {
    let is_autostart = std::env::args().any(|a| a == AUTOSTART_ARG);
    // Läuft schon? -> vorhandenes Fenster zeigen (außer beim Autostart) und beenden
    if !ensure_single_instance(!is_autostart) {
        return Ok(());
    }
    ensure_start_menu_shortcut();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 620.0])
            .with_min_inner_size([820.0, 520.0])
            .with_title(window_title())
            .with_icon(Arc::new(window_icon()))
            .with_visible(!is_autostart), // Autostart -> unsichtbar im Tray starten
        ..Default::default()
    };
    eframe::run_native(
        "Presence",
        options,
        Box::new(move |cc| {
            // Fenster-Handle merken, damit das Tray das Fenster wieder einblenden kann
            {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = cc.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        HWND.store(w.hwnd.get(), Ordering::Relaxed);
                    }
                }
            }
            egui_extras::install_image_loaders(&cc.egui_ctx);
            apply_theme(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}
