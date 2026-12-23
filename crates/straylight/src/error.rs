/// Errori, con messaggi pensati per essere mostrati alle persone.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    User(String),
    #[error("serve la password del proprietario")]
    PasswordNeeded,
    #[error("Tor: {0}")]
    Tor(String),
    #[error("verifica di sicurezza non superata: {0}")]
    Security(&'static str),
    #[error("tempo scaduto: {0}")]
    Timeout(&'static str),
    #[error("collegamento chiuso")]
    Closed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("dati non validi: {0}")]
    Data(#[from] serde_json::Error),
    #[error("canale cifrato: {0}")]
    Noise(#[from] snow::Error),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn user<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::User(msg.into()))
}
