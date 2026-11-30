#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use brisk_core::{
    api::{Client, SearchHit},
    cache::{Cache, Version},
    socket,
    types::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Arc, Mutex,
    },
};
use tauri::{
    async_runtime,
    image::Image,
    ipc::{InvokeBody, Request, Response},
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State, UserAttentionType, WindowEvent,
};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

mod autostart;

const SERVICE: &str = "brisk";
const MAX_UPLOAD: usize = 100 * 1024 * 1024;
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray.png");
const TRAY_ICON_UNREAD: &[u8] = include_bytes!("../icons/tray-unread.png");

struct Session {
    client: Client,
    cache: Mutex<Cache>,
    me: String,
    users: Mutex<HashMap<String, String>>,
    /// channel id -> (label, is_dm)
    chans: Mutex<HashMap<String, (String, bool)>>,
    /// channel the user is looking at (for notification suppression)
    current: Mutex<String>,
    /// per-channel mute mode: "muted" | "mentions" (absent = notify for everything).
    /// Local to Brisk (Slack's API can't see or set mute), persisted per workspace.
    mute: Mutex<HashMap<String, String>>,
    mute_path: PathBuf,
    /// user id -> profile picture URL (public CDN links, no token needed)
    avatars: Mutex<HashMap<String, String>>,
    /// user id -> (status emoji, status text), as of when we connected (live changes arrive as `user_change`)
    statuses: Mutex<HashMap<String, (String, String)>>,
    bots: HashSet<String>,
    /// who is active right now, for the DM partners the UI asked about; and when each was last checked
    presence: Mutex<HashMap<String, bool>>,
    tracked: Mutex<Vec<String>>,
    checked: Mutex<HashMap<String, std::time::Instant>>,
    /// state of the live (Socket Mode) connection, shown in the UI
    rt: Mutex<Rt>,
    /// the last notification decisions, so "why didn't I get one?" has an answer
    notif_log: Mutex<VecDeque<NotifLog>>,
    /// keyword alerts + do-not-disturb, persisted per workspace
    settings: Mutex<Settings>,
    settings_path: PathBuf,
    /// followed threads with unread replies. Local to Brisk: Slack has no public thread-read API.
    threads: Mutex<Vec<ThreadUnread>>,
    threads_path: PathBuf,
    /// "channel|thread_ts" -> do we follow it (we wrote or started it, or were mentioned in it)
    following: Mutex<HashMap<String, bool>>,
    /// the thread panel the user has open, so replies they're looking at don't count as unread
    viewing_thread: Mutex<Option<(String, String)>>,
    /// guards the background unread scan so only one runs at a time
    scanning: AtomicBool,
}

#[derive(Default)]
struct AppState {
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    muted: Arc<AtomicBool>,
    /// background tasks of the current connection (realtime loop, DND ticker); aborted on re-connect/sign-out
    tasks: Mutex<Vec<async_runtime::JoinHandle<()>>>,
    /// what the tray shows
    unread: AtomicU32,
    dnd_active: AtomicBool,
    /// turned off in Settings: presence is then never requested from Slack
    presence_off: Arc<AtomicBool>,
    /// false if the tray icon couldn't be created (no taskbar yet, Explorer restarting, ...)
    tray_ok: AtomicBool,
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn secret(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, name).map_err(err)
}

#[tauri::command]
fn get_autostart() -> bool {
    autostart::is_enabled()
}

#[tauri::command]
fn set_autostart(enabled: bool) -> Result<(), String> {
    autostart::set(enabled)
}

/// Removes everything Brisk keeps outside its own folders: the saved Slack sign-in (Windows Credential
/// Manager) and the start-with-Windows entry. The uninstaller runs `brisk-app.exe --cleanup` for this;
/// its folders (settings, cached messages, browser profile) are removed by the uninstaller itself.
fn cleanup() {
    for name in ["user", "app"] {
        if let Ok(entry) = keyring::Entry::new(SERVICE, name) {
            let _ = entry.delete_credential(); // "no entry" is fine
        }
    }
    let _ = autostart::set(false);
}

#[tauri::command]
fn has_tokens() -> bool {
    ["user", "app"].iter().all(|n| secret(n).and_then(|e| e.get_password().map_err(err)).is_ok())
}

/// Validates the tokens against Slack before storing them in Windows Credential Manager.
#[tauri::command]
async fn save_tokens(user: String, app: String) -> Result<(), String> {
    let (user, app) = (user.trim().to_string(), app.trim().to_string());
    if !user.starts_with("xoxp-") || !app.starts_with("xapp-") {
        return Err("Expected a user token (xoxp-…) and an app token (xapp-…)".into());
    }
    // check both tokens with Slack now, and say which one is wrong (the UI points at that field)
    Client::new(user.clone()).auth_test().await.map_err(|e| format!("user token: {e}"))?;
    Client::new(app.clone()).socket_url().await.map_err(|e| format!("app token: {e}"))?;
    secret("user")?.set_password(&user).map_err(err)?;
    secret("app")?.set_password(&app).map_err(err)?;
    Ok(())
}

#[tauri::command]
async fn sign_out(state: State<'_, AppState>) -> Result<(), String> {
    for n in ["user", "app"] {
        let _ = secret(n)?.delete_credential();
    }
    for t in state.tasks.lock().unwrap().drain(..) {
        t.abort();
    }
    *state.session.lock().await = None;
    Ok(())
}

// ---------- live connection + notification diagnostics ----------

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Clone, Default, Serialize)]
struct Rt {
    /// "connecting" | "connected" | "retrying" | "offline"
    state: String,
    error: Option<String>,
    last_event: Option<i64>,
    since: i64,
}

fn set_rt(app: &AppHandle, s: &Session, state: &str, error: Option<String>) {
    let snap = {
        let mut rt = s.rt.lock().unwrap();
        rt.state = state.into();
        rt.error = error;
        rt.since = now_secs();
        rt.clone()
    };
    let _ = app.emit("realtime-status", snap);
}

#[derive(Clone, Serialize)]
struct NotifLog {
    at: i64,
    who: String,
    place: String,
    outcome: String,
    shown: bool,
}

const NOTIF_LOG_CAP: usize = 30;

fn push_log(log: &mut VecDeque<NotifLog>, entry: NotifLog) {
    log.push_back(entry);
    while log.len() > NOTIF_LOG_CAP {
        log.pop_front();
    }
}

enum Decision {
    Shown,
    Skipped(&'static str),
    Failed(String),
}

#[tauri::command]
async fn realtime_status(state: State<'_, AppState>) -> Result<Rt, String> {
    Ok(session(&state).await?.rt.lock().unwrap().clone())
}

#[tauri::command]
async fn notification_log(state: State<'_, AppState>) -> Result<Vec<NotifLog>, String> {
    Ok(session(&state).await?.notif_log.lock().unwrap().iter().rev().cloned().collect())
}

/// Sends a real toast right now (ignores do-not-disturb) and says how it went.
#[tauri::command]
fn test_notification(app: AppHandle) -> Result<String, String> {
    show_notification(&app, "Brisk test notification", "If you can read this, notifications work on this PC.", json!({}))
}

/// Opens Windows' notification settings (where Focus assist / per-app switches live).
#[tauri::command]
fn open_notification_settings() {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg("ms-settings:notifications").spawn();
}

#[tauri::command]
async fn user_avatars(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    Ok(session(&state).await?.avatars.lock().unwrap().clone())
}

/// Conversations starred in Slack: the only part of your Slack sidebar layout the API shares.
#[tauri::command]
async fn starred(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    session(&state).await?.client.starred_conversations().await.map_err(err)
}

// ---------- presence + status ----------

const PRESENCE_EVERY: std::time::Duration = std::time::Duration::from_secs(180);
const MAX_TRACKED: usize = 60;

/// Records someone's presence; true only when it changed, so the UI is told about changes, not polls.
fn apply_presence(map: &mut HashMap<String, bool>, id: &str, active: bool) -> bool {
    map.insert(id.to_string(), active) != Some(active)
}

/// The people worth asking about: real Slack user ids, no duplicates, no bots, capped.
fn normalize_tracked(ids: Vec<String>, bots: &HashSet<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|i| i.starts_with('U') || i.starts_with('W'))
        .filter(|i| !bots.contains(i))
        .filter(|i| seen.insert(i.clone()))
        .take(MAX_TRACKED)
        .collect()
}

