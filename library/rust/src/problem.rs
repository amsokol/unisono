//! The errors that a method declares in its contract: `(unisono.problem.v1.problems)`.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use buffa::{Message as _, MessageName as _};
use connectrpc::{
    ConnectError, ErrorCode, ErrorDetail, Interceptor, Next, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use connectrpc_types::google::rpc::ErrorInfo;
use tracing::error;

use crate::{Extension, Method, connections::unreached, neighbour};

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/unisono.problem.v1.rs");
}

use generated::__buffa::ext::PROBLEMS;

/// The errors that a method declares. The type for each method is made from its contract, such as
/// `copies_service::TakeCopy`: the method gives its errors by it, and whoever calls it tells them
/// apart.
///
/// An extension writes such a type for errors of its own, without a service. When it refuses a call
/// itself, the error goes out by its name, which no contract lists, because any call can end with it.
/// When the logic gets one from a function of the extension and gives it on, it is an error of the
/// method, and the contract declares the name as any other.
pub trait Problem: Copy + Send + Sync + 'static {
    /// All that the method declares.
    const ALL: &'static [Self];

    /// The service whose contract names them: `library.books.v1.CopiesService`. The errors of an
    /// extension have none.
    const SERVICE: &'static str = "";

    /// The name in the contract, such as `NO_COPY_LEFT`.
    fn name(self) -> &'static str;

    /// Gives the error this name in place of any that it has. Of an error of a neighbour the code and
    /// the words stay, and nothing else.
    #[must_use]
    fn with(self, mut error: ConnectError) -> ConnectError {
        if neighbour::has_made(&error) {
            error = ConnectError::new(error.code, error.message.unwrap_or_default());
        }
        error.details.retain(|detail| !is_name(detail));
        let info = ErrorInfo {
            reason: self.name().to_owned(),
            domain: Self::SERVICE.to_owned(),
            ..ErrorInfo::default()
        };
        error.with_detail(detail(&info))
    }

    /// Which of them the error of a neighbour is. It is none when the neighbour is away, when it has
    /// broken, when the error is one of another service, or when the neighbour is newer than this
    /// program and has learned another name.
    #[must_use]
    fn of(error: &ConnectError) -> Option<Self> {
        let (_, info) = find(error)?;
        let is_it = |one: &Self| Self::SERVICE == info.domain && one.name() == info.reason;
        Self::ALL.iter().copied().find(is_it)
    }
}

/// The name of an error, whoever has given it: for an extension that writes the errors of all methods
/// down. Whoever calls a neighbour asks the type of its method, with [`Problem::of`].
#[must_use]
pub fn name(error: &ConnectError) -> Option<String> {
    find(error).map(|(_, info)| info.reason)
}

/// Over gRPC the type has a prefix.
fn is_name(detail: &ErrorDetail) -> bool {
    detail.type_url.ends_with(ErrorInfo::FULL_NAME)
}

fn detail(info: &ErrorInfo) -> ErrorDetail {
    ErrorDetail {
        // The same in JSON, for a person who looks at the answer.
        debug: serde_json::to_value(info).ok(),
        ..ErrorDetail::from_message(ErrorInfo::FULL_NAME, info)
    }
}

/// The name of the error and whose it is, with its place among the details.
fn find(error: &ConnectError) -> Option<(usize, ErrorInfo)> {
    let mut details = error.details.iter().enumerate();
    details.find_map(|(place, detail)| {
        if !is_name(detail) {
            return None;
        }
        let value = detail.value.as_deref()?.trim_end_matches('=');
        let info = ErrorInfo::decode_from_slice(&STANDARD_NO_PAD.decode(value).ok()?);
        Some((place, info.ok()?))
    })
}

/// What goes out in place of the error, when a neighbour has made it.
pub(crate) fn in_other_words(error: &ConnectError) -> Option<ConnectError> {
    neighbour::has_made(error).then(|| match error.code {
        ErrorCode::Unavailable => {
            ConnectError::unavailable("Something that the method needs does not answer.")
        }
        ErrorCode::DeadlineExceeded => {
            ConnectError::deadline_exceeded("Something that the method needs took too long.")
        }
        _ => ConnectError::internal("Something that the method needs failed."),
    })
}

