// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What is printed of the types that hold a secret.

use std::fmt;
use super::service;

/// Stands for a secret.
struct Hidden;

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

const fn hidden<T>(_: &T) -> Hidden {
    Hidden
}

impl fmt::Debug for service::BorrowBookRequestContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BorrowBookRequestContent")
            .field("card", &hidden(&self.card))
            .field("pin", &hidden(&self.pin))
            .field("reminder", &self.reminder)
            .finish()
    }
}