/// Tells the backend which people the sidebar is showing (DM partners, in display order) and returns
/// what's already known about them. Anyone new is checked within seconds.
#[tauri::command]
async fn track_presence(state: State<'_, AppState>, ids: Vec<String>) -> Result<HashMap<String, bool>, String> {
    let s = session(&state).await?;
    let list = normalize_tracked(ids, &s.bots);
    *s.tracked.lock().unwrap() = list.clone();
    let cache = s.presence.lock().unwrap();
    Ok(list.iter().filter_map(|i| cache.get(i).map(|a| (i.clone(), *a))).collect())
}

#[tauri::command]
fn set_presence_enabled(state: State<'_, AppState>, enabled: bool) {
    state.presence_off.store(!enabled, Relaxed);
}

#[tauri::command]
async fn user_statuses(state: State<'_, AppState>) -> Result<HashMap<String, Value>, String> {
    Ok(session(&state).await?.statuses.lock().unwrap().iter().map(|(k, (e, t))| (k.clone(), json!({ "emoji": e, "text": t }))).collect())
}

// ---------- per-channel mute ----------

const MODES: [&str; 3] = ["muted", "mentions", "everything"];

fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

fn save_json<T: Serialize>(path: &Path, v: &T) -> std::io::Result<()> {
    match serde_json::to_string(v) {
        Ok(j) => std::fs::write(path, j),
        Err(e) => Err(std::io::Error::other(e)),
    }
}

/// Reads the mute file. The first version stored a bare list of muted ids; that migrates to "muted".
fn load_mutes(path: &Path) -> HashMap<String, String> {
    match std::fs::read_to_string(path).ok().and_then(|j| serde_json::from_str::<Value>(&j).ok()) {
        Some(Value::Array(a)) => a.into_iter().filter_map(|v| v.as_str().map(|s| (s.to_string(), "muted".to_string()))).collect(),
        Some(Value::Object(o)) => o
            .into_iter()
            .filter_map(|(k, v)| v.as_str().filter(|m| MODES.contains(m)).map(|m| (k, m.to_string())))
            .collect(),
        _ => HashMap::new(),
    }
}

#[tauri::command]
async fn mute_modes(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    Ok(session(&state).await?.mute.lock().unwrap().clone())
}

/// mode: "all" (default), "mentions" (only @you notifies/badges) or "muted".
#[tauri::command]
async fn set_channel_mute(state: State<'_, AppState>, channel: String, mode: String) -> Result<(), String> {
    if mode != "all" && !MODES.contains(&mode.as_str()) {
        return Err(format!("unknown mute mode: {mode}"));
    }
    let s = session(&state).await?;
    let mut map = s.mute.lock().unwrap();
    if mode == "all" { map.remove(&channel); } else { map.insert(channel, mode); }
    save_json(&s.mute_path, &*map).map_err(err)
}

// ---------- followed threads ----------

const THREAD_CAP: usize = 200;

#[derive(Clone, Default, Serialize, Deserialize)]
struct ThreadUnread {
    channel: String,
    thread_ts: String,
    snippet: String,
    count: u32,
    last_ts: String,
}

/// A thread is followed if we started it, replied in it, or were @mentioned in it.
fn is_following(msgs: &[Message], me: &str) -> bool {
    let tag = format!("<@{me}>");
    msgs.iter().any(|m| m.user.as_deref() == Some(me) || m.text.contains(&tag))
}

fn upsert_thread(list: &mut Vec<ThreadUnread>, channel: &str, thread_ts: &str, snippet: &str, reply_ts: &str) {
    if let Some(t) = list.iter_mut().find(|t| t.channel == channel && t.thread_ts == thread_ts) {
        t.count += 1;
        t.last_ts = reply_ts.into();
        return;
    }
    list.push(ThreadUnread {
        channel: channel.into(),
        thread_ts: thread_ts.into(),
        snippet: snippet.into(),
        count: 1,
        last_ts: reply_ts.into(),
    });
    if list.len() > THREAD_CAP {
        list.remove(0);
    }
}

fn emit_threads(app: &AppHandle, s: &Session) {
    let list = s.threads.lock().unwrap().clone();
    let _ = save_json(&s.threads_path, &list);
    let _ = app.emit("threads-changed", list);
}

fn clear_thread(app: &AppHandle, s: &Session, channel: &str, thread_ts: &str) {
    let changed = {
        let mut list = s.threads.lock().unwrap();
        let before = list.len();
        list.retain(|t| !(t.channel == channel && t.thread_ts == thread_ts));
        list.len() != before
    };
    if changed {
        emit_threads(app, s);
    }
}

fn window_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main").and_then(|w| w.is_focused().ok()).unwrap_or(false)
}

/// A reply landed in some thread. Decide (off the event path: it may need one API call) whether it
/// concerns us, then record it as an unread thread and notify.
fn on_reply(app: AppHandle, s: Arc<Session>, muted: Arc<AtomicBool>, ev: Value) {
    async_runtime::spawn(async move {
        let ch = ev["channel"].as_str().unwrap_or("").to_string();
        let thread_ts = ev["thread_ts"].as_str().unwrap_or("").to_string();
        let reply_ts = ev["ts"].as_str().unwrap_or("").to_string();
        let key = format!("{ch}|{thread_ts}");
        let user = ev["user"].as_str().unwrap_or("");

        if user == s.me {
            // replying means following, and means we've read it
            s.following.lock().unwrap().insert(key, true);
            clear_thread(&app, &s, &ch, &thread_ts);
            return;
        }
        let mode = s.mute.lock().unwrap().get(&ch).cloned();
        let direct = ev["text"].as_str().is_some_and(|t| t.contains(&format!("<@{}>", s.me)))
            || ev["brisk_keyword"].is_string();   // a keyword hit counts like an @mention
        match mode.as_deref() {
            Some("muted") => return,
            Some("mentions") if !direct => return,
            _ => {}
        }

        let known = s.following.lock().unwrap().get(&key).copied();
        let mut parent_text = None;
        let following = match known {
            Some(f) => f,
            None => match s.client.replies(&ch, &thread_ts).await {
                Ok(msgs) => {
                    let f = is_following(&msgs, &s.me);
                    parent_text = msgs.first().map(|m| m.text.clone());
                    let mut map = s.following.lock().unwrap();
                    if map.len() > 2000 {
                        map.clear();
                    }
                    map.insert(key, f);
                    f
                }
                Err(_) => false, // don't cache: try again on the next reply
            },
        };
        if !(following || direct) {
            return;
        }

        let viewing = window_focused(&app)
            && s.viewing_thread.lock().unwrap().as_ref() == Some(&(ch.clone(), thread_ts.clone()));
        if viewing {
            return;
        }
        let snippet = {
            let users = s.users.lock().unwrap();
            let text = parent_text
                .or_else(|| s.cache.lock().unwrap().get(&ch, &thread_ts).ok().flatten().map(|m| m.text))
                .unwrap_or_default();
            let t: String = plain(&text, &users).chars().take(80).collect();
            if t.is_empty() { "Thread".to_string() } else { t }
        };
        upsert_thread(&mut s.threads.lock().unwrap(), &ch, &thread_ts, &snippet, &reply_ts);
        emit_threads(&app, &s);
        notify(&app, &s, &muted, &ev, true);
    });
}

#[tauri::command]
async fn unread_threads(state: State<'_, AppState>) -> Result<Vec<ThreadUnread>, String> {
    Ok(session(&state).await?.threads.lock().unwrap().clone())
}

#[tauri::command]
async fn mark_thread_read(app: AppHandle, state: State<'_, AppState>, channel: String, thread_ts: String) -> Result<(), String> {
    let s = session(&state).await?;
    clear_thread(&app, &s, &channel, &thread_ts);
    Ok(())
}

