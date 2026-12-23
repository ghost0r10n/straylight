/// Errors, with messages meant to be shown to people.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    User(String),
    #[error("the owner password is needed")]
    PasswordNeeded,
    #[error("Tor: {0}")]
    Tor(String),
    #[error("security check failed: {0}")]
    Security(&'static str),
    #[error("timed out: {0}")]
    Timeout(&'static str),
    #[error("connection closed")]
    Closed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid data: {0}")]
    Data(#[from] serde_json::Error),
    #[error("encrypted channel: {0}")]
    Noise(#[from] snow::Error),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn user<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::User(msg.into()))
}
