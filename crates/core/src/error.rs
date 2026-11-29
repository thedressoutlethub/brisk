#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("slack api error: {0}")]
    Slack(String),
    #[error("rate limited, retry after {0}s")]
    RateLimited(u64),
    #[error("websocket: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("sqlite: {0}")]
    Db(#[from] rusqlite::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
