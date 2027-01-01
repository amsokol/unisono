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
use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest, ServiceResult};
use jiff::{SignedDuration, Timestamp};
use loans_api::{
    LendBookRequest, LendBookResponse, ListLoansRequest, ListLoansResponse, ListNewLoansRequest,
    ListNewLoansResponse, Loan, LoansService, LoansServiceExt, NewLoan, ReturnBookRequest,
    ReturnBookResponse,
    loans_service::{LendBook, ReturnBook},
};
use unisono::{Neighbour, problem::Problem as _};
use unisono_auth::Caller;

/// For how many days a book is lent when whoever calls does not say it. The contract tells of it.
const USUALLY: i32 = 14;

/// How many new loans are told at once when whoever calls does not say it. The contract tells of it.
const USUALLY_TOLD: i32 = 100;

/// The desk where books are lent.
pub struct Desk {
    copies: CopiesServiceClient<Neighbour>,
    /// When the program has started. All stands in memory, so the numbers begin anew then, and this tells
    /// the marks and the events of now from those that somebody has from before.
    begun: i64,
    book: Mutex<Book>,
}

#[derive(Default)]
struct Book {
    /// Each with the one who has the book.
    loans: Vec<(String, Loan)>,
    /// Every loan that has begun, in that order. The mark after one is its place here, and 0 stands before
    /// all.
    all: Vec<NewLoan>,
}

impl Desk {
    /// A desk without loans, with the way to the books.
    #[must_use]
    pub fn new(books: &Neighbour) -> Arc<Self> {
        Arc::new(Self {
            copies: books.client(CopiesServiceClient::new),
            begun: Timestamp::now().as_millisecond(),
            book: Mutex::default(),
        })
    }

    /// The service for readers.
    pub fn loans(self: &Arc<Self>) -> Router {
        LoansServiceExt::register(Arc::clone(self), Router::new())
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The place that a mark names, when it is one of now.
    fn place(&self, mark: &str) -> Option<usize> {
        let (begun, place) = mark.split_once('-')?;
        let is_of_now = begun.parse() == Ok(self.begun);
        place.parse().ok().filter(|_| is_of_now)
    }
}

fn timestamp(at: Timestamp) -> protobuf::Timestamp {
    protobuf::Timestamp {
        seconds: at.as_second(),
        ..protobuf::Timestamp::default()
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
        let Book { loans, all } = &mut *self.book();
        loans.push((reader.id.clone(), loan.clone()));
        all.push(NewLoan {
            event_id: Some(format!("loan-{}-{}", self.begun, all.len() + 1)),
            happened_at: timestamp(Timestamp::now()).into(),
            reader: Some(reader.id.clone()),
            loan: loan.clone().into(),
            ..NewLoan::default()
        });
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
            let loans = &mut self.book().loans;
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
            self.book().loans.push(ended);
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
        let book = self.book();
        let mine = book.loans.iter().filter(|(holder, _)| *holder == reader.id);
        Response::ok(ListLoansResponse {
            loans: mine.map(|(_, loan)| loan.clone()).collect(),
            ..ListLoansResponse::default()
        })
    }

    async fn list_new_loans(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListNewLoansRequest>,
    ) -> ServiceResult<ListNewLoansResponse> {
        let all = &self.book().all;
        let (mut mark, mut events) = (all.len(), Vec::new());
        if let Some(after) = request.after {
            let after = self.place(after).filter(|after| *after <= mark);
            let after = after.ok_or_else(|| {
                ConnectError::out_of_range("Nobody knows any more what came after this mark.")
            })?;
            let limit = usize::try_from(request.limit.unwrap_or(USUALLY_TOLD)).unwrap_or_default();
            mark = mark.min(after + limit);
            events = all[after..mark].to_vec();
        }
        Response::ok(ListNewLoansResponse {
            events,
            mark: Some(format!("{}-{mark}", self.begun)),
            ..ListNewLoansResponse::default()
        })
    }
}
