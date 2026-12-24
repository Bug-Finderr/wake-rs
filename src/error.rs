use std::fmt;

#[derive(Debug)]
pub enum AppError {
    Usage(String),
    Fail(String),
}

impl AppError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }

    pub fn fail(message: impl Into<String>) -> Self {
        Self::Fail(message.into())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Usage(message) | Self::Fail(message)) = self;
        f.write_str(message)
    }
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::Fail(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, AppError>;
