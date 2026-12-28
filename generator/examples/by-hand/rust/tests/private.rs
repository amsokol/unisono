//! The written code as a private part of a program, whose lints look at more than ours do. That
//! it compiles is the test.
#![deny(unreachable_pub)]

use api::OPERATIONS;

#[path = "../src/api/mod.rs"]
mod api;

#[test]
fn the_code_can_be_private() {
    assert!(!OPERATIONS.is_empty());
}
