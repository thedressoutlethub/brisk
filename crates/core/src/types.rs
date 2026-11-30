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
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub image_48: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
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
