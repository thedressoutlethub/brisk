use crate::{error::Result, types::*};
use rusqlite::{params, Connection, OptionalExtension};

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
               PRIMARY KEY(channel, ts));",
        )?;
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
        let j: Option<String> = self
            .0
            .query_row("SELECT json FROM messages_v2 WHERE channel=?1 AND ts=?2", params![channel, ts], |r| r.get(0))
            .optional()?;
        Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub fn delete(&mut self, channel: &str, ts: &str) -> Result<()> {
        self.0.execute("DELETE FROM messages_v2 WHERE channel=?1 AND ts=?2", params![channel, ts])?;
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
}