#[tauri::command]
async fn set_viewing_thread(state: State<'_, AppState>, channel: Option<String>, thread_ts: Option<String>) -> Result<(), String> {
    *session(&state).await?.viewing_thread.lock().unwrap() = channel.zip(thread_ts);
    Ok(())
}

// ---------- events: cache upkeep + desktop notifications ----------

/// Slack mrkdwn -> plain text for a notification body (first 200 chars).
fn plain(text: &str, users: &HashMap<String, String>) -> String {
    unmrkdwn(text, users).chars().take(200).collect()
}

/// Slack mrkdwn -> plain text: mentions become @names, links become their label.
fn unmrkdwn(text: &str, users: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('>') else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let tok = &after[..j];
        let label = if let Some(id) = tok.strip_prefix('@') {
            let id = id.split('|').next().unwrap_or(id);
            format!("@{}", users.get(id).map(String::as_str).unwrap_or(id))
        } else if let Some(b) = tok.strip_prefix('!') {
            format!("@{}", b.split('|').next().unwrap_or(b))
        } else if let Some((_, l)) = tok.split_once('|') {
            l.to_string()
        } else {
            tok.to_string()
        };
        out.push_str(&label);
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

// ---------- keyword alerts + do-not-disturb ----------

const MAX_KEYWORDS: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Dnd {
    enabled: bool,
    /// "HH:MM" local time; the window may cross midnight (22:00 -> 08:00)
    start: String,
    end: String,
    /// days the window *starts* on, 0 = Sunday .. 6 = Saturday
    days: Vec<u8>,
    /// let direct messages through while paused
    allow_dms: bool,
    /// unix seconds; paused until then regardless of the schedule
    snooze_until: Option<i64>,
}

impl Default for Dnd {
    fn default() -> Self {
        Self { enabled: false, start: "22:00".into(), end: "08:00".into(), days: (0..7).collect(), allow_dms: false, snooze_until: None }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    keywords: Vec<String>,
    dnd: Dnd,
}

fn parse_hm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl Settings {
    /// Cleans up user input: trims/dedupes keywords (case-insensitive), validates times and days.
    fn normalized(mut self) -> Self {
        let mut seen = HashSet::new();
        self.keywords = self
            .keywords
            .iter()
            .map(|k| k.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|k| !k.is_empty() && k.chars().count() <= 60 && seen.insert(k.to_lowercase()))
            .take(MAX_KEYWORDS)
            .collect();
        let d = Dnd::default();
        let hm = |v: &str, fallback: String| parse_hm(v).map_or(fallback, |m| format!("{:02}:{:02}", m / 60, m % 60));
        self.dnd.start = hm(&self.dnd.start, d.start);
        self.dnd.end = hm(&self.dnd.end, d.end);
        self.dnd.days.retain(|&x| x <= 6);
        self.dnd.days.sort_unstable();
        self.dnd.days.dedup();
        self
    }
}

/// Is "do not disturb" in effect? `minutes` = minutes since local midnight, `weekday` 0 = Sunday.
fn dnd_active(d: &Dnd, minutes: u32, weekday: u8, now: i64) -> bool {
    if d.snooze_until.is_some_and(|u| u > now) {
        return true;
    }
    if !d.enabled {
        return false;
    }
    let (Some(start), Some(end)) = (parse_hm(&d.start), parse_hm(&d.end)) else { return false };
    if start == end {
        return false;
    }
    let today = d.days.contains(&weekday);
    let yesterday = d.days.contains(&((weekday + 6) % 7));
    if start < end {
        today && (start..end).contains(&minutes)
    } else {
        // crosses midnight: the evening half belongs to today, the morning half to yesterday's window
        (today && minutes >= start) || (yesterday && minutes < end)
    }
}

fn dnd_now(s: &Session) -> bool {
    use chrono::{Datelike, Local, Timelike};
    let n = Local::now();
    let d = s.settings.lock().unwrap().dnd.clone();
    dnd_active(&d, n.hour() * 60 + n.minute(), n.weekday().num_days_from_sunday() as u8, n.timestamp())
}

/// First keyword found in `text` as a whole word/phrase (case-insensitive). Edges that aren't
/// letters/digits (like "#" in "order #") don't need a word boundary.
fn keyword_hit<'a>(text: &str, keywords: &'a [String]) -> Option<&'a str> {
    let hay = text.to_lowercase();
    for k in keywords {
        let needle = k.trim().to_lowercase();
        let (Some(first), Some(last)) = (needle.chars().next(), needle.chars().last()) else { continue };
        let mut from = 0;
        while let Some(i) = hay[from..].find(&needle) {
            let (start, end) = (from + i, from + i + needle.len());
            let before_ok = !first.is_alphanumeric() || !hay[..start].chars().next_back().is_some_and(char::is_alphanumeric);
            let after_ok = !last.is_alphanumeric() || !hay[end..].chars().next().is_some_and(char::is_alphanumeric);
            if before_ok && after_ok {
                return Some(k.as_str());
            }
            from = start + first.len_utf8();
        }
    }
    None
}

/// Tags a live message event with the keyword it matched (`brisk_keyword`) so the notifier and
/// the UI agree on what counts as a hit.
fn annotate_keyword(s: &Session, ev: &mut Value) {
    if ev["type"] != "message" || ev["user"].as_str() == Some(s.me.as_str()) {
        return;
    }
    let text = ev["text"].as_str().unwrap_or("").to_string();
    let keywords = s.settings.lock().unwrap().keywords.clone();
    if text.is_empty() || keywords.is_empty() {
        return;
    }
    let plain_text = unmrkdwn(&text, &s.users.lock().unwrap());
    if let Some(k) = keyword_hit(&plain_text, &keywords) {
        ev["brisk_keyword"] = json!(k);
    }
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    Ok(session(&state).await?.settings.lock().unwrap().clone())
}

#[tauri::command]
async fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    let s = session(&state).await?;
    let clean = settings.normalized();
    *s.settings.lock().unwrap() = clean.clone();
    save_json(&s.settings_path, &clean).map_err(err)?;
    refresh_dnd(&app, &s, true);
    Ok(clean)
}

/// Recomputes do-not-disturb; on a change (or `force`) tells the UI and updates the tray tooltip.
fn refresh_dnd(app: &AppHandle, s: &Session, force: bool) {
    let active = dnd_now(s);
    let st = app.state::<AppState>();
    let changed = st.dnd_active.swap(active, Relaxed) != active;
    if changed || force {
        let snooze = s.settings.lock().unwrap().dnd.snooze_until;
        let _ = app.emit("dnd-state", json!({ "active": active, "snooze_until": snooze }));
        update_tray(app);
    }
}

fn update_tray(app: &AppHandle) {
    let st = app.state::<AppState>();
    let (n, dnd) = (st.unread.load(Relaxed), st.dnd_active.load(Relaxed));
    if let Some(tray) = app.tray_by_id("tray") {
        let mut tip = if n > 0 { format!("Brisk — {n} unread") } else { "Brisk".to_string() };
        if dnd {
            tip.push_str(" · Do not disturb");
        }
        let _ = tray.set_tooltip(Some(tip));
        if let Ok(img) = Image::from_bytes(if n > 0 { TRAY_ICON_UNREAD } else { TRAY_ICON }) {
            let _ = tray.set_icon(Some(img));
        }
    }
}

/// Windows: a native toast whose click brings Brisk forward and tells the UI where to go.
/// (tauri-plugin-notification has no click callback on desktop.) Other platforms use the plugin.
/// Returns how it was shown, or why it couldn't be.
#[cfg(windows)]
fn show_notification(app: &AppHandle, title: &str, body: &str, target: Value) -> Result<String, String> {
    use tauri_winrt_notification::Toast;
    // Same rule as the plugin: our own AUMID only when installed; dev/target builds borrow PowerShell's.
    let installed = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.display().to_string()))
        .is_some_and(|d| !(d.ends_with("\\target\\debug") || d.ends_with("\\target\\release")));
    let aumid = if installed { app.config().identifier.clone() } else { Toast::POWERSHELL_APP_ID.to_string() };
    let handle = app.clone();
    let shown = Toast::new(&aumid)
        .title(title)
        .text1(body)
        .on_activated(move |_| {
            show_main(&handle);
            let _ = handle.emit("open-conversation", target.clone());
            Ok(())
        })
        .show();
    match shown {
        Ok(()) if installed => Ok("Windows toast".into()),
        Ok(()) => Ok("Windows toast (this copy isn't installed, so Windows labels it PowerShell)".into()),
        Err(e) => app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map(|_| format!("fallback notification (the toast failed: {e})"))
            .map_err(|e2| format!("toast: {e}; fallback: {e2}")),
    }
}

