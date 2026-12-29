//! The logic of the loans. It calls the books and does not know where they are.

#![expect(
    refining_impl_trait,
    reason = "the interface allows an answer that borrows, and this logic gives one of its own"
)]
#![expect(
    clippy::unused_async_trait_impl,
    reason = "the interface lets the logic wait, and here is nothing to wait for"
)]

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use books_api::{CopiesServiceClient, TakeCopyRequest, copies_service::TakeCopy};
use buffa_types::google::protobuf;
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use jiff::{SignedDuration, Timestamp};
use loans_api::{
    LendBookRequest, LendBookResponse, ListLoansRequest, ListLoansResponse, Loan, LoansService,
    LoansServiceExt, loans_service::LendBook,
};
use unisono::{Neighbour, problem::Problem as _};
use unisono_sign_in::Caller;

/// For how many days a book is lent when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 14;

/// The desk where books are lent.
pub struct Desk {
    copies: CopiesServiceClient<Neighbour>,
    /// Each with the one who has the book.
    loans: Mutex<Vec<(String, Loan)>>,
}

impl Desk {
    /// A desk without loans, with the way to the books.
    #[must_use]
    pub fn new(books: &Neighbour) -> Arc<Self> {
        Arc::new(Self {
            copies: books.client(CopiesServiceClient::new),
            loans: Mutex::default(),
        })
    }

    /// The service for readers.
    pub fn loans(self: &Arc<Self>) -> Router {
        LoansServiceExt::register(Arc::clone(self), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Vec<(String, Loan)>> {
        self.loans.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LoansService for Desk {
    async fn lend_book(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, LendBookRequest>,
    ) -> ServiceResult<LendBookResponse> {
        let reader = Caller::of(&call)?;
        let days = request.days.unwrap_or(USUALLY);
        let wanted = TakeCopyRequest::default().with_id(request.book_id.unwrap_or_default());
        let taken = self.copies.take_copy(wanted).await.map_err(|error| {
            // Without `_`, so that the compiler tells of one more when the books learn it.
            match TakeCopy::of(&error) {
                Some(TakeCopy::BOOK_NOT_FOUND | TakeCopy::NO_COPY_LEFT) => {
                    let text = "The library does not have this book now.";
                    LendBook::BOOK_NOT_THERE.with(ConnectError::failed_precondition(text))
                }
                None => error,
            }
        })?;
        let book = taken.into_owned().book.into_option().unwrap_or_default();
        let due = Timestamp::now() + SignedDuration::from_hours(24 * i64::from(days));
        let loan = Loan {
            book_id: book.id,
            title: book.title,
            due: protobuf::Timestamp {
                seconds: due.as_second(),
                ..protobuf::Timestamp::default()
            }
            .into(),
            ..Loan::default()
        };
        self.all().push((reader.id.clone(), loan.clone()));
        Response::ok(LendBookResponse {
            loan: loan.into(),
            ..LendBookResponse::default()
        })
    }

    async fn list_loans(
        &self,
        call: RequestContext,
        _: ServiceRequest<'_, ListLoansRequest>,
    ) -> ServiceResult<ListLoansResponse> {
        let reader = Caller::of(&call)?;
        let loans = self.all();
        let mine = loans.iter().filter(|(holder, _)| *holder == reader.id);
        Response::ok(ListLoansResponse {
            loans: mine.map(|(_, loan)| loan.clone()).collect(),
            ..ListLoansResponse::default()
        })
    }
}
