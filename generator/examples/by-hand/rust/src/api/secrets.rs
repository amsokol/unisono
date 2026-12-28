// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What is printed of the types that hold a secret.

use std::fmt;
use super::service;

/// Stands for a secret.
struct Hidden;

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

const fn hidden<T>(_: &T) -> Hidden {
    Hidden
}

impl fmt::Debug for service::Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Card")
            .field("months", &self.months)
            .field("number", &self.number)
            .field("pin", &hidden(&self.pin))
            .finish()
    }
}

impl fmt::Debug for service::ChangeNotesRequestWay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Debug for service::Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Home")
            .field("door_code", &hidden(&self.door_code))
            .field("floor", &self.floor)
            .field("rooms", &self.rooms)
            .field("street_name", &self.street_name)
            .finish()
    }
}

impl fmt::Debug for service::Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Debug for service::Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Person")
            .field("age", &self.age)
            .field("kind", &self.kind)
            .field("secret_name", &hidden(&self.secret_name))
            .finish()
    }
}

impl fmt::Debug for service::Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("address", &self.address)
            .field("answers", &self.answers)
            .field("born", &self.born)
            .field("home", &self.home)
            .field("id", &self.id)
            .field("key", &hidden(&self.key))
            .field("kind", &self.kind)
            .field("old_pins", &hidden(&self.old_pins))
            .field("pin", &hidden(&self.pin))
            .field("type", &self.r#type)
            .finish()
    }
}

impl fmt::Debug for service::ReaderAnswers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderAnswers")
            .field("additional_properties", &hidden(&self.additional_properties))
            .finish()
    }
}

impl fmt::Debug for service::ListReadersQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListReadersQuery")
            .field("page_key", &hidden(&self.page_key))
            .field("limit", &self.limit)
            .finish()
    }
}

impl fmt::Debug for service::ListReadersServerResponseOkHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListReadersServerResponseOkHeaders")
            .field("x_next_key", &hidden(&self.x_next_key))
            .field("x_total", &self.x_total)
            .finish()
    }
}