#[cfg(not(windows))]
fn show_notification(app: &AppHandle, title: &str, body: &str, _target: Value) -> Result<String, String> {
    app.notification().builder().title(title).body(body).show().map(|_| "notification".to_string()).map_err(|e| e.to_string())
}

fn notify_decide(app: &AppHandle, s: &Session, muted: &AtomicBool, ev: &Value, followed: bool) -> Decision {
    use Decision::*;
    if muted.load(Relaxed) {
        return Skipped("Desktop notifications are switched off (the bell in the sidebar)");
    }
    let user = ev["user"].as_str().unwrap_or("");
    let ch = ev["channel"].as_str().unwrap_or("");
    let text = ev["text"].as_str().unwrap_or("");
    let keyword = ev["brisk_keyword"].as_str();
    let mode = s.mute.lock().unwrap().get(ch).cloned();
    match mode.as_deref() {
        Some("muted") => return Skipped("This conversation is muted"),
        Some("mentions") if keyword.is_none() && !text.contains(&format!("<@{}>", s.me)) => {
            return Skipped("Mentions-only conversation, and this message doesn't @mention you")
        }
        _ => {}
    }
    let every = mode.as_deref() == Some("everything");
    let (label, dm) = s
        .chans
        .lock()
        .unwrap()
        .get(ch)
        .cloned()
        .unwrap_or_else(|| (String::new(), ch.starts_with('D')));
    let mention = text.contains(&format!("<@{}>", s.me))
        || ["<!channel>", "<!here>", "<!everyone>"].iter().any(|t| text.contains(t));
    if !(dm || mention || followed || keyword.is_some() || every) {
        return Skipped(
            "Regular channel message: channels notify for @you, your keywords and threads you follow (choose “Every message” on the channel to change that)",
        );
    }
    // do not disturb: no toast, no taskbar flash (badges still update); DMs optionally break through
    if dnd_now(s) && !(dm && s.settings.lock().unwrap().dnd.allow_dms) {
        return Skipped("Do not disturb is on");
    }
    let win = app.get_webview_window("main");
    let focused = win.as_ref().and_then(|w| w.is_focused().ok()).unwrap_or(false);
    if focused && *s.current.lock().unwrap() == ch {
        return Skipped("You're looking at this conversation");
    }
    let (sender, body) = {
        let users = s.users.lock().unwrap();
        let sender = users
            .get(user)
            .cloned()
            .or_else(|| ev["username"].as_str().map(String::from))
            .unwrap_or_else(|| "Someone".into());
        let mut body = plain(text, &users);
        if body.is_empty() && ev["files"].as_array().is_some_and(|f| !f.is_empty()) {
            body = "📎 Sent a file".into();
        }
        (sender, body)
    };
    let title = if let (Some(k), false) = (keyword, dm) {
        format!("{sender} in #{label} · “{k}”")
    } else if dm {
        sender
    } else if followed {
        format!("{sender} replied in a thread in #{label}")
    } else {
        format!("{sender} in #{label}")
    };
    // clicking the toast opens this conversation (and the thread, for replies)
    let thread = ev["thread_ts"].as_str().filter(|t| Some(*t) != ev["ts"].as_str());
    let shown = show_notification(app, &title, &body, json!({ "channel": ch, "thread_ts": thread }));
    if let (Some(w), false) = (win, focused) {
        let _ = w.request_user_attention(Some(UserAttentionType::Informational));
    }
    match shown {
        Ok(_) => Shown,
        Err(e) => Failed(e),
    }
}

/// Decides, shows, and records the outcome (visible in Settings > Notifications).
fn notify(app: &AppHandle, s: &Session, muted: &AtomicBool, ev: &Value, followed: bool) {
    let user = ev["user"].as_str().unwrap_or("");
    if user == s.me {
        return; // our own messages never notify and aren't worth logging
    }
    let decision = notify_decide(app, s, muted, ev, followed);
    let ch = ev["channel"].as_str().unwrap_or("");
    let place = s
        .chans
        .lock()
        .unwrap()
        .get(ch)
        .map(|(l, dm)| if *dm { l.clone() } else { format!("#{l}") })
        .unwrap_or_else(|| ch.to_string());
    let who = s.users.lock().unwrap().get(user).cloned().or_else(|| ev["username"].as_str().map(String::from)).unwrap_or_else(|| "Someone".into());
    let (outcome, shown) = match &decision {
        Decision::Shown => ("Shown".to_string(), true),
        Decision::Skipped(why) => (why.to_string(), false),
        Decision::Failed(e) => (format!("Windows didn't show it: {e}"), false),
    };
    push_log(&mut s.notif_log.lock().unwrap(), NotifLog { at: now_secs(), who, place, outcome, shown });
    if let Decision::Failed(e) = decision {
        let _ = app.emit("notify-failed", e); // the UI tells the person instead of failing silently
    }
}

fn handle_event(app: &AppHandle, s: &Arc<Session>, muted: &Arc<AtomicBool>, ev: &Value) {
    let ch = ev["channel"].as_str().unwrap_or("");
    match ev["type"].as_str() {
        Some("message") => match ev["subtype"].as_str() {
            None | Some("file_share") | Some("thread_broadcast") | Some("bot_message") => {
                if let Ok(m) = serde_json::from_value::<Message>(ev.clone()) {
                    let _ = s.cache.lock().unwrap().put_messages(ch, &[m]);
                }
                let is_reply = ev["thread_ts"].as_str().is_some_and(|t| Some(t) != ev["ts"].as_str());
                if is_reply {
                    on_reply(app.clone(), s.clone(), muted.clone(), ev.clone());
                } else {
                    notify(app, s, muted, ev, false);
                }
            }
            Some("message_changed") => {
                if let Ok(m) = serde_json::from_value::<Message>(ev["message"].clone()) {
                    let prev = serde_json::from_value::<Message>(ev["previous_message"].clone()).ok();
                    let _ = s.cache.lock().unwrap().put_tracked(ch, &[m], prev.as_ref());
                }
            }
            Some("message_deleted") => {
                if let Some(ts) = ev["deleted_ts"].as_str() {
                    let _ = s.cache.lock().unwrap().delete(ch, ts);
                }
            }
            _ => {}
        },
        Some(t @ ("reaction_added" | "reaction_removed")) => {
            let item = &ev["item"];
            if let (Some(c), Some(ts), Some(name), Some(u)) =
                (item["channel"].as_str(), item["ts"].as_str(), ev["reaction"].as_str(), ev["user"].as_str())
            {
                let _ = s.cache.lock().unwrap().apply_reaction(c, ts, name, u, t == "reaction_added");
            }
        }
        _ => {}
    }
}

// ---------- session ----------

