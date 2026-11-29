#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use brisk_core::{api::Client, cache::Cache, socket, types::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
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
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn secret(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, name).map_err(err)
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
    Client::new(user.clone()).auth_test().await.map_err(err)?;
    secret("user")?.set_password(&user).map_err(err)?;
    secret("app")?.set_password(&app).map_err(err)?;
    Ok(())
}

#[tauri::command]
fn sign_out() -> Result<(), String> {
    for n in ["user", "app"] {
        let _ = secret(n)?.delete_credential();
    }
    Ok(())
}

// ---------- per-channel mute ----------

const MODES: [&str; 2] = ["muted", "mentions"];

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
        let direct = ev["text"].as_str().is_some_and(|t| t.contains(&format!("<@{}>", s.me)));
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

/// Slack mrkdwn -> plain text for a notification body.
fn plain(text: &str, users: &HashMap<String, String>) -> String {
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
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").chars().take(200).collect()
}

/// Windows: a native toast whose click brings Brisk forward and tells the UI where to go.
/// (tauri-plugin-notification has no click callback on desktop.) Other platforms use the plugin.
#[cfg(windows)]
fn show_notification(app: &AppHandle, title: &str, body: &str, target: Value) {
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
    if shown.is_err() {
        let _ = app.notification().builder().title(title).body(body).show();
    }
}

#[cfg(not(windows))]
fn show_notification(app: &AppHandle, title: &str, body: &str, _target: Value) {
    let _ = app.notification().builder().title(title).body(body).show();
}

fn notify(app: &AppHandle, s: &Session, muted: &AtomicBool, ev: &Value, followed: bool) {
    if muted.load(Relaxed) {
        return;
    }
    let user = ev["user"].as_str().unwrap_or("");
    if user == s.me {
        return;
    }
    let ch = ev["channel"].as_str().unwrap_or("");
    let text = ev["text"].as_str().unwrap_or("");
    match s.mute.lock().unwrap().get(ch).map(String::as_str) {
        Some("muted") => return,
        Some("mentions") if !text.contains(&format!("<@{}>", s.me)) => return,
        _ => {}
    }
    let (label, dm) = s
        .chans
        .lock()
        .unwrap()
        .get(ch)
        .cloned()
        .unwrap_or_else(|| (String::new(), ch.starts_with('D')));
    let mention = text.contains(&format!("<@{}>", s.me))
        || ["<!channel>", "<!here>", "<!everyone>"].iter().any(|t| text.contains(t));
    if !(dm || mention || followed) {
        return;
    }
    let win = app.get_webview_window("main");
    let focused = win.as_ref().and_then(|w| w.is_focused().ok()).unwrap_or(false);
    if focused && *s.current.lock().unwrap() == ch {
        return;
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
    let title = if dm {
        sender
    } else if followed {
        format!("{sender} replied in a thread in #{label}")
    } else {
        format!("{sender} in #{label}")
    };
    // clicking the toast opens this conversation (and the thread, for replies)
    let thread = ev["thread_ts"].as_str().filter(|t| Some(*t) != ev["ts"].as_str());
    show_notification(app, &title, &body, json!({ "channel": ch, "thread_ts": thread }));
    if let (Some(w), false) = (win, focused) {
        let _ = w.request_user_attention(Some(UserAttentionType::Informational));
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
                    let _ = s.cache.lock().unwrap().put_messages(ch, &[m]);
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

    let users: HashMap<String, String> = client
        .users()
        .await
        .map_err(err)?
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
        mute: Mutex::new(load_mutes(&mute_path)),
        mute_path,
        threads: Mutex::new(load_json(&threads_path)),
        threads_path,
        following: Mutex::new(HashMap::new()),
        viewing_thread: Mutex::new(None),
    });
    *state.session.lock().await = Some(session.clone());

    // Realtime loop: reconnects forever, with a short backoff on errors.
    let socket_client = Client::new(app_tok);
    let muted = state.muted.clone();
    async_runtime::spawn(async move {
        loop {
            match socket_client.socket_url().await {
                Ok(url) => {
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
                    let fwd = {
                        let (app, session, muted) = (app.clone(), session.clone(), muted.clone());
                        async_runtime::spawn(async move {
                            while let Some(ev) = rx.recv().await {
                                handle_event(&app, &session, &muted, &ev);
                                let _ = app.emit("slack-event", ev);
                            }
                        })
                    };
                    let _ = socket::run(&url, tx).await;
                    fwd.abort();
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(5)).await,
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });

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
            json!({ "id": c.id, "label": label, "is_dm": is_dm, "is_private": c.is_private })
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
    s.cache.lock().unwrap().put_messages(&channel, &fresh).map_err(err)?;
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
        m.edited = Some(json!({ "user": s.me }));
        let _ = cache.put_messages(&channel, &[m]);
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

// ---------- read state ----------

#[tauri::command]
async fn mark_read(state: State<'_, AppState>, channel: String, ts: String) -> Result<(), String> {
    session(&state).await?.client.mark(&channel, &ts).await.map_err(err)
}

/// Asks Slack which conversations are unread (all of them, or just `channels`) and emits an
/// `unread-state` event per answer, so the sidebar fills in progressively. Paced to respect
/// Slack's rate limits; gives up quietly if rate limited.
#[tauri::command]
async fn refresh_unread(app: AppHandle, state: State<'_, AppState>, channels: Option<Vec<String>>) -> Result<(), String> {
    let s = session(&state).await?;
    if s.scanning.swap(true, Relaxed) {
        return Ok(());
    }
    let muted = s.mute.lock().unwrap().clone();
    let ids: Vec<String> = channels
        .unwrap_or_else(|| s.chans.lock().unwrap().keys().cloned().collect())
        .into_iter()
        .filter(|id| !muted.contains_key(id)) // muted and mentions-only channels aren't scanned
        .collect();
    for id in ids.into_iter().take(300) {
        match s.client.is_unread(&id).await {
            Ok(unread) => {
                let _ = app.emit("unread-state", json!({ "channel": id, "unread": unread }));
            }
            Err(brisk_core::error::Error::RateLimited(_)) => break,
            Err(_) => {}
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
    s.scanning.store(false, Relaxed);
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
fn set_unread(app: AppHandle, count: u32) {
    if let Some(tray) = app.tray_by_id("tray") {
        let tip = if count > 0 { format!("Brisk — {count} unread") } else { "Brisk".to_string() };
        let _ = tray.set_tooltip(Some(tip));
        if let Ok(img) = Image::from_bytes(if count > 0 { TRAY_ICON_UNREAD } else { TRAY_ICON }) {
            let _ = tray.set_icon(Some(img));
        }
    }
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

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .manage(AppState::default())
        .setup(|app| {
            let show = MenuItem::with_id(app, "show", "Show Brisk", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Brisk", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &quit])?;
            TrayIconBuilder::with_id("tray")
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
                .build(app)?;
            Ok(())
        })
        // Closing the window keeps Brisk running in the tray so notifications keep working.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            has_tokens, save_tokens, sign_out, connect, set_muted, set_current, conversations, history,
            replies, send, react, mute_modes, set_channel_mute, unread_threads, mark_thread_read, set_viewing_thread, edit_message, delete_message, mark_read, refresh_unread, set_unread,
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
