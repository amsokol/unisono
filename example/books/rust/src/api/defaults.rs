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
    async fn find_books(&self, title: Option<String>) -> service::FindBooksResponse {
        super::call::reached();
        self.0.find_books(title).await
    }
    async fn get_book(&self, id: String) -> service::GetBookResponse {
        super::call::reached();
        self.0.get_book(id).await
    }
    async fn take_copy(&self, id: String) -> service::TakeCopyResponse {
        super::call::reached();
        self.0.take_copy(id).await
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