#[tauri::command]
async fn connect(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let user_tok = secret("user")?.get_password().map_err(err)?;
    let app_tok = secret("app")?.get_password().map_err(err)?;
    let client = Client::new(user_tok);
    let me = client.auth_test().await.map_err(err)?;

    let dir = app.path().app_data_dir().map_err(err)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let team = me["team_id"].as_str().unwrap_or("team");
    let cache = Cache::open(dir.join(format!("{team}.db")).to_str().unwrap()).map_err(err)?;
    let mute_path = dir.join(format!("{team}.muted.json"));
    let threads_path = dir.join(format!("{team}.threads.json"));
    let settings_path = dir.join(format!("{team}.settings.json"));

    let all_users = client.users().await.map_err(err)?;
    let avatars: HashMap<String, String> = all_users
        .iter()
        .filter(|u| !u.deleted)
        .filter_map(|u| Some((u.id.clone(), u.profile.as_ref()?.image_48.clone().filter(|i| i.starts_with("https://"))?)))
        .collect();
    let statuses: HashMap<String, (String, String)> = all_users
        .iter()
        .filter(|u| !u.deleted)
        .filter_map(|u| {
            let p = u.profile.as_ref()?;
            let (e, t) = (p.status_emoji.clone().unwrap_or_default(), p.status_text.clone().unwrap_or_default());
            (!e.is_empty() || !t.is_empty()).then(|| (u.id.clone(), (e, t)))
        })
        .collect();
    let bots: HashSet<String> = all_users.iter().filter(|u| u.is_bot).map(|u| u.id.clone()).collect();
    let users: HashMap<String, String> = all_users
        .into_iter()
        .filter(|u| !u.deleted)
        .map(|u| (u.id, u.real_name.filter(|n| !n.is_empty()).unwrap_or(u.name)))
        .collect();

    let session = Arc::new(Session {
        client,
        cache: Mutex::new(cache),
        me: me["user_id"].as_str().unwrap_or_default().to_string(),
        users: Mutex::new(users),
        chans: Mutex::new(HashMap::new()),
        current: Mutex::new(String::new()),
        scanning: AtomicBool::new(false),
        avatars: Mutex::new(avatars),
        statuses: Mutex::new(statuses),
        bots,
        presence: Mutex::new(HashMap::new()),
        tracked: Mutex::new(Vec::new()),
        checked: Mutex::new(HashMap::new()),
        rt: Mutex::new(Rt { state: "connecting".into(), ..Default::default() }),
        notif_log: Mutex::new(VecDeque::new()),
        mute: Mutex::new(load_mutes(&mute_path)),
        mute_path,
        settings: Mutex::new(load_json::<Settings>(&settings_path).normalized()),
        settings_path,
        threads: Mutex::new(load_json(&threads_path)),
        threads_path,
        following: Mutex::new(HashMap::new()),
        viewing_thread: Mutex::new(None),
    });
    *state.session.lock().await = Some(session.clone());
    for t in state.tasks.lock().unwrap().drain(..) {
        t.abort(); // a previous connection (sign-out/sign-in) must not keep running
    }

    // Do-not-disturb: re-evaluate the schedule every 20s so the UI/tray flip on time.
    let ticker = {
        let (app, session) = (app.clone(), session.clone());
        async_runtime::spawn(async move {
            refresh_dnd(&app, &session, true);
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                refresh_dnd(&app, &session, false);
            }
        })
    };

    // Presence: one cheap call per DM partner, each at most every 3 minutes, paced under Slack's rate limit,
    // and only while the window is actually on screen (nobody can see the dots otherwise).
    let poller = {
        let (app, session, off) = (app.clone(), session.clone(), state.presence_off.clone());
        async_runtime::spawn(async move {
            let visible = |app: &AppHandle| {
                app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                if off.load(Relaxed) || !visible(&app) {
                    continue;
                }
                let due: Vec<String> = {
                    let (tracked, checked) = (session.tracked.lock().unwrap(), session.checked.lock().unwrap());
                    tracked.iter().filter(|id| checked.get(*id).is_none_or(|at| at.elapsed() >= PRESENCE_EVERY)).cloned().collect()
                };
                for id in due {
                    if off.load(Relaxed) || !visible(&app) {
                        break;
                    }
                    session.checked.lock().unwrap().insert(id.clone(), std::time::Instant::now()); // before the call: errors don't retry in a storm
                    match session.client.presence(&id).await {
                        Ok(active) => {
                            if apply_presence(&mut session.presence.lock().unwrap(), &id, active) {
                                let _ = app.emit("presence-state", json!({ "user": id, "active": active }));
                            }
                        }
                        Err(brisk_core::error::Error::RateLimited(_)) => {
                            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                            break;
                        }
                        Err(_) => {}
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
                }
            }
        })
    };
    // Realtime loop: reconnects forever. Its state is reported to the UI (and kept for Settings), and
    // failures back off 2s, 4s ... 60s instead of hammering Slack.
    let socket_client = Client::new(app_tok);
    let muted = state.muted.clone();
    let realtime = async_runtime::spawn(async move {
        let mut failures: u32 = 0;
        loop {
            set_rt(&app, &session, "connecting", None);
            match socket_client.socket_url().await {
                Ok(url) => {
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
                    let fwd = {
                        let (app, session, muted) = (app.clone(), session.clone(), muted.clone());
                        async_runtime::spawn(async move {
                            while let Some(mut ev) = rx.recv().await {
                                if ev["type"] == "brisk_hello" {
                                    set_rt(&app, &session, "connected", None);
                                    continue;
                                }
                                session.rt.lock().unwrap().last_event = Some(now_secs());
                                annotate_keyword(&session, &mut ev);
                                handle_event(&app, &session, &muted, &ev);
                                let _ = app.emit("slack-event", ev);
                            }
                        })
                    };
                    let result = socket::run(&url, tx).await;
                    fwd.abort();
                    let was_live = session.rt.lock().unwrap().state == "connected";
                    if was_live {
                        failures = 0; // a healthy session ended: reconnect straight away
                    } else {
                        failures += 1;
                    }
                    if let Err(e) = result {
                        set_rt(&app, &session, "retrying", Some(e.to_string()));
                    }
                }
                Err(e) => {
                    failures += 1;
                    set_rt(&app, &session, "offline", Some(e.to_string()));
                }
            }
            let wait = if failures == 0 { 1 } else { (1u64 << failures.min(6)).min(60) };
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
    });

    state.tasks.lock().unwrap().extend([realtime, ticker, poller]);

    Ok(json!({ "team": me["team"], "user": me["user"], "user_id": me["user_id"], "url": me["url"] }))
}

async fn session(state: &State<'_, AppState>) -> Result<Arc<Session>, String> {
    state.session.lock().await.clone().ok_or_else(|| "not connected".to_string())
}

#[tauri::command]
fn set_muted(state: State<'_, AppState>, muted: bool) {
    state.muted.store(muted, Relaxed);
}

#[tauri::command]
async fn set_current(state: State<'_, AppState>, channel: String) -> Result<(), String> {
    *session(&state).await?.current.lock().unwrap() = channel;
    Ok(())
}

/// "mpdm-ann--bob--me-1" -> "ann, bob, me"
fn mpim_label(name: &str) -> String {
    let n = name.strip_prefix("mpdm-").unwrap_or(name);
    let n = n.rsplit_once('-').filter(|(_, i)| i.chars().all(|c| c.is_ascii_digit())).map_or(n, |(a, _)| a);
    n.replace("--", ", ")
}

#[tauri::command]
async fn conversations(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let s = session(&state).await?;
    let mut chans: Vec<Channel> = s.client.conversations().await.map_err(err)?;
    let users = s.users.lock().unwrap();
    chans.sort_by_key(|c| (c.is_im || c.is_mpim, c.name.clone().unwrap_or_default().to_lowercase()));
    let mut map = s.chans.lock().unwrap();
    map.clear();
    Ok(chans
        .into_iter()
        .map(|c| {
            let is_dm = c.is_im || c.is_mpim;
            let label = if c.is_im {
                c.user.as_ref().and_then(|u| users.get(u)).cloned().unwrap_or_else(|| "Direct message".into())
            } else if c.is_mpim {
                mpim_label(c.name.as_deref().unwrap_or("group"))
            } else {
                c.name.clone().unwrap_or_else(|| "group".into())
            };
            map.insert(c.id.clone(), (label.clone(), is_dm));
            json!({ "id": c.id, "label": label, "is_dm": is_dm, "is_private": c.is_private, "user": c.user, "bot": c.user.as_ref().is_some_and(|u| s.bots.contains(u)) })
        })
        .collect())
}

/// Newest-first page. Served from the local cache when it has a full page, else from Slack.
#[tauri::command]
async fn history(state: State<'_, AppState>, channel: String, before: Option<String>) -> Result<Vec<Message>, String> {
    const N: u32 = 50;
    let s = session(&state).await?;
    if before.is_some() {
        let cached = s.cache.lock().unwrap().page(&channel, before.as_deref(), N).map_err(err)?;
        if cached.len() as u32 == N {
            return Ok(cached);
        }
    }
    let fresh = s.client.history(&channel, N, before.as_deref()).await.map_err(err)?;
    // tracked: a text change since we last stored a message is recorded as an edit
    s.cache.lock().unwrap().put_tracked(&channel, &fresh, None).map_err(err)?;
    Ok(fresh)
}

#[tauri::command]
async fn replies(state: State<'_, AppState>, channel: String, ts: String) -> Result<Vec<Message>, String> {
    session(&state).await?.client.replies(&channel, &ts).await.map_err(err)
}

#[tauri::command]
async fn send(state: State<'_, AppState>, channel: String, text: String, thread_ts: Option<String>) -> Result<(), String> {
    let s = session(&state).await?;
    s.client.post(&channel, &text, thread_ts.as_deref()).await.map_err(err).map(|_| ())
}

#[tauri::command]
async fn react(state: State<'_, AppState>, channel: String, ts: String, name: String, add: bool) -> Result<(), String> {
    let c = &session(&state).await?.client;
    let r = if add { c.react(&channel, &ts, &name).await } else { c.unreact(&channel, &ts, &name).await };
    r.map_err(err)
}

#[tauri::command]
async fn edit_message(state: State<'_, AppState>, channel: String, ts: String, text: String) -> Result<(), String> {
    let s = session(&state).await?;
    s.client.update(&channel, &ts, &text).await.map_err(err)?;
    let mut cache = s.cache.lock().unwrap();
    if let Ok(Some(mut m)) = cache.get(&channel, &ts) {
        m.text = text;
        m.edited = Some(json!({ "user": s.me, "ts": unix_ts() }));
        let _ = cache.put_tracked(&channel, &[m], None); // keeps the old text as an earlier version
    }
    Ok(())
}

#[tauri::command]
async fn delete_message(state: State<'_, AppState>, channel: String, ts: String) -> Result<(), String> {
    let s = session(&state).await?;
    s.client.delete(&channel, &ts).await.map_err(err)?;
    let _ = s.cache.lock().unwrap().delete(&channel, &ts);
    Ok(())
}

fn unix_ts() -> String {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()).to_string()
}

