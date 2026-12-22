//! Talk to services through which the user reaches slc from elsewhere. A
//! service is one module that speaks its interface. What the messages mean is
//! decided by the program that uses it.
mod curl;
pub use curl::local;
pub mod telegram;

/// Why a request had no result.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// `curl` is not on PATH.
    Missing,
    /// No answer, so another try later makes sense.
    Network(String),
    /// The service asks to wait this many seconds.
    Busy(u64),
    /// The service refused, with its status code.
    Refused(u32, String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "curl is not on PATH"),
            Self::Network(why) => write!(f, "no connection: {why}"),
            Self::Busy(seconds) => write!(f, "the service asks to wait {seconds} seconds"),
            Self::Refused(code, why) => write!(f, "refused with {code}: {why}"),
        }
    }
}

impl std::error::Error for Failure {}
