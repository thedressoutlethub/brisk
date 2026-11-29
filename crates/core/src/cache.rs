use crate::{error::Result, types::*};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// How many earlier versions to keep per message, and for how long.
const MAX_VERSIONS: i64 = 50;
const KEEP_SECS: i64 = 180 * 24 * 3600;

/// An earlier version of an edited message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub text: String,
    /// Slack timestamp from which this text was the current one (when it was posted or edited in).
    pub at: String,
}

/// On-disk cache so startup is instant and RAM holds only the visible window.
/// Whole messages are stored as JSON so reactions/files survive a restart.
pub struct Cache(Connection);

impl Cache {
    pub fn open(path: &str) -> Result<Self> {
        let c = Connection::open(path)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             DROP TABLE IF EXISTS messages; DROP TABLE IF EXISTS users;
             CREATE TABLE IF NOT EXISTS messages_v2(
               channel TEXT NOT NULL, ts TEXT NOT NULL, thread_ts TEXT, json TEXT NOT NULL,
               PRIMARY KEY(channel, ts));
             CREATE TABLE IF NOT EXISTS edit_versions(
               id INTEGER PRIMARY KEY AUTOINCREMENT, channel TEXT NOT NULL, ts TEXT NOT NULL,
               text TEXT NOT NULL, at TEXT NOT NULL, seen INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS edit_versions_msg ON edit_versions(channel, ts, id);",
        )?;
        c.execute("DELETE FROM edit_versions WHERE seen < ?1", params![unix_now() - KEEP_SECS])?;
        Ok(Self(c))
    }