// ---------- search + edit history ----------

/// (label, is_dm) for a search hit: prefer what we know about the conversation, else derive it.
fn hit_label(hit: &SearchHit, chans: &HashMap<String, (String, bool)>, users: &HashMap<String, String>) -> (String, bool) {
    if let Some((l, dm)) = chans.get(&hit.channel_id) {
        return (l.clone(), *dm);
    }
    if hit.is_im {
        return (users.get(&hit.channel_name).cloned().unwrap_or_else(|| "Direct message".into()), true);
    }
    if hit.is_mpim {
        return (mpim_label(&hit.channel_name), true);
    }
    (hit.channel_name.clone(), false)
}

/// Slack's own message search (needs the `search:read` user scope). `known` says whether we can open
/// the conversation in Brisk; public channels you haven't joined can be searched but not opened.
#[tauri::command]
async fn search(state: State<'_, AppState>, query: String, page: u32, sort: String) -> Result<Value, String> {
    let s = session(&state).await?;
    let r = s.client.search(query.trim(), page, &sort).await.map_err(err)?;
    let (chans, users) = (s.chans.lock().unwrap().clone(), s.users.lock().unwrap().clone());
    let hits: Vec<Value> = r
        .hits
        .iter()
        .map(|h| {
            let (label, is_dm) = hit_label(h, &chans, &users);
            let mut v = serde_json::to_value(h).unwrap_or_default();
            v["channel_label"] = json!(label);
            v["is_dm"] = json!(is_dm);
            v["known"] = json!(chans.contains_key(&h.channel_id));
            v
        })
        .collect();
    Ok(json!({ "total": r.total, "page": r.page, "pages": r.pages, "hits": hits }))
}

/// A window of messages around `ts` (for jumping to a search result), newest first.
#[tauri::command]
async fn history_around(state: State<'_, AppState>, channel: String, ts: String) -> Result<Vec<Message>, String> {
    let s = session(&state).await?;
    let msgs = s.client.history_around(&channel, &ts).await.map_err(err)?;
    s.cache.lock().unwrap().put_tracked(&channel, &msgs, None).map_err(err)?;
    Ok(msgs)
}

/// Earlier versions of an edited message, oldest first. Slack doesn't expose these to apps, so this is
/// only what Brisk saw: edits while it was running, or changes it noticed when reloading a channel.
#[tauri::command]
async fn edit_history(state: State<'_, AppState>, channel: String, ts: String) -> Result<Vec<Version>, String> {
    session(&state).await?.cache.lock().unwrap().versions(&channel, &ts).map_err(err)
}

// ---------- read state ----------

#[tauri::command]
async fn mark_read(state: State<'_, AppState>, channel: String, ts: String) -> Result<(), String> {
    session(&state).await?.client.mark(&channel, &ts).await.map_err(err)
}

/// Asks Slack how many unread messages each conversation has (all of them, or just `channels`) and
/// emits an `unread-state` event per answer, so the sidebar fills in progressively: direct messages
/// first, then channels. Paced to respect Slack's rate limits. When Slack refuses, `unread-scan-done`
/// carries the reason, so the UI can say so instead of silently showing nothing.
#[tauri::command]
async fn refresh_unread(app: AppHandle, state: State<'_, AppState>, channels: Option<Vec<String>>) -> Result<(), String> {
    let s = session(&state).await?;
    if s.scanning.swap(true, Relaxed) {
        return Ok(());
    }
    let mutes = s.mute.lock().unwrap().clone();
    let chans = s.chans.lock().unwrap().clone();
    let mut ids: Vec<(String, bool)> = channels
        .unwrap_or_else(|| chans.keys().cloned().collect())
        .into_iter()
        .filter(|id| !matches!(mutes.get(id).map(String::as_str), Some("muted" | "mentions"))) // those only badge on live @mentions
        .map(|id| {
            let dm = chans.get(&id).map_or(id.starts_with('D'), |c| c.1);
            (id, dm)
        })
        .collect();
    ids.sort_by_key(|(_, dm)| !*dm);
    let (mut ok, mut first_error) = (0u32, None::<String>);
    'scan: for (id, _) in ids.into_iter().take(300) {
        // a rate limit isn't a failure: wait as long as Slack asks, then try this conversation once more
        for attempt in 0..2 {
            match s.client.unread_count(&id, &s.me).await {
                Ok(n) => {
                    ok += 1;
                    let _ = app.emit("unread-state", json!({ "channel": id, "unread": n > 0, "count": n }));
                    break;
                }
                Err(brisk_core::error::Error::RateLimited(secs)) if attempt == 0 => {
                    tokio::time::sleep(std::time::Duration::from_secs(secs.clamp(1, 60))).await;
                }
                Err(brisk_core::error::Error::RateLimited(_)) => {
                    first_error.get_or_insert_with(|| "Slack asked Brisk to slow down; the rest will fill in as you use it".into());
                    break 'scan;
                }
                Err(e) => {
                    let stop = matches!(&e, brisk_core::error::Error::Slack(c) if matches!(c.as_str(), "missing_scope" | "invalid_auth" | "not_authed" | "token_revoked"));
                    first_error.get_or_insert_with(|| e.to_string());
                    if stop {
                        break 'scan;
                    }
                    break; // some other conversation-specific error: skip it
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }
    s.scanning.store(false, Relaxed);
    let _ = app.emit("unread-scan-done", json!({ "ok": ok, "error": first_error }));
    Ok(())
}

// ---------- tray ----------

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[tauri::command]
fn set_unread(app: AppHandle, state: State<'_, AppState>, count: u32) {
    state.unread.store(count, Relaxed);
    update_tray(&app);
}

#[tauri::command]
async fn user_names(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    Ok(session(&state).await?.users.lock().unwrap().clone())
}

#[tauri::command]
async fn emoji_list(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    session(&state).await?.client.emoji_list().await.map_err(err)
}

// ---------- files ----------

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%' && i + 2 < b.len())
            .then(|| std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()))
            .flatten();
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Raw-binary upload: the file bytes are the IPC body (no JSON/base64 bloat);
/// metadata rides in percent-encoded headers.
#[tauri::command]
async fn upload(state: State<'_, AppState>, request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("expected a binary body".into());
    };
    if bytes.len() > MAX_UPLOAD {
        return Err("file is larger than 100 MB".into());
    }
    let bytes = bytes.clone();
    let h = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).map(pct_decode).unwrap_or_default();
    let (channel, filename, thread, comment) = (h("x-channel"), h("x-filename"), h("x-thread"), h("x-comment"));
    drop(request);
    if channel.is_empty() {
        return Err("missing channel".into());
    }
    let filename = if filename.is_empty() { "upload".to_string() } else { filename };
    let s = session(&state).await?;
    s.client
        .upload(&channel, &filename, bytes, Some(&comment), Some(&thread))
        .await
        .map_err(err)
}

