use std::path::PathBuf;

/// Everything that can go wrong while checking for, downloading or
/// installing an update.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("couldn't read the appcast: {0}")]
    Feed(String),

    #[error("the appcast's signature didn't verify: {0}")]
    FeedSignature(String),

    #[error("the update's signature didn't verify: {0}")]
    Signature(String),

    #[error("invalid key: {0}")]
    Key(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("the download was {actual} bytes, but the appcast says {expected}")]
    Length { expected: u64, actual: u64 },

    #[error("the update was cancelled")]
    Cancelled,

    #[error("{0}")]
    Unsupported(String),

    #[error("couldn't install the update: {0}")]
    Install(String),

    #[error("{context} ({path}): {source}")]
    Io {
        context: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Error {
    pub(crate) fn io(context: &'static str, path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Error {
        let path = path.into();
        move |source| Error::Io { context, path, source }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
