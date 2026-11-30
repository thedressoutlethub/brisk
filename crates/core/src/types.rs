use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub is_im: bool,
    #[serde(default)]
    pub is_mpim: bool,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub is_member: bool,
    #[serde(default)]
    pub user: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Reaction {
    pub name: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub users: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mimetype: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub url_private: Option<String>,
    #[serde(default)]
    pub thumb_360: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Message {
    pub ts: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub subtype: Option<String>,
    #[serde(default)]
    pub thread_ts: Option<String>,
    #[serde(default)]
    pub reply_count: Option<u32>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub files: Vec<FileInfo>,
    /// Present once a message has been edited: {user, ts}.
    #[serde(default)]
    pub edited: Option<serde_json::Value>,
    /// Bots and apps carry their picture here (`icons.image_48`) instead of a user profile.
    #[serde(default)]
    pub bot_profile: Option<serde_json::Value>,
    #[serde(default)]
    pub icons: Option<serde_json::Value>,
    /// Block Kit blocks from bots/apps. Slack also repeats every normal message's text as `rich_text`
    /// blocks; those add nothing (the UI shows `text`) and roughly double the size of every message, so
    /// they're dropped on the way in.
    #[serde(default, deserialize_with = "keep_rich_blocks", skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<serde_json::Value>,
    /// Legacy attachments, which is also how Slack delivers link previews ("unfurls").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<serde_json::Value>,
}

fn keep_rich_blocks<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<serde_json::Value>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(all.into_iter().filter(|b| b["type"] != "rich_text").collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub image_48: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub status_emoji: Option<String>,
    #[serde(default)]
    pub status_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub real_name: Option<String>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub profile: Option<Profile>,
}

/// Adds or removes `user`'s reaction `name`, idempotently (events can echo our own optimistic updates).
pub fn apply_reaction(rs: &mut Vec<Reaction>, name: &str, user: &str, add: bool) {
    let idx = rs.iter().position(|r| r.name == name);
    match (add, idx) {
        (true, None) => rs.push(Reaction { name: name.into(), count: 1, users: vec![user.into()] }),
        (true, Some(i)) => {
            if !rs[i].users.iter().any(|u| u == user) {
                rs[i].users.push(user.into());
                rs[i].count += 1;
            }
        }
        (false, Some(i)) => {
            rs[i].users.retain(|u| u != user);
            rs[i].count = rs[i].count.saturating_sub(1);
            if rs[i].count == 0 {
                rs.remove(i);
            }
        }
        (false, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn human_messages_drop_their_redundant_rich_text_blocks() {
        let m: Message = serde_json::from_value(json!({
            "ts": "1.0", "text": "hello *world*",
            "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": []}]}]
        }))
        .unwrap();
        assert!(m.blocks.is_empty(), "rich_text only repeats `text`");
        assert!(!serde_json::to_string(&m).unwrap().contains("blocks"), "and isn't stored or sent to the UI");
    }

    #[test]
    fn bot_blocks_and_attachments_survive_a_round_trip() {
        let m: Message = serde_json::from_value(json!({
            "ts": "2.0", "text": "fallback", "bot_id": "B1",
            "blocks": [{"type": "header", "text": {"type": "plain_text", "text": "Order shipped"}}, {"type": "rich_text"}, {"type": "divider"}],
            "attachments": [{"title": "Example", "from_url": "https://example.com", "color": "2eb67d"}]
        }))
        .unwrap();
        assert_eq!(m.blocks.iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(), ["header", "divider"]);
        let again: Message = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!((again.blocks.len(), again.attachments.len()), (2, 1));
        assert_eq!(again.attachments[0]["title"], "Example");
    }

    #[test]
    fn rich_content_is_cached_so_it_shows_after_a_restart() {
        let mut c = crate::cache::Cache::open(":memory:").unwrap();
        let m: Message = serde_json::from_value(json!({"ts": "3.0", "text": "x", "attachments": [{"title": "Preview"}]})).unwrap();
        c.put_messages("C1", &[m]).unwrap();
        assert_eq!(c.get("C1", "3.0").unwrap().unwrap().attachments[0]["title"], "Preview");
    }
}