/// Returns raw bytes (as an ArrayBuffer in JS) for the UI to turn into a blob URL.
#[tauri::command]
async fn fetch_file(state: State<'_, AppState>, url: String) -> Result<Response, String> {
    let bytes = session(&state).await?.client.download(&url).await.map_err(err)?;
    Ok(Response::new(bytes))
}

/// Saves into the user's Downloads folder, never overwriting an existing file.
#[tauri::command]
async fn download_file(app: AppHandle, state: State<'_, AppState>, url: String, name: String) -> Result<String, String> {
    let bytes = session(&state).await?.client.download(&url).await.map_err(err)?;
    let dir = app.path().download_dir().map_err(err)?;
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches(|c| c == '.' || c == ' ').to_string();
    let clean = if clean.is_empty() { "file".to_string() } else { clean };
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    let mut path = dir.join(&clean);
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.display().to_string())
}

/// `--cleanup` (used by the uninstaller) does its job and exits without opening a window;
/// `--minimized` (used by start-with-Windows) keeps the window hidden in the tray.
fn window_flags() -> StateFlags {
    StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().skip(1).any(|a| a == flag)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if has_flag(&args, "--cleanup") {
        cleanup();
        return;
    }
    let minimized = has_flag(&args, "--minimized");

    tauri::Builder::default()
        // must be first: a second launch (shortcut, autostart + manual start) just shows the running one
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        // remembers window size, position and maximized state (never "hidden": a window saved as hidden would never show again)
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(window_flags()).build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .setup(move |app| {
            let show = MenuItem::with_id(app, "show", "Show Brisk", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Brisk", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            let tray = TrayIconBuilder::with_id("tray")
                .icon(Image::from_bytes(TRAY_ICON)?)
                .tooltip("Brisk")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, ev| match ev.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                        show_main(tray.app_handle());
                    }
                })
                .build(app);
            // Without a tray icon there'd be no way back to a hidden window, so degrade: behave like
            // a normal app (X quits, window always shown) instead of failing to start.
            let tray_ok = tray.is_ok();
            app.state::<AppState>().tray_ok.store(tray_ok, Relaxed);
            // the window is created hidden so a start-with-Windows launch never flashes it
            if !minimized || !tray_ok {
                show_main(app.handle());
            }
            Ok(())
        })
        // Closing the window keeps Brisk running in the tray so notifications keep working.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.app_handle().state::<AppState>().tray_ok.load(Relaxed) {
                    api.prevent_close();
                    let _ = window.app_handle().save_window_state(window_flags()); // hiding isn't quitting: save now
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            track_presence, set_presence_enabled, user_statuses, realtime_status, notification_log, test_notification, open_notification_settings, user_avatars, starred, get_autostart, set_autostart, has_tokens, save_tokens, sign_out, connect, set_muted, set_current, conversations, history,
            replies, send, react, search, history_around, edit_history, get_settings, save_settings, mute_modes, set_channel_mute, unread_threads, mark_thread_read, set_viewing_thread, edit_message, delete_message, mark_read, refresh_unread, set_unread,
            user_names, emoji_list, upload, fetch_file, download_file
        ])
        .run(tauri::generate_context!())
        .expect("error while running Brisk");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_for_notifications() {
        let users = HashMap::from([("U1".to_string(), "Ann".to_string())]);
        assert_eq!(plain("hi <@U1> see <https://x.com/a|the doc> &amp; <!here> <#C1|general>", &users), "hi @Ann see the doc & @here general");
        assert_eq!(plain("broken <tag", &users), "broken <tag");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(pct_decode("my%20file%C3%A9.png"), "my fileé.png");
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%zz"), "%zz");
    }

    #[test]
    fn search_hit_labels() {
        let chans = HashMap::from([("C1".to_string(), ("ops".to_string(), false))]);
        let users = HashMap::from([("U9".to_string(), "Ann".to_string())]);
        let hit = |id: &str, name: &str, im: bool, mpim: bool| SearchHit {
            channel_id: id.into(), channel_name: name.into(), is_im: im, is_mpim: mpim, ..Default::default()
        };
        assert_eq!(hit_label(&hit("C1", "stale", false, false), &chans, &users), ("ops".into(), false), "known conversation wins");
        assert_eq!(hit_label(&hit("D1", "U9", true, false), &chans, &users), ("Ann".into(), true), "IM name is a user id");
        assert_eq!(hit_label(&hit("D2", "U404", true, false), &chans, &users), ("Direct message".into(), true));
        assert_eq!(hit_label(&hit("G1", "mpdm-a--b-1", false, true), &chans, &users), ("a, b".into(), true));
        assert_eq!(hit_label(&hit("C7", "public-unjoined", false, false), &chans, &users), ("public-unjoined".into(), false));
    }

    #[test]
    fn notification_log_keeps_only_the_latest_entries() {
        let mut log = VecDeque::new();
        for i in 0..(NOTIF_LOG_CAP + 10) {
            push_log(&mut log, NotifLog { at: i as i64, who: "a".into(), place: "#c".into(), outcome: "Shown".into(), shown: true });
        }
        assert_eq!(log.len(), NOTIF_LOG_CAP);
        assert_eq!(log.front().unwrap().at, 10, "oldest entries are dropped first");
        assert_eq!(log.back().unwrap().at, (NOTIF_LOG_CAP + 9) as i64);
    }

    #[test]
    fn presence_changes_are_reported_once() {
        let mut m = HashMap::new();
        assert!(apply_presence(&mut m, "U1", true), "first sighting is a change");
        assert!(!apply_presence(&mut m, "U1", true), "same answer is not");
        assert!(apply_presence(&mut m, "U1", false), "going away is");
    }

    #[test]
    fn tracked_people_are_filtered_deduped_and_capped() {
        let bots: HashSet<String> = ["UBOT".to_string()].into();
        let ids = ["U1", "U1", "UBOT", "C9", "W2", "", "U3"].map(String::from).to_vec();
        assert_eq!(normalize_tracked(ids, &bots), ["U1", "W2", "U3"]);
        let many: Vec<String> = (0..200).map(|i| format!("U{i}")).collect();
        assert_eq!(normalize_tracked(many, &bots).len(), MAX_TRACKED);
    }

    #[test]
    fn everything_is_a_valid_mute_mode() {
        assert!(MODES.contains(&"everything") && MODES.contains(&"mentions") && MODES.contains(&"muted"));
    }

    #[test]
    fn command_line_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(has_flag(&a(&["brisk-app.exe", "--cleanup"]), "--cleanup"));
        assert!(has_flag(&a(&["brisk-app.exe", "--minimized"]), "--minimized"));
        assert!(!has_flag(&a(&["brisk-app.exe"]), "--minimized"));
        assert!(!has_flag(&a(&["--cleanup"]), "--cleanup"), "argv[0] is the program, never a flag");
    }

    #[test]
    fn mpim_labels() {
        assert_eq!(mpim_label("mpdm-ann--bob--me-1"), "ann, bob, me");
    }
}

