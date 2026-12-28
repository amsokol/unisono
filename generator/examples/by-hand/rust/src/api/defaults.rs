// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The defaults of the contract.

use std::collections::BTreeMap;
use axum::Router;
use super::service;

/// The logic behind the service: a type that has every interface of `service`.
pub trait Logic: service::NotesApi + service::ReadersApi + Clone {}

impl<T: service::NotesApi + service::ReadersApi + Clone> Logic for T {}

/// The logic, which gets the defaults of the contract for what a caller left out.
#[derive(Clone, Debug)]
pub struct Defaults<T>(pub(super) T);

/// The routes of openapi-to-rust, which check a request and call the logic.
pub(super) fn service<T: Logic>(logic: &Defaults<T>) -> Router {
    Router::new()
        .merge(service::notes_api_router(logic.clone()))
        .merge(service::readers_api_router(logic.clone()))
}

#[async_trait::async_trait]
impl<T: service::NotesApi> service::NotesApi for Defaults<T> {
    async fn count_notes(
        &self,
        mut by: Option<service::CountNotesBy>,
    ) -> service::CountNotesServerResponse {
        super::call::reached();
        by.get_or_insert(service::CountNotesBy::Day);
        self.0.count_notes(by).await
    }
    async fn change_notes(
        &self,
        mut body: Option<service::ChangeNotesRequest>,
    ) -> service::ChangeNotesServerResponse {
        super::call::reached();
        if body.is_none() {
            body = Some(service::ChangeNotesRequest {
                about: None,
                days: None,
                places: None,
                tree: None,
                way: None,
            });
        }
        body.fill();
        self.0.change_notes(body).await
    }
    async fn add_notes(
        &self,
        mut body: Option<service::AddNotesRequest>,
    ) -> service::AddNotesResponse {
        super::call::reached();
        body.fill();
        self.0.add_notes(body).await
    }
    async fn get_note(&self, id: i64) -> service::GetNoteResponse {
        super::call::reached();
        self.0.get_note(id).await
    }
}

#[async_trait::async_trait]
impl<T: service::ReadersApi> service::ReadersApi for Defaults<T> {
    async fn list_readers(
        &self,
        page_key: Option<String>,
        mut limit: Option<i32>,
        x_trace_id: Option<String>,
        mut lang: Option<String>,
    ) -> service::ListReadersServerResponse {
        super::call::reached();
        limit.get_or_insert(10);
        if lang.is_none() {
            lang = Some("en".to_owned());
        }
        self.0.list_readers(page_key, limit, x_trace_id, lang).await
    }
    async fn forget_readers(&self) -> service::ForgetReadersResponse {
        super::call::reached();
        self.0.forget_readers().await
    }
    async fn delete_all_readers(&self) -> service::DeleteAllReadersResponse {
        super::call::reached();
        self.0.delete_all_readers().await
    }
    async fn delete_reader(&self, id: String) -> service::DeleteReaderResponse {
        super::call::reached();
        self.0.delete_reader(id).await
    }
    async fn put_reader(
        &self,
        id: String,
        mut body: service::Reader,
    ) -> service::PutReaderResponse {
        super::call::reached();
        body.fill();
        self.0.put_reader(id, body).await
    }
    async fn get_card(&self, id: String) -> service::GetCardResponse {
        super::call::reached();
        self.0.get_card(id).await
    }
    async fn replace_card(
        &self,
        id: String,
        mut body: Option<service::ReplaceCardRequest>,
    ) -> service::ReplaceCardServerResponse {
        super::call::reached();
        body.fill();
        self.0.replace_card(id, body).await
    }
    async fn renew_card(
        &self,
        id: String,
        mut body: Option<service::RenewCardRequest>,
    ) -> service::RenewCardServerResponse {
        super::call::reached();
        if body.is_none() {
            body = Some(service::RenewCardRequest {
                months: None,
                reason: None,
            });
        }
        body.fill();
        self.0.renew_card(id, body).await
    }
    async fn read_letter(&self, id: String) -> service::ReadLetterResponse {
        super::call::reached();
        self.0.read_letter(id).await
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

impl Fill for service::Address {
    fn fill(&mut self) {
        self.floor.get_or_insert(Some(1));
        if self.street_name.is_none() {
            self.street_name = Some("Main Street".to_owned());
        }
    }
}

impl Fill for service::Branch {
    fn fill(&mut self) {
        self.leaves.get_or_insert(5);
        self.left.fill();
    }
}

impl Fill for service::ChangeNotesRequest {
    fn fill(&mut self) {
        self.about.fill();
        self.days.get_or_insert(30);
        self.places.fill();
        self.tree.fill();
        self.way.fill();
    }
}

impl Fill for service::ChangeNotesRequestPlaces {
    fn fill(&mut self) {
        self.additional_properties.fill();
    }
}

impl Fill for service::ChangeNotesRequestWay {
    fn fill(&mut self) {
        match self {
            Self::Address(value) => value.fill(),
            Self::String(..) => {}
        }
    }
}

impl Fill for service::Home {
    fn fill(&mut self) {
        self.floor.get_or_insert(Some(1));
        self.rooms.get_or_insert(2.5);
        if self.street_name.is_none() {
            self.street_name = Some("Main Street".to_owned());
        }
    }
}

impl Fill for service::Key {
    fn fill(&mut self) {
        self.copies.get_or_insert(10_000);
    }
}

impl Fill for service::Note {
    fn fill(&mut self) {
        if self.colours.is_none() {
            self.colours = Some(vec!["black".to_owned(), "white".to_owned()]);
        }
        self.from.fill();
        self.is_loud.get_or_insert(false);
        self.links.get_or_insert_default();
        if self.place.is_none() {
            self.place = Some(service::NotePlace {
                line: None,
                page: Some(1),
            });
        }
        self.place.fill();
    }
}

impl Fill for service::NoteFrom {
    fn fill(&mut self) {
        match self {
            Self::NoteFromVariant(value) => value.fill(),
            Self::NoteFromVariant2(..) => {}
        }
    }
}

impl Fill for service::NoteFromVariant {
    fn fill(&mut self) {
        self.row.get_or_insert(1);
    }
}

impl Fill for service::NotePlace {
    fn fill(&mut self) {
        self.line.get_or_insert(-1);
        self.page.get_or_insert(7);
    }
}

impl Fill for service::Person {
    fn fill(&mut self) {
        self.age.get_or_insert(40);
    }
}

impl Fill for service::Reader {
    fn fill(&mut self) {
        self.address.fill();
        self.home.fill();
        self.key.fill();
    }
}

impl Fill for service::RenewCardRequest {
    fn fill(&mut self) {
        self.months.get_or_insert(12);
    }
}

impl Fill for service::ReplaceCardRequest {
    fn fill(&mut self) {
        self.days.get_or_insert(3);
    }
}

impl Fill for service::Topic {
    fn fill(&mut self) {
        match self {
            Self::Person(value) => value.fill(),
            Self::Town(value) => value.fill(),
        }
    }
}

impl Fill for service::Town {
    fn fill(&mut self) {
        self.is_big.get_or_insert(true);
    }
}
