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

/// The same for neighbours, with a route to every operation.
pub(super) fn service_to_neighbours<T: Logic>(logic: &Defaults<T>) -> Router {
    Router::new().merge(service::server_api_router_to_neighbours(logic.clone()))
}

#[async_trait::async_trait]
impl<T: service::ServerApi> service::ServerApi for Defaults<T> {
    async fn list_loans(&self) -> service::ListLoansResponse {
        super::call::reached();
        self.0.list_loans().await
    }
    async fn lend_book(
        &self,
        mut body: service::LendBookRequestContent,
    ) -> service::LendBookResponse {
        super::call::reached();
        body.fill();
        self.0.lend_book(body).await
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

impl Fill for service::LendBookRequestContent {
    fn fill(&mut self) {
        self.days.get_or_insert(14);
    }
}
