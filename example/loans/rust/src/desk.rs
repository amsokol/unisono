//! The logic of the loans. It calls the books and knows neither where they are nor how the call
//! gets there. The loans stand in memory: how a component keeps its data is its own affair.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jiff::{SignedDuration, Timestamp};
use unisono::answer;
use unisono_sign_in::Caller;

use crate::{
    api::service::{
        BookNotThereResponseContent, BookNotThereResponseContentCode, LendBookRequestContent,
        LendBookResponse, ListLoansResponse, ListLoansResponseContent, Loan, ServerApi,
    },
    books::{Books, TakeCopyError},
};

/// The desk where books are lent. A copy of it is the same desk.
#[derive(Clone)]
pub(crate) struct Desk {
    books: Books,
    /// Each with the one who has the book.
    loans: Arc<Mutex<Vec<(String, Loan)>>>,
}

impl Desk {
    pub(crate) fn new(books: Books) -> Self {
        Self {
            books,
            loans: Arc::default(),
        }
    }

    fn loans(&self) -> MutexGuard<'_, Vec<(String, Loan)>> {
        self.loans.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait::async_trait]
impl ServerApi for Desk {
    async fn lend_book(&self, wanted: LendBookRequestContent) -> LendBookResponse {
        answer(async {
            let reader = Caller::signed_in()?.id;
            let book = match self.books.take_copy(wanted.book_id).await {
                Err(TakeCopyError::BookNotFound(_) | TakeCopyError::NoCopyLeft(_)) => {
                    return Ok(LendBookResponse::Conflict(BookNotThereResponseContent {
                        code: BookNotThereResponseContentCode::default(),
                        detail: "The library does not have this book now.".to_owned(),
                    }));
                }
                taken => taken?,
            };
            let days = wanted.days.unwrap_or_default();
            let loan = Loan {
                book_id: book.id,
                title: book.title,
                due: Timestamp::now()
                    .checked_add(SignedDuration::from_hours(24 * i64::from(days)))?,
            };
            self.loans().push((reader, loan.clone()));
            Ok(LendBookResponse::Created(loan))
        })
        .await
    }

    async fn list_loans(&self) -> ListLoansResponse {
        answer(async {
            let reader = Caller::signed_in()?.id;
            let loans = self.loans();
            let mine = loans.iter().filter(|(holder, _)| *holder == reader);
            Ok(ListLoansResponse::Ok(ListLoansResponseContent {
                loans: mine.map(|(_, loan)| loan.clone()).collect(),
            }))
        })
        .await
    }
}
