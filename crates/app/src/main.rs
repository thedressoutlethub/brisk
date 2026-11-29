#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use brisk_core::{api::Client, cache::Cache, socket, types::*};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex};
use tauri::{async_runtime, AppHandle, Emitter, Manager, State};

const SERVICE: &str = "brisk";

struct Session {
    client: Client,
    cache: Mutex<Cache>,
    users: Mutex<HashMap<String, String>>,
}

#[derive(Default)]
struct AppState(tokio::sync::Mutex<Option<std::sync::Arc<Session>>>);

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

    let users: HashMap<String, String> = client
        .users()
        .await
        .map_err(err)?
        .into_iter()
        .filter(|u| !u.deleted)
        .map(|u| (u.id, u.real_name.filter(|n| !n.is_empty()).unwrap_or(u.name)))
        .collect();

    let session = std::sync::Arc::new(Session { client, cache: Mutex::new(cache), users: Mutex::new(users) });
    *state.0.lock().await = Some(session.clone());

    // Realtime loop: reconnects forever, with a short backoff on errors.
    let socket_client = Client::new(app_tok);
    async_runtime::spawn(async move {
        loop {
            match socket_client.socket_url().await {
                Ok(url) => {
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
                    let fwd = {
                        let app = app.clone();
                        let session = session.clone();
                        async_runtime::spawn(async move {
                            while let Some(ev) = rx.recv().await {
                                if ev["type"] == "message" && ev["subtype"].is_null() {
                                    if let (Some(ch), Ok(m)) =
                                        (ev["channel"].as_str(), serde_json::from_value::<Message>(ev.clone()))
                                    {
                                        let _ = session.cache.lock().unwrap().put_messages(ch, &[m]);
                                    }
                                }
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

async fn session(state: &State<'_, AppState>) -> Result<std::sync::Arc<Session>, String> {
    state.0.lock().await.clone().ok_or_else(|| "not connected".to_string())
}

#[tauri::command]
async fn conversations(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let s = session(&state).await?;
    let mut chans: Vec<Channel> = s.client.conversations().await.map_err(err)?;
    let users = s.users.lock().unwrap();
    chans.sort_by_key(|c| (c.is_im, c.name.clone().unwrap_or_default().to_lowercase()));
    Ok(chans
        .into_iter()
        .map(|c| {
            let label = if c.is_im {
                c.user.as_ref().and_then(|u| users.get(u)).cloned().unwrap_or_else(|| "Direct message".into())
            } else {
                c.name.clone().unwrap_or_else(|| "group".into())
            };
            json!({ "id": c.id, "label": label, "is_im": c.is_im, "is_private": c.is_private })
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
async fn send(state: State<'_, AppState>, channel: String, text: String, thread_ts: Option<String>) -> Result<(), String> {
    let s = session(&state).await?;
    s.client.post(&channel, &text, thread_ts.as_deref()).await.map_err(err).map(|_| ())
}

#[tauri::command]
async fn user_names(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    Ok(session(&state).await?.users.lock().unwrap().clone())
}

fn main() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            has_tokens, save_tokens, sign_out, connect, conversations, history, send, user_names
        ])
        .run(tauri::generate_context!())
        .expect("error while running Brisk");
}
