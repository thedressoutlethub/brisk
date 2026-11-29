use crate::{error::*, types::*};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::time::Duration;

/// Minimal Slack Web API client. One per workspace.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    token: String,
    base: String,
}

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
    pub async fn call(&self, method: &str, body: Value) -> Result<Value> {
        for attempt in 0..2 {
            let resp = self
                .http
                .post(format!("{}/{}", self.base, method))
                .bearer_auth(&self.token)
                .json(&body)
                .send()
                .await?;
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

    pub async fn replies(&self, channel: &str, thread_ts: &str) -> Result<Vec<Message>> {
        let v = self.call("conversations.replies", json!({"channel":channel,"ts":thread_ts})).await?;
        Self::pick(&v, "messages")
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

    /// Socket Mode URL; requires an app-level (xapp-) token on this client.
    pub async fn socket_url(&self) -> Result<String> {
        let v = self.call("apps.connections.open", json!({})).await?;
        Ok(v["url"].as_str().unwrap_or_default().to_string())
    }
}
