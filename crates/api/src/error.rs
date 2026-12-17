//! What can go wrong talking to Supermachine, in words a user can act on.

/// An API failure. The `Display` text is shown to users as it is.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ApiError {
    #[error("No API key is set. Add one in Settings → Accounts.")]
    NoKey,
    #[error("Supermachine rejected the API key. Check it in Settings → Accounts.")]
    Unauthorized,
    #[error("This account has no API access: {0}")]
    Forbidden(String),
    #[error("Not found: {0}")]
    NotFound(String),
    /// `VALIDATION_ERROR` and `INVALID_RESOLUTION`; the latter lists the sizes the model offers.
    #[error("{message}")]
    Invalid { message: String, available_resolutions: Vec<String> },
    #[error("{0}")]
    InsufficientCredits(String),
    #[error("Too many requests; Supermachine asks to wait {retry_after_secs} s.")]
    RateLimited { retry_after_secs: u64 },
    #[error("Supermachine had a problem (HTTP {status}): {message}")]
    Server { status: u16, message: String },
    #[error("Couldn't reach Supermachine: {0}")]
    Network(String),
    /// The request went out, but no answer came (a timeout or a broken connection while
    /// waiting). Supermachine may have received it, and may have charged it.
    #[error("Supermachine did not answer: {0}")]
    NoAnswer(String),
    #[error("Supermachine sent an answer this app does not understand: {0}")]
    Decode(String),
    #[error("The file is larger than allowed ({0} bytes).")]
    TooLarge(u64),
    #[error("Cancelled.")]
    Cancelled,
}

impl ApiError {
    /// Whether sending a charged request (a generation POST) again later may succeed without
    /// paying twice: rate limits and network trouble. A server error (5xx) is not: the request
    /// may have been accepted and charged before the server failed.
    pub fn is_retryable(&self) -> bool {
        matches!(self, ApiError::RateLimited { .. } | ApiError::Network(_))
    }

    /// Whether Supermachine itself is in trouble or out of reach, rather than refusing this one
    /// request: the same call is likely to work later.
    pub fn is_outage(&self) -> bool {
        matches!(self, ApiError::Server { .. } | ApiError::Network(_) | ApiError::NoAnswer(_))
    }

    /// The API's error code, or a local one: for scripts and the MCP server.
    pub fn code(&self) -> &'static str {
        match self {
            ApiError::NoKey => "NO_KEY",
            ApiError::Unauthorized => "UNAUTHORIZED",
            ApiError::Forbidden(_) => "FORBIDDEN",
            ApiError::NotFound(_) => "NOT_FOUND",
            ApiError::Invalid { available_resolutions, .. } if !available_resolutions.is_empty() => "INVALID_RESOLUTION",
            ApiError::Invalid { .. } => "VALIDATION_ERROR",
            ApiError::InsufficientCredits(_) => "INSUFFICIENT_CREDITS",
            ApiError::RateLimited { .. } => "RATE_LIMITED",
            ApiError::Server { .. } => "INTERNAL_ERROR",
            ApiError::Network(_) => "NETWORK",
            ApiError::NoAnswer(_) => "NO_ANSWER",
            ApiError::Decode(_) => "DECODE",
            ApiError::TooLarge(_) => "TOO_LARGE",
            ApiError::Cancelled => "CANCELLED",
        }
    }
}
