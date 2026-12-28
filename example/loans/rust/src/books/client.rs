// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The calls of the contract.

use std::{error::Error, fmt};
use unisono::{Client, Neighbour, Request, Unavailable};
use super::service;

pub use super::service::*;

/// The component `books`, wherever it lives.
///
/// The books of the library, and how many copies of each stand on the shelf.
#[derive(Clone, Debug)]
pub struct Books(Neighbour);

impl Client for Books {
    const COMPONENT: &'static str = "books";
    fn new(neighbour: Neighbour) -> Self {
        Self(neighbour)
    }
}

impl Books {
    /// Takes a copy of the book off the shelf. Only the component that lends books does it.
    ///
    /// # Errors
    ///
    /// What the contract says that the caller can do wrong, or that no answer came.
    pub async fn take_copy(&self, id: String) -> Result<service::Book, TakeCopyError> {
        let request = Request::new("TakeCopy", "POST", "/books/{id}/copies/taken");
        let request = request.path("id", &id);
        let answer = self.0.call(request).await?;
        if answer.status == 200 {
            return Ok(answer.read()?);
        }
        match answer.code().as_deref() {
            Some("INVALID_INPUT") => Err(TakeCopyError::InvalidInput(answer.read()?)),
            Some("SIGN_IN_NEEDED") => Err(TakeCopyError::SignInNeeded(answer.read()?)),
            Some("BOOK_NOT_FOUND") => Err(TakeCopyError::BookNotFound(answer.read()?)),
            Some("NO_COPY_LEFT") => Err(TakeCopyError::NoCopyLeft(answer.read()?)),
            _ => Err(answer.unexpected().into()),
        }
    }
}

/// What a call of `TakeCopy` can end with instead of its answer.
#[derive(Clone, Debug)]
pub enum TakeCopyError {
    /// The call breaks a limit of the contract or cannot be read, so nothing was done.
    InvalidInput(service::InvalidInputResponseContent),
    /// No valid token came with the call. Sign in, and repeat it.
    SignInNeeded(service::SignInNeededResponseContent),
    /// The library has no book with this number.
    BookNotFound(service::BookNotFoundResponseContent),
    /// All copies are lent.
    NoCopyLeft(service::NoCopyLeftResponseContent),
    /// No answer came, or none that the caller could do anything about.
    Unavailable(Unavailable),
}

impl fmt::Display for TakeCopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(_) => f.write_str("books refuses TakeCopy: INVALID_INPUT"),
            Self::SignInNeeded(_) => {
                f.write_str("books refuses TakeCopy: SIGN_IN_NEEDED")
            }
            Self::BookNotFound(_) => {
                f.write_str("books refuses TakeCopy: BOOK_NOT_FOUND")
            }
            Self::NoCopyLeft(_) => f.write_str("books refuses TakeCopy: NO_COPY_LEFT"),
            Self::Unavailable(unavailable) => unavailable.fmt(f),
        }
    }
}

impl Error for TakeCopyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unavailable(unavailable) => Some(unavailable),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }
}

impl From<Unavailable> for TakeCopyError {
    fn from(unavailable: Unavailable) -> Self {
        Self::Unavailable(unavailable)
    }
}
