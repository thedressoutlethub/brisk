use crate::{error::*, types::*};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};

/// Minimal Slack Web API client. One per workspace.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    token: String,
    base: String,
}

enum Body<'a> {
    Json(&'a Value),
    Form(&'a [(&'a str, String)]),
}

const BULK_TIMEOUT: Duration = Duration::from_secs(600);

impl Client {
    pub fn new(token: impl Into<String>) -> Self {
        Self::with_base(token, "https://slack.com/api")
    }
    pub fn with_base(token: impl Into<String>, base: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build().unwrap(),
            token: token.into(),
            base: base.into(),
        }
    }

    /// Calls a method, retrying once on 429 per Retry-After.
    async fn request(&self, method: &str, body: Body<'_>) -> Result<Value> {
        for attempt in 0..2 {
            let rb = self.http.post(format!("{}/{}", self.base, method)).bearer_auth(&self.token);
            let rb = match &body {
                Body::Json(v) => rb.json(v),
                Body::Form(f) => rb.form(f),
            };
            let resp = rb.send().await?;
            if resp.status() == 429 {
                let secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1);
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                    continue;
                }
                return Err(Error::RateLimited(secs));
            }
            let v: Value = resp.json().await?;
            if v["ok"].as_bool() == Some(true) {
                return Ok(v);
            }
            return Err(Error::Slack(v["error"].as_str().unwrap_or("unknown").into()));
        }
        unreachable!()
    }

    pub async fn call(&self, method: &str, body: Value) -> Result<Value> {
        self.request(method, Body::Json(&body)).await
    }

    fn pick<T: DeserializeOwned>(v: &Value, key: &str) -> Result<Vec<T>> {
        Ok(serde_json::from_value(v[key].clone())?)
    }

    pub async fn auth_test(&self) -> Result<Value> {
        self.call("auth.test", json!({})).await
    }

    /// Lists all conversations, following pagination cursors.
    pub async fn conversations(&self) -> Result<Vec<Channel>> {
        let mut out = vec![];
        let mut cursor = String::new();
        loop {
            let v = self
                .call(
                    "users.conversations",
                    json!({"types":"public_channel,private_channel,im,mpim","limit":200,"cursor":cursor}),
                )
                .await?;
            out.extend(Self::pick::<Channel>(&v, "channels")?);
            cursor = v["response_metadata"]["next_cursor"].as_str().unwrap_or("").into();
            if cursor.is_empty() {
                return Ok(out);
            }
        }
    }

    /// Newest-first page. `latest` (exclusive) pages backwards through history.
    pub async fn history(&self, channel: &str, limit: u32, latest: Option<&str>) -> Result<Vec<Message>> {
        let mut b = json!({"channel":channel,"limit":limit});
        if let Some(l) = latest {
            b["latest"] = l.into();
            b["inclusive"] = false.into();
        }
        Self::pick(&self.call("conversations.history", b).await?, "messages")
    }

    /// A thread, oldest first, parent included. Capped at 5 pages (1000 replies).
    pub async fn replies(&self, channel: &str, thread_ts: &str) -> Result<Vec<Message>> {
        let mut out = vec![];
        let mut cursor = String::new();
        for _ in 0..5 {
            let v = self
                .call(
                    "conversations.replies",
                    json!({"channel":channel,"ts":thread_ts,"limit":200,"cursor":cursor}),
                )
                .await?;
            out.extend(Self::pick::<Message>(&v, "messages")?);
            cursor = v["response_metadata"]["next_cursor"].as_str().unwrap_or("").into();
            if cursor.is_empty() {
                break;
            }
        }
        Ok(out)
    }

    pub async fn users(&self) -> Result<Vec<User>> {
        let mut out = vec![];
        let mut cursor = String::new();
        loop {
            let v = self.call("users.list", json!({"limit":500,"cursor":cursor})).await?;
            out.extend(Self::pick::<User>(&v, "members")?);
            cursor = v["response_metadata"]["next_cursor"].as_str().unwrap_or("").into();
            if cursor.is_empty() {
                return Ok(out);
            }
        }
    }

    pub async fn post(&self, channel: &str, text: &str, thread_ts: Option<&str>) -> Result<Value> {
        let mut b = json!({"channel":channel,"text":text});
        if let Some(t) = thread_ts {
            b["thread_ts"] = t.into();
        }
        self.call("chat.postMessage", b).await
    }

    pub async fn react(&self, channel: &str, ts: &str, name: &str) -> Result<()> {
        self.call("reactions.add", json!({"channel":channel,"timestamp":ts,"name":name})).await.map(|_| ())
    }

    pub async fn unreact(&self, channel: &str, ts: &str, name: &str) -> Result<()> {
        self.call("reactions.remove", json!({"channel":channel,"timestamp":ts,"name":name})).await.map(|_| ())
    }

    /// Custom emoji: name -> image URL, or `alias:other_name`.
    pub async fn emoji_list(&self) -> Result<HashMap<String, String>> {
        let v = self.call("emoji.list", json!({})).await?;
        Ok(serde_json::from_value(v["emoji"].clone())?)
    }

    /// Uploads with Slack's current 3-step flow (files.upload is retired):
    /// reserve a URL, PUT/POST the bytes, then complete and share to the channel/thread.
    pub async fn upload(
        &self,
        channel: &str,
        filename: &str,
        bytes: Vec<u8>,
        comment: Option<&str>,
        thread_ts: Option<&str>,
    ) -> Result<()> {
        let form = [("filename", filename.to_string()), ("length", bytes.len().to_string())];
        let v = self.request("files.getUploadURLExternal", Body::Form(&form)).await?;
        let (url, id) = match (v["upload_url"].as_str(), v["file_id"].as_str()) {
            (Some(u), Some(i)) => (u.to_string(), i.to_string()),
            _ => return Err(Error::Slack("missing upload_url".into())),
        };
        self.http.post(url).timeout(BULK_TIMEOUT).body(bytes).send().await?.error_for_status()?;
        let mut b = json!({"files":[{"id":id,"title":filename}],"channel_id":channel});
        if let Some(c) = comment.filter(|c| !c.is_empty()) {
            b["initial_comment"] = c.into();
        }
        if let Some(t) = thread_ts.filter(|t| !t.is_empty()) {
            b["thread_ts"] = t.into();
        }
        self.call("files.completeUploadExternal", b).await.map(|_| ())
    }

    /// Fetches a private Slack file with our token. Only https *.slack.com URLs are allowed,
    /// so a crafted message can't make the app send the token elsewhere.
    pub async fn download(&self, url: &str) -> Result<Vec<u8>> {
        let u = reqwest::Url::parse(url).map_err(|_| Error::Slack("bad url".into()))?;
        let ok = u.scheme() == "https" && u.host_str().is_some_and(|h| h == "slack.com" || h.ends_with(".slack.com"));
        if !ok {
            return Err(Error::Slack("refusing to fetch a non-Slack url".into()));
        }
        let r = self.http.get(u).timeout(BULK_TIMEOUT).bearer_auth(&self.token).send().await?.error_for_status()?;
        if r.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/html")) {
            return Err(Error::Slack("file not accessible (missing files:read?)".into()));
        }
        Ok(r.bytes().await?.to_vec())
    }

    /// Socket Mode URL; requires an app-level (xapp-) token on this client.
    pub async fn socket_url(&self) -> Result<String> {
        let v = self.call("apps.connections.open", json!({})).await?;
        Ok(v["url"].as_str().unwrap_or_default().to_string())
    }
}
