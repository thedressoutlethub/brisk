use crate::{error::Result, types::*};
use rusqlite::{params, Connection};

/// On-disk cache so startup is instant and RAM holds only the visible window.
pub struct Cache(Connection);

impl Cache {
    pub fn open(path: &str) -> Result<Self> {
        let c = Connection::open(path)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS messages(
               channel TEXT NOT NULL, ts TEXT NOT NULL, user TEXT, text TEXT NOT NULL,
               thread_ts TEXT, PRIMARY KEY(channel, ts));
             CREATE TABLE IF NOT EXISTS users(id TEXT PRIMARY KEY, name TEXT, real_name TEXT);",
        )?;
        Ok(Self(c))
    }

    pub fn put_messages(&mut self, channel: &str, msgs: &[Message]) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO messages(channel,ts,user,text,thread_ts) VALUES(?,?,?,?,?)",
            )?;
            for m in msgs {
                st.execute(params![channel, m.ts, m.user, m.text, m.thread_ts])?;
            }
        }
        Ok(tx.commit()?)
    }

    /// Newest-first page, keyset-paginated by ts (no OFFSET scans).
    pub fn page(&self, channel: &str, before: Option<&str>, limit: u32) -> Result<Vec<Message>> {
        let mut st = self.0.prepare_cached(
            "SELECT ts,user,text,thread_ts FROM messages
             WHERE channel=?1 AND ts < COALESCE(?2,'z') ORDER BY ts DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![channel, before, limit], |r| {
            Ok(Message { ts: r.get(0)?, user: r.get(1)?, text: r.get(2)?, thread_ts: r.get(3)?, reply_count: None })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_paging() {
        let mut c = Cache::open(":memory:").unwrap();
        let msgs: Vec<Message> = (1..=5)
            .map(|i| Message { ts: format!("{i}.0"), user: Some("U1".into()), text: format!("m{i}"), thread_ts: None, reply_count: None })
            .collect();
        c.put_messages("C1", &msgs).unwrap();
        let p = c.page("C1", None, 2).unwrap();
        assert_eq!(p.iter().map(|m| m.ts.as_str()).collect::<Vec<_>>(), ["5.0", "4.0"]);
        assert_eq!(c.page("C1", Some("4.0"), 10).unwrap().len(), 3);
    }
}
