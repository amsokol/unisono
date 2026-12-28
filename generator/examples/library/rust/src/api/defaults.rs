// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The defaults of the contract.

use std::collections::BTreeMap;
use axum::Router;
use super::service;

/// The logic behind the service: a type that has every interface of `service`.
pub trait Logic: service::ServerApi + Clone {}

impl<T: service::ServerApi + Clone> Logic for T {}

/// The logic, which gets the defaults of the contract for what a caller left out.
#[derive(Clone, Debug)]
pub struct Defaults<T>(pub(super) T);

/// The routes of openapi-to-rust, which check a request and call the logic.
pub(super) fn service<T: Logic>(logic: &Defaults<T>) -> Router {
    Router::new().merge(service::server_api_router(logic.clone()))
}

#[async_trait::async_trait]
impl<T: service::ServerApi> service::ServerApi for Defaults<T> {
    async fn list_books(
        &self,
        author: Option<String>,
        genre: Option<service::Genre>,
        mut available: Option<bool>,
        mut order: Option<service::Order>,
        mut limit: Option<i32>,
    ) -> service::ListBooksResponse {
        super::call::reached();
        available.get_or_insert(false);
        order.get_or_insert(service::Order::Title);
        limit.get_or_insert(20);
        self.0.list_books(author, genre, available, order, limit).await
    }
    async fn get_book(&self, isbn: String) -> service::GetBookResponse {
        super::call::reached();
        self.0.get_book(isbn).await
    }
    async fn borrow_book(
        &self,
        isbn: String,
        mut body: service::BorrowBookRequestContent,
    ) -> service::BorrowBookResponse {
        super::call::reached();
        body.fill();
        self.0.borrow_book(isbn, body).await
    }
    async fn return_book(&self, loan: String) -> service::ReturnBookResponse {
        super::call::reached();
        self.0.return_book(loan).await
    }
    async fn remind_readers(
        &self,
        body: service::RemindReadersRequestContent,
    ) -> service::RemindReadersResponse {
        super::call::reached();
        self.0.remind_readers(body).await
    }
    async fn suggest_books(
        &self,
        mut body: service::SuggestBooksRequestContent,
    ) -> service::SuggestBooksResponse {
        super::call::reached();
        body.fill();
        self.0.suggest_books(body).await
    }
}

/// Puts in the defaults of the contract where nothing was said.
trait Fill {
    fn fill(&mut self);
}

impl<T: Fill> Fill for Option<T> {
    fn fill(&mut self) {
        self.iter_mut().for_each(Fill::fill);
    }
}

impl<T: Fill> Fill for Vec<T> {
    fn fill(&mut self) {
        self.iter_mut().for_each(Fill::fill);
    }
}

impl<T: Fill> Fill for BTreeMap<String, T> {
    fn fill(&mut self) {
        self.values_mut().for_each(Fill::fill);
    }
}

impl<T: Fill> Fill for Box<T> {
    fn fill(&mut self) {
        self.as_mut().fill();
    }
}

impl Fill for service::BorrowBookRequestContent {
    fn fill(&mut self) {
        self.reminder.fill();
    }
}

impl Fill for service::Reminder {
    fn fill(&mut self) {
        self.channel.get_or_insert(service::Channel::Letter);
        self.days.get_or_insert(3);
    }
}

impl Fill for service::SuggestBooksRequestContent {
    fn fill(&mut self) {
        self.limit.get_or_insert(5);
    }
}
