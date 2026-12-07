//! The window's own errors: a message for the person, never a panic.

use std::fmt;

/// Something the UI could not do (a bad capture size, a window that would not start).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiError {
    message: String,
    control: bool,
}

impl UiError {
    pub fn new(message: impl Into<String>) -> UiError {
        UiError { message: message.into(), control: false }
    }

    /// The control channel could not start (port in use, no token folder).
    pub fn control(message: impl Into<String>) -> UiError {
        UiError { message: message.into(), control: true }
    }

    /// Whether this is a control channel start error rather than a window one.
    pub fn is_control(&self) -> bool {
        self.control
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UiError {}
