use crate::error::Result;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use tokio_tungstenite::{connect_async, tungstenite::Message as Ws};

/// Runs one Socket Mode connection, acking every envelope and forwarding
/// the inner event payload. Returns on disconnect/refresh; caller reconnects.
pub async fn run(url: &str, tx: UnboundedSender<Value>) -> Result<()> {
    let (mut ws, _) = connect_async(url).await?;
    while let Some(frame) = ws.next().await {
        match frame? {
            Ws::Text(t) => {
                let v: Value = serde_json::from_str(&t)?;
                if let Some(id) = v["envelope_id"].as_str() {
                    ws.send(Ws::Text(json!({"envelope_id":id}).to_string())).await?;
                }
                match v["type"].as_str() {
                    // Slack sends "hello" once the connection is established; surface it so the UI can show "live"
                    Some("hello") => {
                        let _ = tx.send(json!({"type": "brisk_hello"}));
                    }
                    Some("disconnect") => return Ok(()),
                    Some("events_api") => {
                        if tx.send(v["payload"]["event"].clone()).is_err() {
                            return Ok(());
                        }
                    }
                    _ => {}
                }
            }
            Ws::Ping(p) => ws.send(Ws::Pong(p)).await?,
            Ws::Close(_) => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}
