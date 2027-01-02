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

use books_api::{
    CopiesServiceClient, ReturnCopyRequest, TakeCopyRequest, copies_service::TakeCopy,
};
use buffa_types::google::protobuf;
use connectrpc::{
    ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult, ServiceStream,
};
use futures_util::StreamExt as _;
use jiff::{SignedDuration, Timestamp};
use loans_api::{
    LendBookRequest, LendBookResponse, ListLoansRequest, ListLoansResponse, Loan, LoanNewsService,
    LoanNewsServiceExt, LoansService, LoansServiceExt, NewLoan, ReturnBookRequest,
    ReturnBookResponse, WatchLoansRequest, WatchLoansResponse,
    loans_service::{LendBook, ReturnBook},
};
use unisono::{Neighbour, Publisher, problem::Problem as _};
use unisono_auth::Caller;

/// For how many days a book is lent when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 14;

/// The desk where books are lent.
pub struct Desk {
    copies: CopiesServiceClient<Neighbour>,
    lent: Publisher<NewLoan>,
    /// Each with the one who has the book.
    loans: Mutex<Vec<(String, Loan)>>,
}

impl Desk {
    /// A desk without loans, with the way to the books. It publishes each loan that begins.
    #[must_use]
    pub fn new(books: &Neighbour, lent: Publisher<NewLoan>) -> Arc<Self> {
        Arc::new(Self {
            copies: books.client(CopiesServiceClient::new),
            lent,
            loans: Mutex::default(),
        })
    }

    /// The service for readers.
    pub fn loans(self: &Arc<Self>) -> Router {
        LoansServiceExt::register(Arc::clone(self), Router::new())
    }

    /// The service for the other components. It says what people read, so the program opens it to nobody.
    pub fn news(self: &Arc<Self>) -> Router {
        LoanNewsServiceExt::register(Arc::clone(self), Router::new())
    }

    fn all(&self) -> MutexGuard<'_, Vec<(String, Loan)>> {
        self.loans.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn timestamp(at: Timestamp) -> protobuf::Timestamp {
    protobuf::Timestamp {
        seconds: at.as_second(),
        ..protobuf::Timestamp::default()
    }
}

impl LoanNewsService for Desk {
    async fn watch_loans(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchLoansRequest>,
    ) -> ServiceResult<ServiceStream<WatchLoansResponse>> {
        Response::stream_ok(self.lent.all().map(|lent| {
            Ok(WatchLoansResponse {
                lent: lent.into(),
                ..WatchLoansResponse::default()
            })
        }))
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
            due: timestamp(due).into(),
            ..Loan::default()
        };
        self.all().push((reader.id.clone(), loan.clone()));
        let lent = NewLoan {
            reader: Some(reader.id.clone()),
            loan: loan.clone().into(),
            ..NewLoan::default()
        };
        self.lent.publish(lent);
        Response::ok(LendBookResponse {
            loan: loan.into(),
            ..LendBookResponse::default()
        })
    }

    async fn return_book(
        &self,
        call: RequestContext,
        request: ServiceRequest<'_, ReturnBookRequest>,
    ) -> ServiceResult<ReturnBookResponse> {
        let reader = Caller::of(&call)?;
        let ended = {
            let loans = &mut *self.all();
            let is_it = |(holder, loan): &(String, Loan)| {
                *holder == reader.id && loan.book_id.as_deref() == request.book_id
            };
            let at = loans.iter().position(is_it);
            let at = at.ok_or_else(|| {
                let text = "Whoever calls does not have this book.";
                ReturnBook::LOAN_NOT_FOUND.with(ConnectError::not_found(text))
            })?;
            loans.remove(at)
        };
        let brought = ReturnCopyRequest::default().with_id(request.book_id.unwrap_or_default());
        if let Err(error) = self.copies.return_copy(brought).await {
            // Nobody knows then whether the copy is back. The reader can try again, and at worst it is
            // counted twice.
            self.all().push(ended);
            return Err(error);
        }
        Response::ok(ReturnBookResponse::default())
    }

    async fn list_loans(
        &self,
        call: RequestContext,
        _: ServiceRequest<'_, ListLoansRequest>,
    ) -> ServiceResult<ListLoansResponse> {
        let reader = Caller::of(&call)?;
        let all = self.all();
        let mine = all.iter().filter(|(holder, _)| *holder == reader.id);
        Response::ok(ListLoansResponse {
            loans: mine.map(|(_, loan)| loan.clone()).collect(),
            ..ListLoansResponse::default()
        })
    }
}