/// What goes out in place of an error that an extension has given.
pub(crate) fn of_an_extension(error: ConnectError) -> ConnectError {
    let Some(other) = in_other_words(&error) else {
        return error;
    };
    let (code, name) = (error.code.as_str(), name(&error));
    let (at, why) = unreached(&error).unzip();
    error!(
        code,
        name, at, why, "an extension gave on an error of a neighbour"
    );
    other
}

/// An extension around a method. Those that stand outside of it hear what whoever calls does.
pub(crate) struct Around(pub(crate) Arc<dyn Extension>);

#[async_trait]
impl Interceptor for Around {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let answer = self.0.intercept_unary(request, next).await;
        answer.map_err(of_an_extension)
    }
}

/// Lets only those names out that the method declares, and says of which service they are, also when
/// the logic has one from an extension.
///
/// An error of a neighbour that the logic gives on goes out in other words: what it says, its details
/// and its headers, such as where to sign in, are for the program that has called the neighbour.
pub(crate) struct Problems;

impl Extension for Problems {
    fn options(&self) -> &'static [&'static str] {
        &["unisono.problem.v1.problems"]
    }
}

#[async_trait]
impl Interceptor for Problems {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let method = request.ctx.extensions().get::<Arc<Method>>().cloned();
        let answer = next.run(request).await;
        answer.map_err(|error| as_declared(method.as_deref(), error))
    }
}

/// What goes out of the error that the logic of this method has given.
pub(crate) fn as_declared(method: Option<&Method>, mut error: ConnectError) -> ConnectError {
    if let Some(other) = in_other_words(&error) {
        let (code, name) = (error.code.as_str(), name(&error));
        let (at, why) = unreached(&error).unzip();
        error!(
            code,
            name, at, why, "the logic gave on an error of a neighbour"
        );
        return other;
    }
    let Some((place, mut info)) = find(&error) else {
        return error;
    };
    let own = method.filter(|method| {
        ["", method.service()].contains(&&*info.domain)
            && method.option(&PROBLEMS).contains(&info.reason)
    });
    let Some(method) = own else {
        error!(
            name = info.reason,
            of = info.domain,
            "the contract does not declare this problem"
        );
        return ConnectError::internal(
            "The method failed in a way that its contract does not name.",
        );
    };
    method.service().clone_into(&mut info.domain);
    error.details[place] = detail(&info);
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum TakeCopy {
        BookNotFound,
        NoCopyLeft,
    }

    impl Problem for TakeCopy {
        const ALL: &'static [Self] = &[Self::BookNotFound, Self::NoCopyLeft];
        const SERVICE: &'static str = "library.books.v1.CopiesService";

        fn name(self) -> &'static str {
            match self {
                Self::BookNotFound => "BOOK_NOT_FOUND",
                Self::NoCopyLeft => "NO_COPY_LEFT",
            }
        }
    }

    /// An error with this name, of this service.
    fn named(reason: &str, domain: &str) -> ConnectError {
        let info = ErrorInfo {
            reason: reason.to_owned(),
            domain: domain.to_owned(),
            ..ErrorInfo::default()
        };
        ConnectError::not_found("It is gone.").with_detail(detail(&info))
    }

    #[test]
    fn an_error_is_told_by_its_name_and_its_service() {
        for one in TakeCopy::ALL {
            let error = one.with(ConnectError::not_found("It is gone."));
            assert_eq!(TakeCopy::of(&error), Some(*one));
            assert_eq!(name(&error).as_deref(), Some(one.name()));
        }
        for (reason, domain) in [
            ("BOOK_IS_LENT", TakeCopy::SERVICE),
            ("NO_COPY_LEFT", "library.other.v1.OtherService"),
            ("NO_COPY_LEFT", ""),
        ] {
            assert_eq!(
                TakeCopy::of(&named(reason, domain)),
                None,
                "{reason} of {domain:?}"
            );
        }
        assert_eq!(
            TakeCopy::of(&ConnectError::unavailable("Nobody is there.")),
            None
        );
    }

    #[test]
    fn an_error_has_the_last_name_that_it_was_given() {
        let error = named("BOOK_IS_LENT", "library.other.v1.OtherService");
        let error = TakeCopy::NoCopyLeft.with(TakeCopy::BookNotFound.with(error));
        assert_eq!(TakeCopy::of(&error), Some(TakeCopy::NoCopyLeft));
        assert_eq!(error.details.len(), 1);
    }
}