    pub fn put_messages(&mut self, channel: &str, msgs: &[Message]) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO messages_v2(channel,ts,thread_ts,json) VALUES(?,?,?,?)",
            )?;
            for m in msgs {
                st.execute(params![channel, m.ts, m.thread_ts, serde_json::to_string(m)?])?;
            }
        }
        Ok(tx.commit()?)
    }

    pub fn get(&self, channel: &str, ts: &str) -> Result<Option<Message>> {
        get_in(&self.0, channel, ts)
    }

    /// Like `put_messages`, but when a message's text differs from what we had stored, the old
    /// text is kept as an earlier version. `previous` is a fallback for a single-message update
    /// when nothing is stored yet (the `previous_message` of a `message_changed` event).
    pub fn put_tracked(&mut self, channel: &str, msgs: &[Message], previous: Option<&Message>) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO messages_v2(channel,ts,thread_ts,json) VALUES(?,?,?,?)",
            )?;
            for m in msgs {
                let old = get_in(&tx, channel, &m.ts)?.or_else(|| previous.filter(|p| p.ts == m.ts).cloned());
                if let Some(old) = old.filter(|o| !o.text.is_empty() && !m.text.is_empty() && o.text != m.text) {
                    let at = old.edited.as_ref().and_then(|e| e["ts"].as_str()).unwrap_or(&old.ts).to_string();
                    tx.execute(
                        "INSERT INTO edit_versions(channel,ts,text,at,seen) VALUES(?,?,?,?,?)",
                        params![channel, m.ts, old.text, at, unix_now()],
                    )?;
                    tx.execute(
                        "DELETE FROM edit_versions WHERE channel=?1 AND ts=?2 AND id NOT IN
                           (SELECT id FROM edit_versions WHERE channel=?1 AND ts=?2 ORDER BY id DESC LIMIT ?3)",
                        params![channel, m.ts, MAX_VERSIONS],
                    )?;
                }
                st.execute(params![channel, m.ts, m.thread_ts, serde_json::to_string(m)?])?;
            }
        }
        Ok(tx.commit()?)
    }

    /// Earlier versions of a message, oldest first (the current text is not included).
    pub fn versions(&self, channel: &str, ts: &str) -> Result<Vec<Version>> {
        let mut st = self
            .0
            .prepare_cached("SELECT text, at FROM edit_versions WHERE channel=?1 AND ts=?2 ORDER BY id")?;
        let rows = st.query_map(params![channel, ts], |r| Ok(Version { text: r.get(0)?, at: r.get(1)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Removes the message and its edit history: deleting a message deletes what it said.
    pub fn delete(&mut self, channel: &str, ts: &str) -> Result<()> {
        self.0.execute("DELETE FROM messages_v2 WHERE channel=?1 AND ts=?2", params![channel, ts])?;
        self.0.execute("DELETE FROM edit_versions WHERE channel=?1 AND ts=?2", params![channel, ts])?;
        Ok(())
    }

    pub fn apply_reaction(&mut self, channel: &str, ts: &str, name: &str, user: &str, add: bool) -> Result<()> {
        if let Some(mut m) = self.get(channel, ts)? {
            apply_reaction(&mut m.reactions, name, user, add);
            self.put_messages(channel, &[m])?;
        }
        Ok(())
    }

    /// Newest-first page of top-level messages (thread replies excluded),
    /// keyset-paginated by ts (no OFFSET scans).
    pub fn page(&self, channel: &str, before: Option<&str>, limit: u32) -> Result<Vec<Message>> {
        let mut st = self.0.prepare_cached(
            "SELECT json FROM messages_v2
             WHERE channel=?1 AND ts < COALESCE(?2,'z') AND (thread_ts IS NULL OR thread_ts = ts)
             ORDER BY ts DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![channel, before, limit], |r| r.get::<_, String>(0))?;
        let mut out = vec![];
        for j in rows {
            if let Ok(m) = serde_json::from_str(&j?) {
                out.push(m);
            }
        }
        Ok(out)
    }
}

fn get_in(c: &Connection, channel: &str, ts: &str) -> Result<Option<Message>> {
    let j: Option<String> = c
        .query_row("SELECT json FROM messages_v2 WHERE channel=?1 AND ts=?2", params![channel, ts], |r| r.get(0))
        .optional()?;
    Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn msg(i: u32) -> Message {
        Message { ts: format!("{i}.0"), user: Some("U1".into()), text: format!("m{i}"), ..Default::default() }
    }

    #[test]
    fn roundtrip_and_paging() {
        let mut c = Cache::open(":memory:").unwrap();
        let msgs: Vec<Message> = (1..=5).map(msg).collect();
        c.put_messages("C1", &msgs).unwrap();
        let p = c.page("C1", None, 2).unwrap();
        assert_eq!(p.iter().map(|m| m.ts.as_str()).collect::<Vec<_>>(), ["5.0", "4.0"]);
        assert_eq!(c.page("C1", Some("4.0"), 10).unwrap().len(), 3);
    }

    #[test]
    fn thread_replies_are_not_in_channel_pages() {
        let mut c = Cache::open(":memory:").unwrap();
        let mut reply = msg(2);
        reply.thread_ts = Some("1.0".into());
        let mut parent = msg(1);
        parent.thread_ts = Some("1.0".into());
        c.put_messages("C1", &[parent, reply, msg(3)]).unwrap();
        let ts: Vec<_> = c.page("C1", None, 10).unwrap().into_iter().map(|m| m.ts).collect();
        assert_eq!(ts, ["3.0", "1.0"]);
    }

    #[test]
    fn reactions_persist_and_are_idempotent() {
        let mut c = Cache::open(":memory:").unwrap();
        c.put_messages("C1", &[msg(1)]).unwrap();
        c.apply_reaction("C1", "1.0", "tada", "U1", true).unwrap();
        c.apply_reaction("C1", "1.0", "tada", "U1", true).unwrap(); // echo of our own add
        c.apply_reaction("C1", "1.0", "tada", "U2", true).unwrap();
        let m = c.get("C1", "1.0").unwrap().unwrap();
        assert_eq!((m.reactions[0].count, m.reactions[0].users.len()), (2, 2));
        c.apply_reaction("C1", "1.0", "tada", "U1", false).unwrap();
        c.apply_reaction("C1", "1.0", "tada", "U2", false).unwrap();
        assert!(c.get("C1", "1.0").unwrap().unwrap().reactions.is_empty());
    }

    #[test]
    fn delete_removes() {
        let mut c = Cache::open(":memory:").unwrap();
        c.put_messages("C1", &[msg(1)]).unwrap();
        c.delete("C1", "1.0").unwrap();
        assert!(c.get("C1", "1.0").unwrap().is_none());
    }

    fn edited(ts: &str, text: &str, edit_ts: Option<&str>) -> Message {
        Message {
            ts: ts.into(),
            text: text.into(),
            edited: edit_ts.map(|e| serde_json::json!({"user":"U1","ts":e})),
            ..Default::default()
        }
    }
    fn texts(c: &Cache, ts: &str) -> Vec<String> {
        c.versions("C1", ts).unwrap().into_iter().map(|v| v.text).collect()
    }

    #[test]
    fn edits_are_recorded_oldest_first_with_their_timestamps() {
        let mut c = Cache::open(":memory:").unwrap();
        c.put_tracked("C1", &[edited("10.0", "v1", None)], None).unwrap();
        assert!(texts(&c, "10.0").is_empty(), "a first sighting is not an edit");
        c.put_tracked("C1", &[edited("10.0", "v2", Some("20.0"))], None).unwrap();
        c.put_tracked("C1", &[edited("10.0", "v3", Some("30.0"))], None).unwrap();
        let v = c.versions("C1", "10.0").unwrap();
        assert_eq!(v, vec![Version { text: "v1".into(), at: "10.0".into() }, Version { text: "v2".into(), at: "20.0".into() }]);
        assert_eq!(c.get("C1", "10.0").unwrap().unwrap().text, "v3");
    }

    #[test]
    fn replaying_the_same_state_never_duplicates_history() {
        let mut c = Cache::open(":memory:").unwrap();
        c.put_tracked("C1", &[edited("10.0", "v1", None)], None).unwrap();
        for _ in 0..3 {
            c.put_tracked("C1", &[edited("10.0", "v2", Some("20.0"))], Some(&edited("10.0", "v1", None))).unwrap();
        }
        assert_eq!(texts(&c, "10.0"), ["v1"]);
    }

    #[test]
    fn non_text_changes_are_not_edits() {
        let mut c = Cache::open(":memory:").unwrap();
        let mut m = edited("10.0", "same", None);
        c.put_tracked("C1", &[m.clone()], None).unwrap();
        m.reply_count = Some(3);
        m.reactions = vec![Reaction { name: "tada".into(), count: 1, users: vec!["U2".into()] }];
        c.put_tracked("C1", &[m], None).unwrap();
        assert!(texts(&c, "10.0").is_empty());
    }

    #[test]
    fn event_fallback_covers_messages_we_never_stored() {
        let mut c = Cache::open(":memory:").unwrap();
        // message_changed for a message sent before Brisk ever saw it: previous_message supplies v1
        c.put_tracked("C1", &[edited("10.0", "v2", Some("20.0"))], Some(&edited("10.0", "v1", None))).unwrap();
        assert_eq!(texts(&c, "10.0"), ["v1"]);
        // ...but a previous_message for a *different* message is ignored
        c.put_tracked("C1", &[edited("11.0", "x", None)], Some(&edited("99.0", "y", None))).unwrap();
        assert!(texts(&c, "11.0").is_empty());
    }

    #[test]
    fn history_is_per_channel_capped_and_deleted_with_the_message() {
        let mut c = Cache::open(":memory:").unwrap();
        for i in 0..(MAX_VERSIONS + 10) {
            c.put_tracked("C1", &[edited("10.0", &format!("v{i}"), None)], None).unwrap();
        }
        let v = texts(&c, "10.0");
        assert_eq!(v.len() as i64, MAX_VERSIONS);
        assert_eq!(v.last().unwrap(), &format!("v{}", MAX_VERSIONS + 8), "newest earlier version is kept");
        c.put_tracked("C2", &[edited("10.0", "a", None)], None).unwrap();
        c.put_tracked("C2", &[edited("10.0", "b", None)], None).unwrap();
        assert_eq!(c.versions("C2", "10.0").unwrap().len(), 1, "same ts in another channel is separate");
        c.delete("C1", "10.0").unwrap();
        assert!(texts(&c, "10.0").is_empty(), "deleting a message deletes its history");
        assert_eq!(c.versions("C2", "10.0").unwrap().len(), 1);
    }
}
