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
/// Wie oft der Hintergrund-Thread den Status erneuert / neu verbindet
const HEARTBEAT: Duration = Duration::from_secs(15);
/// Im Musik-Modus: wie oft der aktuelle Song abgefragt wird
const MUSIC_POLL: Duration = Duration::from_secs(4);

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
fn now_playing() -> Option<Track> {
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
        let Ok(props) = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()) else { continue };
        let title = props.Title().map(|h| h.to_string()).unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
        let album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
        let app = s
            .SourceAppUserModelId()
            .map(|h| clean_app(&h.to_string()))
            .unwrap_or_default();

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
fn now_playing() -> Option<Track> {
    None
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
    start: i64,
    end: i64,
}

impl MusicView {
    fn new(p: &Preset, t: &Track, covers: &mut HashMap<String, Option<String>>) -> Self {
        let own_image = Some(p.large_image.trim().to_string()).filter(|s| !s.is_empty());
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
            image,
            start,
            end,
        }
    }

    /// Ändert sich nur bei Songwechsel / Spulen -> sonst kein unnötiges Update
    fn key(&self) -> String {
        format!("{}|{}|{:?}|{}", self.details, self.state, self.image, self.start / 3)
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
            buttons.push(activity::Button::new(l.trim(), u.trim()));
        }
    }
    if !buttons.is_empty() {
        act = act.buttons(buttons);
    }
    act
}

