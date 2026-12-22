use std::fmt;

/// A problem for the user. The text says what is wrong and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<fvbe_engine::Error> for Error {
    fn from(e: fvbe_engine::Error) -> Self {
        Self(e.to_string())
    }
}
