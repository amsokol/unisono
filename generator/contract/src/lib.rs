//! What the programs of the generator have in common, so that they read a file,
//! refuse one and describe a tool in the same way.

mod document;
mod files;
mod json;
mod marks;
mod name;
mod operations;
mod problem;
mod report;
mod tools;
mod walk;

pub use document::{Document, below, key, write};
pub use files::{read, tell};
pub use json::object;
pub use marks::{Action, Actions, Called, Mark, Marks, mark_name};
pub use name::snake;
pub use operations::{Body, Operation, Parameter, Requirement, json_schema, operations};
pub use problem::{Problem, Refusal};
pub use report::Report;
pub use tools::{Header, Tool};
pub use walk::{Kind, is_mark, parts};

/// A text to read, and the name by which messages speak of it.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    /// The path of the file as the user gave it.
    pub name: &'a str,
    /// The whole text.
    pub text: &'a str,
}
