use crate::{error::*, types::*};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};

/// Minimal Slack Web API client. One per workspace.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    token: String,
    base: String,
}

/// Slack accepts form-encoded bodies on every method, but JSON only on some (several read
/// methods such as conversations.history and search.messages are form-only). So everything is sent
/// as a form; arrays/objects become JSON-encoded strings, as Slack documents.
fn to_form(v: &Value) -> Vec<(String, String)> {
    let Some(obj) = v.as_object() else { return vec![] };
    obj.iter()
        .filter(|(_, val)| !val.is_null())
        .map(|(k, val)| {
            let s = match val {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                other => other.to_string(),
            };
            (k.clone(), s)
        })
        .collect()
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
    async fn request(&self, method: &str, form: Vec<(String, String)>) -> Result<Value> {
        for attempt in 0..2 {
            let resp = self
                .http
                .post(format!("{}/{}", self.base, method))
                .bearer_auth(&self.token)
                .form(&form)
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

    pub async fn call(&self, method: &str, body: Value) -> Result<Value> {
        self.request(method, to_form(&body)).await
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
        self.history_range(channel, limit, None, latest, false).await
    }

    /// Newest-first messages within (`oldest`, `latest`); `inclusive` includes the bounds.
    pub async fn history_range(
        &self,
        channel: &str,
        limit: u32,
        oldest: Option<&str>,
        latest: Option<&str>,
        inclusive: bool,
    ) -> Result<Vec<Message>> {
        let mut b = json!({"channel":channel,"limit":limit});
        if let Some(o) = oldest {
            b["oldest"] = o.into();
        }
        if let Some(l) = latest {
            b["latest"] = l.into();
        }
        if oldest.is_some() || latest.is_some() {
            b["inclusive"] = inclusive.into();
        }
        Self::pick(&self.call("conversations.history", b).await?, "messages")
    }

    /// Messages around `ts`: up to 25 older (including `ts`), then up to 50 newer within 3 hours.
    /// Newest-first, like `history`. Newer messages beyond the window are left out on purpose.
    pub async fn history_around(&self, channel: &str, ts: &str) -> Result<Vec<Message>> {
        let older = self.history_range(channel, 25, None, Some(ts), true).await?;
        let upper = ts.split('.').next().and_then(|s| s.parse::<u64>().ok()).map(|s| format!("{}.000000", s + 3 * 3600));
        let mut newer = self.history_range(channel, 50, Some(ts), upper.as_deref(), false).await?;
        newer.extend(older);
        Ok(newer)
    }

    /// Slack's own search (search.messages), so its operators work: in:#chan from:@name has:link before:date.
    pub async fn search(&self, query: &str, page: u32, sort: &str) -> Result<SearchPage> {
        let sort = if sort == "timestamp" { "timestamp" } else { "score" };
        let v = self
            .call("search.messages", json!({"query":query,"count":20,"page":page.max(1),"sort":sort,"sort_dir":"desc","highlight":true}))
            .await?;
        Ok(parse_search(&v))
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
        let mut b = json!({"channel":channel,"text":text,"unfurl_links":true,"unfurl_media":true});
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

    /// Edits one of our own messages (Slack rejects others' unless admin).
    pub async fn update(&self, channel: &str, ts: &str, text: &str) -> Result<()> {
        self.call("chat.update", json!({"channel":channel,"ts":ts,"text":text})).await.map(|_| ())
    }

    pub async fn delete(&self, channel: &str, ts: &str) -> Result<()> {
        self.call("chat.delete", json!({"channel":channel,"ts":ts})).await.map(|_| ())
    }

    /// Moves the read cursor, which syncs unread state to Slack's other clients.
    pub async fn mark(&self, channel: &str, ts: &str) -> Result<()> {
        self.call("conversations.mark", json!({"channel":channel,"ts":ts})).await.map(|_| ())
    }

    /// How many unread messages this conversation has for the user (capped at 999).
    /// Uses Slack's own counter when `conversations.info` provides one; otherwise counts the
    /// messages newer than the read cursor (one extra call, only when there may be any).
    pub async fn unread_count(&self, channel: &str, me: &str) -> Result<u32> {
        let v = self.call("conversations.info", json!({"channel":channel})).await?;
        let info = parse_unread_info(&v["channel"]);
        if let Some(n) = info.count {
            return Ok(n.min(999) as u32);
        }
        let Some(read) = info.last_read.filter(|r| !r.is_empty() && !r.starts_with("0000000000")) else {
            return Ok(0); // never read: no cursor to count from
        };
        if info.latest.as_deref().is_some_and(|l| l <= read.as_str()) {
            return Ok(0);
        }
        let msgs = self.history_range(channel, 100, Some(&read), None, false).await?;
        Ok(count_unread_messages(&msgs, me))
    }

    /// Conversations the user starred in Slack (the one piece of "sidebar organisation" the API exposes).
    pub async fn starred_conversations(&self) -> Result<Vec<String>> {
        let mut out = vec![];
        for page in 1..=5 {
            let v = self.call("stars.list", json!({"count":100,"page":page})).await?;
            for it in v["items"].as_array().into_iter().flatten() {
                if matches!(it["type"].as_str(), Some("channel" | "group" | "im" | "mpim")) {
                    if let Some(c) = it["channel"].as_str() {
                        out.push(c.to_string());
                    }
                }
            }
            if page >= v["paging"]["pages"].as_u64().unwrap_or(1) {
                break;
            }
        }
        Ok(out)
    }

    /// Whether a person is currently active in Slack (as opposed to away). One call per person.
    pub async fn presence(&self, user: &str) -> Result<bool> {
        let v = self.call("users.getPresence", json!({"user":user})).await?;
        Ok(parse_presence(&v))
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
        let v = self.call("files.getUploadURLExternal", json!({"filename":filename,"length":bytes.len()})).await?;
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchHit {
    pub channel_id: String,
    pub channel_name: String,
    pub is_im: bool,
    pub is_mpim: bool,
    pub is_private: bool,
    pub user: Option<String>,
    pub username: Option<String>,
    pub ts: String,
    /// with Slack's highlight markers (U+E000 / U+E001) around matched terms
    pub text: String,
    pub permalink: String,
    /// set when the hit is a reply inside a thread
    pub thread_ts: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchPage {
    pub total: u64,
    pub page: u64,
    pub pages: u64,
    pub hits: Vec<SearchHit>,
}

/// Slack permalinks to thread replies carry `?thread_ts=...`.
pub fn thread_ts_from_permalink(url: &str) -> Option<String> {
    reqwest::Url::parse(url).ok()?.query_pairs().find(|(k, _)| k == "thread_ts").map(|(_, v)| v.into_owned())
}

pub fn parse_search(v: &Value) -> SearchPage {
    let m = &v["messages"];
    let hits = m["matches"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let ts = x["ts"].as_str()?;
                    let c = &x["channel"];
                    let permalink = x["permalink"].as_str().unwrap_or("");
                    Some(SearchHit {
                        channel_id: c["id"].as_str()?.into(),
                        channel_name: c["name"].as_str().unwrap_or("").into(),
                        is_im: c["is_im"].as_bool().unwrap_or(false),
                        is_mpim: c["is_mpim"].as_bool().unwrap_or(false),
                        is_private: c["is_private"].as_bool().unwrap_or(false),
                        user: x["user"].as_str().map(Into::into),
                        username: x["username"].as_str().map(Into::into),
                        ts: ts.into(),
                        text: x["text"].as_str().unwrap_or("").into(),
                        permalink: permalink.into(),
                        thread_ts: x["thread_ts"]
                            .as_str()
                            .map(Into::into)
                            .or_else(|| thread_ts_from_permalink(permalink))
                            .filter(|t| t != ts),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let p = &m["paging"];
    SearchPage {
        total: p["total"].as_u64().or_else(|| m["total"].as_u64()).unwrap_or(0),
        page: p["page"].as_u64().unwrap_or(1),
        pages: p["pages"].as_u64().unwrap_or(1),
        hits,
    }
}

/// `users.getPresence` answers "active" or "away".
pub fn parse_presence(v: &Value) -> bool {
    v["presence"].as_str() == Some("active")
}

#[derive(Debug, Default, PartialEq)]
pub struct UnreadInfo {
    pub count: Option<u64>,
    pub last_read: Option<String>,
    pub latest: Option<String>,
}

/// Pulls what we need out of a `conversations.info` channel object.
pub fn parse_unread_info(c: &Value) -> UnreadInfo {
    UnreadInfo {
        count: c["unread_count_display"].as_u64().or_else(|| c["unread_count"].as_u64()),
        last_read: c["last_read"].as_str().map(Into::into),
        latest: c["latest"]["ts"].as_str().or_else(|| c["latest"].as_str()).map(Into::into),
    }
}

/// Messages that count as unread: other people's real messages, not our own or join/leave noise.
pub fn count_unread_messages(msgs: &[Message], me: &str) -> u32 {
    msgs.iter()
        .filter(|m| m.user.as_deref() != Some(me))
        .filter(|m| matches!(m.subtype.as_deref(), None | Some("file_share" | "thread_broadcast" | "bot_message")))
        .count() as u32
}

/// Reads unread state from a `conversations.info` channel object. Prefers Slack's own
/// counters, falling back to comparing the newest message against the read cursor.
pub fn parse_unread(c: &Value) -> bool {
    if let Some(n) = c["unread_count_display"].as_u64().or_else(|| c["unread_count"].as_u64()) {
        return n > 0;
    }
    let latest = c["latest"]["ts"].as_str().or_else(|| c["latest"].as_str());
    match (latest, c["last_read"].as_str()) {
        (Some(l), Some(r)) => l > r,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding_stringifies_values_and_skips_nulls() {
        let f: std::collections::HashMap<_, _> =
            to_form(&json!({"a":"x","n":5,"b":true,"skip":null,"files":[{"id":"F1"}]})).into_iter().collect();
        assert_eq!((f["a"].as_str(), f["n"].as_str(), f["b"].as_str()), ("x", "5", "true"));
        assert!(!f.contains_key("skip"));
        assert_eq!(f["files"], r#"[{"id":"F1"}]"#, "nested values become JSON strings");
    }

    #[test]
    fn search_results_parse() {
        let v = json!({"ok":true,"messages":{"total":41,"paging":{"count":20,"total":41,"page":2,"pages":3},"matches":[
          {"ts":"1700000002.000100","text":"a \u{e000}refund\u{e001} request","user":"U1","username":"ann",
           "permalink":"https://x.slack.com/archives/C1/p1700000002000100?thread_ts=1700000001.000100&cid=C1",
           "channel":{"id":"C1","name":"ops","is_private":false,"is_im":false}},
          {"ts":"5.0","text":"dm","channel":{"id":"D1","name":"U9","is_im":true},"permalink":"https://x.slack.com/archives/D1/p5"},
          {"text":"malformed, no ts","channel":{"id":"C2"}}]}});
        let p = parse_search(&v);
        assert_eq!((p.total, p.page, p.pages, p.hits.len()), (41, 2, 3, 2), "malformed entries are skipped");
        assert_eq!(p.hits[0].thread_ts.as_deref(), Some("1700000001.000100"), "reply detected from permalink");
        assert!(p.hits[0].text.contains('\u{e000}'));
        assert!(p.hits[1].is_im && p.hits[1].thread_ts.is_none());
        assert_eq!(parse_search(&json!({"ok":true})).hits.len(), 0);
    }

    #[test]
    fn thread_ts_ignores_top_level_posts() {
        let v = json!({"messages":{"matches":[{"ts":"1.0","permalink":"https://x.slack.com/archives/C1/p1?thread_ts=1.0","channel":{"id":"C1"}}]}});
        assert!(parse_search(&v).hits[0].thread_ts.is_none(), "thread_ts == ts means it's the parent");
    }

    /// Spins up a one-shot HTTP server and returns what the client actually put on the wire.
    #[tokio::test]
    async fn requests_are_form_encoded_with_bearer_auth() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut got = String::new();
            loop {
                let n = sock.read(&mut buf).await.unwrap();
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
                let (head, body) = got.split_once("\r\n\r\n").unwrap_or((&got, ""));
                let want = head.to_lowercase().split("content-length: ").nth(1).and_then(|r| r.split("\r\n").next()?.trim().parse::<usize>().ok()).unwrap_or(0);
                if body.len() >= want { break; }
            }
            let body = r#"{"ok":true,"messages":[]}"#;
            sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body).as_bytes()).await.unwrap();
            got
        });
        let c = Client::with_base("xoxp-secret", format!("http://127.0.0.1:{port}"));
        c.history_range("C1", 25, Some("1.0"), Some("2.0"), true).await.unwrap();
        let req = server.await.unwrap().to_lowercase();
        assert!(req.starts_with("post /conversations.history"), "{req}");
        assert!(req.contains("content-type: application/x-www-form-urlencoded"), "{req}");
        assert!(req.contains("authorization: bearer xoxp-secret"), "{req}");
        let body = req.split("\r\n\r\n").nth(1).unwrap();
        for part in ["channel=c1", "limit=25", "oldest=1.0", "latest=2.0", "inclusive=true"] {
            assert!(body.contains(part), "missing {part} in {body}");
        }
    }

    #[test]
    fn presence_is_active_only_when_slack_says_so() {
        assert!(parse_presence(&json!({"ok": true, "presence": "active"})));
        assert!(!parse_presence(&json!({"ok": true, "presence": "away"})));
        assert!(!parse_presence(&json!({"ok": true})), "unknown is not active");
    }

    #[test]
    fn profile_status_parses() {
        let u: User = serde_json::from_value(json!({"id": "U1", "name": "ann", "is_bot": false,
            "profile": {"image_48": "https://x/y.png", "status_emoji": ":palm_tree:", "status_text": "On vacation"}})).unwrap();
        let p = u.profile.unwrap();
        assert_eq!((p.status_emoji.as_deref(), p.status_text.as_deref()), (Some(":palm_tree:"), Some("On vacation")));
        assert!(!u.is_bot);
    }

    #[test]
    fn unread_info_prefers_counters_and_keeps_the_cursor() {
        let i = parse_unread_info(&json!({"unread_count_display": 4, "last_read": "5.0", "latest": {"ts": "9.0"}}));
        assert_eq!((i.count, i.last_read.as_deref(), i.latest.as_deref()), (Some(4), Some("5.0"), Some("9.0")));
        assert_eq!(parse_unread_info(&json!({"unread_count": 2})).count, Some(2));
        assert_eq!(parse_unread_info(&json!({"last_read": "5.0"})).count, None, "no counter: caller counts messages");
    }

    #[test]
    fn unread_messages_exclude_own_and_noise() {
        let m = |user: &str, subtype: Option<&str>| Message {
            ts: "1.0".into(), user: Some(user.into()), subtype: subtype.map(Into::into), ..Default::default()
        };
        let msgs = vec![m("U2", None), m("U1", None), m("U3", Some("channel_join")), m("U4", Some("file_share")), m("U5", Some("bot_message"))];
        assert_eq!(count_unread_messages(&msgs, "U1"), 3, "own message and join/leave notices don't count");
        assert_eq!(count_unread_messages(&[], "U1"), 0);
    }

    #[test]
    fn unread_from_counters() {
        assert!(parse_unread(&json!({"unread_count_display": 3, "last_read": "5.0"})));
        assert!(!parse_unread(&json!({"unread_count_display": 0, "unread_count": 4})));
        assert!(parse_unread(&json!({"unread_count": 1})));
    }

    #[test]
    fn unread_from_read_cursor() {
        assert!(parse_unread(&json!({"last_read": "1700000001.000100", "latest": {"ts": "1700000002.000100"}})));
        assert!(!parse_unread(&json!({"last_read": "1700000002.000100", "latest": {"ts": "1700000002.000100"}})));
        assert!(parse_unread(&json!({"last_read": "1.0", "latest": "2.0"})));
        assert!(!parse_unread(&json!({})), "unknown state must not show as unread");
    }
}