#[cfg(test)]
mod mute_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("brisk-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn mute_modes_roundtrip_and_survive_garbage() {
        let path = tmp("mutes");
        assert!(load_mutes(&path).is_empty(), "missing file -> empty");
        let map = HashMap::from([("C1".to_string(), "muted".to_string()), ("C2".to_string(), "mentions".to_string())]);
        save_json(&path, &map).unwrap();
        assert_eq!(load_mutes(&path), map);
        std::fs::write(&path, "not json").unwrap();
        assert!(load_mutes(&path).is_empty(), "corrupt file -> empty, no crash");
        std::fs::write(&path, r#"{"C1":"bogus","C2":"mentions"}"#).unwrap();
        assert_eq!(load_mutes(&path), HashMap::from([("C2".to_string(), "mentions".to_string())]));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn old_list_format_migrates_to_muted() {
        let path = tmp("mutes-old");
        std::fs::write(&path, r#"["C1","C2"]"#).unwrap();
        let m = load_mutes(&path);
        assert_eq!((m.len(), m["C1"].as_str()), (2, "muted"));
        let _ = std::fs::remove_file(&path);
    }

    fn msg(user: &str, text: &str) -> Message {
        Message { ts: "1.0".into(), user: Some(user.into()), text: text.into(), ..Default::default() }
    }

    #[test]
    fn following_rules() {
        assert!(is_following(&[msg("U1", "mine"), msg("U2", "reply")], "U1"), "started it");
        assert!(is_following(&[msg("U2", "q"), msg("U3", "a"), msg("U1", "me too")], "U1"), "replied");
        assert!(is_following(&[msg("U2", "hey <@U1> look")], "U1"), "mentioned");
        assert!(!is_following(&[msg("U2", "a"), msg("U3", "b")], "U1"), "bystander");
        assert!(!is_following(&[], "U1"));
    }

    #[test]
    fn thread_unread_counts_and_caps() {
        let mut l = vec![];
        upsert_thread(&mut l, "C1", "1.0", "hello", "2.0");
        upsert_thread(&mut l, "C1", "1.0", "hello", "3.0");
        upsert_thread(&mut l, "C2", "1.0", "other", "4.0");
        assert_eq!((l.len(), l[0].count, l[0].last_ts.as_str()), (2, 2, "3.0"));
        for i in 0..THREAD_CAP + 5 {
            upsert_thread(&mut l, "C9", &format!("{i}.0"), "x", "9.0");
        }
        assert_eq!(l.len(), THREAD_CAP);
        assert!(l.iter().all(|t| t.channel == "C9"), "oldest entries are evicted first");
    }
}

#[cfg(test)]
mod alert_tests {
    use super::*;

    fn kw(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn keywords_match_whole_words_case_insensitively() {
        let k = kw(&["refund", "order #", "net 30"]);
        assert_eq!(keyword_hit("Customer wants a REFUND today", &k), Some("refund"));
        assert_eq!(keyword_hit("refunds are slow", &k), None, "no partial-word hits");
        assert_eq!(keyword_hit("prefund", &k), None);
        assert_eq!(keyword_hit("Refund.", &k), Some("refund"), "punctuation is a boundary");
        assert_eq!(keyword_hit("see order #1234", &k), Some("order #"), "non-alnum edge needs no boundary");
        assert_eq!(keyword_hit("terms are Net  30", &k), None, "internal spacing must match");
        assert_eq!(keyword_hit("terms are net 30 days", &k), Some("net 30"));
        assert_eq!(keyword_hit("nothing here", &k), None);
        assert_eq!(keyword_hit("anything", &[]), None);
    }

    #[test]
    fn keyword_match_finds_later_occurrence_and_handles_unicode() {
        assert_eq!(keyword_hit("prefund then refund", &kw(&["refund"])), Some("refund"), "skips a bad first match");
        assert_eq!(keyword_hit("Café menu", &kw(&["café"])), Some("café"));
        assert_eq!(keyword_hit("İstanbul order", &kw(&["order"])), Some("order"));
        assert_eq!(keyword_hit("x", &kw(&[""])), None, "empty keyword never matches");
    }

    #[test]
    fn settings_are_cleaned_up() {
        let s = Settings {
            keywords: kw(&["  Refund ", "refund", "", "big   order", &"x".repeat(61)]),
            dnd: Dnd { start: "25:00".into(), end: "7:5".into(), days: vec![6, 1, 9, 1], ..Default::default() },
        }
        .normalized();
        assert_eq!(s.keywords, ["Refund", "big order"]);
        assert_eq!((s.dnd.start.as_str(), s.dnd.end.as_str()), ("22:00", "07:05"), "bad time -> default, short time -> padded");
        assert_eq!(s.dnd.days, [1, 6]);
    }

    #[test]
    fn partial_settings_files_load_with_defaults() {
        let s: Settings = serde_json::from_str(r#"{"keywords":["a"]}"#).unwrap();
        assert_eq!((s.keywords.len(), s.dnd.enabled, s.dnd.days.len()), (1, false, 7));
        assert!(serde_json::from_str::<Settings>(r#"{"dnd":{"enabled":true}}"#).unwrap().dnd.enabled);
    }

    fn dnd(start: &str, end: &str, days: &[u8]) -> Dnd {
        Dnd { enabled: true, start: start.into(), end: end.into(), days: days.to_vec(), ..Default::default() }
    }
    const T: fn(u32, u32) -> u32 = |h, m| h * 60 + m;

    #[test]
    fn same_day_window() {
        let d = dnd("12:00", "13:30", &[1, 2, 3, 4, 5]);
        assert!(dnd_active(&d, T(12, 0), 3, 0));
        assert!(dnd_active(&d, T(13, 29), 3, 0));
        assert!(!dnd_active(&d, T(13, 30), 3, 0), "end is exclusive");
        assert!(!dnd_active(&d, T(11, 59), 3, 0));
        assert!(!dnd_active(&d, T(12, 30), 0, 0), "Sunday isn't scheduled");
    }

    #[test]
    fn overnight_window_belongs_to_the_day_it_starts_on() {
        // Mon-Fri evenings 22:00 -> 07:00
        let d = dnd("22:00", "07:00", &[1, 2, 3, 4, 5]);
        assert!(dnd_active(&d, T(23, 0), 1, 0), "Monday night");
        assert!(dnd_active(&d, T(6, 59), 2, 0), "Tuesday early morning: Monday's window");
        assert!(!dnd_active(&d, T(7, 0), 2, 0));
        assert!(!dnd_active(&d, T(23, 0), 6, 0), "Saturday night isn't scheduled");
        assert!(dnd_active(&d, T(3, 0), 6, 0), "Saturday 3am: Friday's window runs through the night");
        assert!(!dnd_active(&d, T(3, 0), 0, 0), "Sunday 3am: Saturday isn't scheduled");
    }

    #[test]
    fn overnight_friday_window_runs_into_saturday_morning() {
        let d = dnd("22:00", "07:00", &[5]);
        assert!(dnd_active(&d, T(22, 30), 5, 0));
        assert!(dnd_active(&d, T(3, 0), 6, 0), "Saturday 3am is Friday's window");
        assert!(!dnd_active(&d, T(3, 0), 5, 0), "Friday 3am is Thursday's: not scheduled");
        assert!(dnd_active(&dnd("22:00", "07:00", &[6]), T(3, 0), 0, 0), "Saturday window ends Sunday morning");
        assert!(dnd_active(&dnd("22:00", "07:00", &[0]), T(3, 0), 1, 0), "Sunday window ends Monday (week wraps)");
    }

    #[test]
    fn snooze_beats_everything_and_disabled_means_off() {
        let mut d = dnd("22:00", "07:00", &[]);
        d.enabled = false;
        assert!(!dnd_active(&d, T(23, 0), 1, 100));
        d.snooze_until = Some(200);
        assert!(dnd_active(&d, T(12, 0), 1, 100), "snoozed even though schedule is off");
        assert!(!dnd_active(&d, T(12, 0), 1, 200), "snooze expires");
        assert!(!dnd_active(&dnd("09:00", "09:00", &[0, 1, 2, 3, 4, 5, 6]), T(9, 0), 1, 0), "empty window");
        assert!(!dnd_active(&dnd("bogus", "07:00", &[1]), T(3, 0), 1, 0));
    }
}