fn build_activity(p: &Preset, started: i64) -> activity::Activity<'_> {
    let mut act = activity::Activity::new();
    if ok_len(&p.details) {
        act = act.details(p.details.trim());
    }
    if ok_len(&p.state) {
        act = act.state(p.state.trim());
    }

    let mut assets = activity::Assets::new();
    let mut has_assets = false;
    if !p.large_image.trim().is_empty() {
        assets = assets.large_image(p.large_image.trim()).large_text(CREDIT_HOVER);
        has_assets = true;
    }
    if !p.small_image.trim().is_empty() {
        assets = assets.small_image(p.small_image.trim());
        has_assets = true;
        if ok_len(&p.small_text) {
            assets = assets.small_text(p.small_text.trim());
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
        assets = assets.large_image(img).large_text(CREDIT_HOVER);
        has_assets = true;
    }
    if !p.small_image.trim().is_empty() {
        assets = assets.small_image(p.small_image.trim());
        has_assets = true;
        if ok_len(&p.small_text) {
            assets = assets.small_text(p.small_text.trim());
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
    let mut last_key = String::new();
    let mut last_sent = Instant::now();

    let set = |status: Status, connected: bool| {
        if let Ok(mut s) = shared.lock() {
            s.status = status;
            s.connected = connected;
        }
        ctx.request_repaint();
    };

    loop {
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
                set(Status::Removed, client.is_some());
                continue;
            }
            Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => {
                if let Some((_, mut c)) = client.take() {
                    let _ = c.clear_activity();
                    let _ = c.close();
                }
                std::process::exit(0);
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

        if client.is_none() {
            match DiscordIpcClient::new(&id).and_then(|mut c| {
                c.connect()?;
                Ok(c)
            }) {
                Ok(c) => {
                    client = Some((id.clone(), c));
                    last_key.clear();
                }
                Err(e) => {
                    set(Status::Waiting(e.to_string()), false);
                    continue;
                }
            }
        }

        let track = if preset.music_mode { now_playing() } else { None };
        let view = track.as_ref().map(|t| MusicView::new(&preset, t, &mut covers));
        let key = view.as_ref().map(|v| v.key()).unwrap_or_else(|| "base".into());

        // Nichts geändert und letzte Aktualisierung frisch -> nicht spammen (Discord-Limit)
        if key == last_key && last_sent.elapsed() < HEARTBEAT {
            continue;
        }

        let (_, c) = client.as_mut().unwrap();
        let res = match &view {
            Some(v) => c.set_activity(build_music_activity(&preset, v)),
            None => c.set_activity(build_activity(&preset, started)),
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
            let _ = tx.send(Cmd::Quit);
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

// ───────────────────────────── UI ─────────────────────────────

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
    _tray: Option<TrayIcon>,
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
            std::thread::spawn(move || worker(rx, shared, ctx));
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
            _tray: tray,
        };

        // Letzten aktiven Status wiederherstellen (auch beim Autostart)
        if app.cfg.active && !app.cfg.client_id.trim().is_empty() {
            app.send_apply();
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

    fn send_apply(&self) {
        let p = &self.cfg.last;
        let offset = p.elapsed_hours as i64 * 3600 + p.elapsed_minutes as i64 * 60;
        // Mit eigener Zeit: Timer beginnt bei genau dieser Zeit und zählt ab jetzt weiter
        let started = if offset > 0 { now() - offset } else { self.started_at };
        let _ = self.tx.send(Cmd::Apply {
            id: self.cfg.client_id.trim().to_string(),
            preset: p.clone(),
            started,
        });
    }

    fn apply(&mut self) {
        let id = self.cfg.client_id.trim();
        if id.is_empty() {
            self.set_status(Status::NeedId);
            return;
        }
        if !id.chars().all(|c| c.is_ascii_digit()) || id.len() < 17 {
            self.set_status(Status::BadId);
            return;
        }
        self.cfg.active = true;
        self.save();
        self.send_apply();
    }

    fn clear(&mut self) {
        self.cfg.active = false;
        self.save();
        let _ = self.tx.send(Cmd::Clear);
    }

    fn set_autostart(&mut self, on: bool) {
        let Some(a) = self.autolaunch.as_ref() else { return };
        let _ = if on { a.enable() } else { a.disable() };
        self.autostart_on = a.is_enabled().unwrap_or(on);
    }
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    ui.end_row();
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let l = self.cfg.lang;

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

        // ── Presets (links) ──
        egui::SidePanel::left("presets").resizable(false).exact_width(175.0).show(ctx, |ui| {
            ui.heading("Presets");
            ui.separator();
            let mut load = None;
            let mut delete = None;
            for (i, p) in self.cfg.presets.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.selected == Some(i), &p.name).clicked() {
                        load = Some(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("🗑").clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = load {
                self.cur = self.cfg.presets[i].clone();
                self.selected = Some(i);
            }
            if let Some(i) = delete {
                self.cfg.presets.remove(i);
                self.selected = None;
                self.save();
            }
            ui.separator();
            ui.label(tr(l, "Name:", "Name:"));
            ui.text_edit_singleline(&mut self.cur.name);
            if ui.button(tr(l, "💾 Als Preset speichern", "💾 Save as preset")).clicked()
                && !self.cur.name.trim().is_empty()
            {
                let name = self.cur.name.clone();
                match self.cfg.presets.iter().position(|p| p.name == name) {
                    Some(i) => self.cfg.presets[i] = self.cur.clone(),
                    None => self.cfg.presets.push(self.cur.clone()),
                }
                self.save();
            }

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(4.0);
                let mut on = self.autostart_on;
                if ui
                    .add_enabled(
                        self.autolaunch.is_some(),
                        egui::Checkbox::new(&mut on, tr(l, "Mit Windows starten", "Start with Windows")),
                    )
                    .changed()
                {
                    self.set_autostart(on);
                }
            });
        });

        // ── Statuszeile (unten) ──
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let (status, connected) = self
                .shared
                .lock()
                .map(|s| (s.status.clone(), s.connected))
                .unwrap_or_default();
            ui.horizontal(|ui| {
                let color = if connected {
                    egui::Color32::from_rgb(87, 242, 135)
                } else {
                    egui::Color32::GRAY
                };
                ui.colored_label(color, "●");
                ui.label(status_text(l, &status));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.hyperlink_to("GitHub", GITHUB_URL);
                    ui.weak(format!("made by {CREDIT_NAME} · Discord {DISCORD_HANDLE} ·"));
                });
            });
        });

        // ── Hauptbereich ──
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Custom Game Status");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let before = self.cfg.lang;
                        egui::ComboBox::from_id_salt("lang")
                            .selected_text(match self.cfg.lang {
                                Lang::De => "🌐 Deutsch",
                                Lang::En => "🌐 English (US)",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.cfg.lang, Lang::De, "Deutsch");
                                ui.selectable_value(&mut self.cfg.lang, Lang::En, "English (US)");
                            });
                        if self.cfg.lang != before {
                            self.save();
                        }
                    });
                });
                ui.add_space(6.0);

                // Kurze Anleitung für neue Nutzer, solange noch keine Application ID eingetragen ist
                if self.cfg.client_id.trim().is_empty() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.strong(tr(l, "👋 Erste Einrichtung (1 Minute)", "👋 First-time setup (1 minute)"));
                        ui.label(tr(
                            l,
                            "1. Öffne das Discord Developer Portal und klick auf \"New Application\".",
                            "1. Open the Discord Developer Portal and click \"New Application\".",
                        ));
                        ui.hyperlink_to(
                            "   → discord.com/developers/applications",
                            "https://discord.com/developers/applications",
                        );
                        ui.label(tr(
                            l,
                            "2. Der Name der Application ist das, was fett im Status steht.",
                            "2. The application's name is the bold title shown in your status.",
                        ));
                        ui.label(tr(
                            l,
                            "3. Unter \"General Information\" die Application ID kopieren und hier einfügen.",
                            "3. Copy the Application ID from \"General Information\" and paste it below.",
                        ));
                        ui.label(tr(
                            l,
                            "4. Felder ausfüllen → \"▶ Status setzen\". Discord muss dabei offen sein.",
                            "4. Fill in the fields → \"▶ Set status\". Discord must be running.",
                        ));
                    });
                    ui.add_space(6.0);
                }

                egui::Grid::new("main").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("Application ID");
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 34.0).max(80.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cfg.client_id)
                                .password(!self.cfg.show_id)
                                .hint_text(tr(l, "aus dem Developer Portal", "from the Developer Portal"))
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
                    field(ui, tr(l, "Details (Zeile 1)", "Details (line 1)"), &mut self.cur.details,
                        tr(l, "z.B. Ranked Match", "e.g. Ranked Match"));
                    field(ui, tr(l, "State (Zeile 2)", "State (line 2)"), &mut self.cur.state,
                        tr(l, "z.B. In der Lobby", "e.g. In the lobby"));
                });

                ui.add_space(8.0);
                ui.collapsing(tr(l, "🖼 Bilder (Asset-Keys oder https-URLs)", "🖼 Images (asset keys or https URLs)"), |ui| {
                    egui::Grid::new("assets").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        field(ui, tr(l, "Großes Bild", "Large image"), &mut self.cur.large_image,
                            tr(l, "asset_key oder https://…png", "asset_key or https://…png"));
                        field(ui, tr(l, "Kleines Bild", "Small image"), &mut self.cur.small_image,
                            tr(l, "asset_key oder https://…png", "asset_key or https://…png"));
                        field(ui, tr(l, "Hover-Text", "Hover text"), &mut self.cur.small_text, "");
                    });
                    ui.small(tr(
                        l,
                        "Beim Hovern übers große Bild steht immer: made by mikey.wav · github.com/mikeywav",
                        "Hovering the large image always shows: made by mikey.wav · github.com/mikeywav",
                    ));
                });

                ui.collapsing(tr(l, "🔗 Buttons (max. 2)", "🔗 Buttons (max. 2)"), |ui| {
                    egui::Grid::new("buttons").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        field(ui, tr(l, "Button 1 Text", "Button 1 label"), &mut self.cur.button1_label,
                            tr(l, "z.B. GitHub", "e.g. GitHub"));
                        field(ui, "Button 1 URL", &mut self.cur.button1_url, "https://…");
                        field(ui, tr(l, "Button 2 Text", "Button 2 label"), &mut self.cur.button2_label, "");
                        field(ui, "Button 2 URL", &mut self.cur.button2_url, "https://…");
                    });
                    ui.small(tr(
                        l,
                        "Hinweis: Deine eigenen Buttons siehst du selbst nicht, nur andere.",
                        "Note: you can't see your own buttons – only others can.",
                    ));
                });

                ui.collapsing(tr(l, "🎵 Musik (Spotify, Mintify …)", "🎵 Music (Spotify, Mintify …)"), |ui| {
                    ui.checkbox(
                        &mut self.cur.music_mode,
                        tr(
                            l,
                            "Wenn Musik läuft: Status durch den aktuellen Song ersetzen",
                            "While music is playing: replace status with the current song",
                        ),
                    );
                    ui.add_enabled_ui(self.cur.music_mode, |ui| {
                        egui::Grid::new("music").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                            field(ui, tr(l, "Zeile 1", "Line 1"), &mut self.cur.music_details, "{title}");
                            field(ui, tr(l, "Zeile 2", "Line 2"), &mut self.cur.music_state, "{artist}");
                        });
                        ui.small(tr(
                            l,
                            "Platzhalter: {title} {artist} {album} {app} – z.B. \"🎧 {title}\" oder \"von {artist}\"",
                            "Placeholders: {title} {artist} {album} {app} – e.g. \"🎧 {title}\" or \"by {artist}\"",
                        ));
                        ui.add_space(4.0);
                        let mut cover = !self.cur.music_no_cover;
                        if ui.checkbox(&mut cover, tr(l, "Album-Cover als Bild (sonst dein großes Bild)",
                            "Album cover as image (otherwise your large image)")).changed()
                        {
                            self.cur.music_no_cover = !cover;
                        }
                        let mut listening = !self.cur.music_as_playing;
                        if ui.checkbox(&mut listening, tr(l, "Als „Hört“ statt „Spielt“ anzeigen",
                            "Show as \"Listening\" instead of \"Playing\"")).changed()
                        {
                            self.cur.music_as_playing = !listening;
                        }
                        let mut progress = !self.cur.music_no_progress;
                        if ui.checkbox(&mut progress, tr(l, "Songfortschritt anzeigen (1:23 / 3:45)",
                            "Show song progress (1:23 / 3:45)")).changed()
                        {
                            self.cur.music_no_progress = !progress;
                        }
                        ui.small(tr(
                            l,
                            "Läuft keine Musik oder ist sie pausiert, wird dein normaler Status gezeigt. \
                             Der fette Name oben ist immer der Name deiner Application.",
                            "When nothing is playing or music is paused, your normal status is shown. \
                             The bold title is always your application's name.",
                        ));
                    });
                });

                ui.collapsing(tr(l, "⏱ Extras", "⏱ Extras"), |ui| {
                    ui.checkbox(
                        &mut self.cur.show_elapsed,
                        tr(l, "Laufzeit anzeigen (\"00:12 elapsed\")", "Show elapsed time (\"00:12 elapsed\")"),
                    );
                    ui.add_enabled_ui(self.cur.show_elapsed, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(tr(l, "Startet bei:", "Starts at:"));
                            ui.add(egui::DragValue::new(&mut self.cur.elapsed_hours).range(0..=99_999)
                                .suffix(tr(l, " Std", " h")));
                            ui.add(egui::DragValue::new(&mut self.cur.elapsed_minutes).range(0..=59)
                                .suffix(tr(l, " Min", " min")));
                            ui.small(tr(l, "(0 = ab jetzt)", "(0 = from now)"));
                        });
                    });
                    if ui.button(tr(l, "Timer zurücksetzen", "Reset timer")).clicked() {
                        self.started_at = now();
                    }
                    ui.horizontal(|ui| {
                        ui.label("Party:");
                        ui.add(egui::DragValue::new(&mut self.cur.party_size).range(0..=99));
                        ui.label(tr(l, "von", "of"));
                        ui.add(egui::DragValue::new(&mut self.cur.party_max).range(0..=99));
                        ui.small(tr(l, "(0 = aus)", "(0 = off)"));
                    });
                });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(tr(l, "▶ Status setzen", "▶ Set status")).min_size([130.0, 30.0].into()))
                        .clicked()
                    {
                        self.apply();
                    }
                    if ui
                        .add(egui::Button::new(tr(l, "✖ Entfernen", "✖ Clear")).min_size([100.0, 30.0].into()))
                        .clicked()
                    {
                        self.clear();
                    }
                    if ui.button(tr(l, "Ins Tray", "To tray")).clicked() && self._tray.is_some() {
                        hide_window(ctx);
                    }
                });
                ui.add_space(4.0);
                ui.small(tr(
                    l,
                    "X und Minimieren schicken das Fenster ins Tray – beenden per Rechtsklick aufs Tray-Icon.",
                    "X and minimize send the window to the tray – quit via right-click on the tray icon.",
                ));
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        let _ = self.tx.send(Cmd::Quit);
        std::thread::sleep(Duration::from_millis(200));
    }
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
            .with_inner_size([680.0, 600.0])
            .with_min_inner_size([560.0, 440.0])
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
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(App::new(&cc.egui_ctx)))
        }),
    )
}
