//! The books alone. The copies are open too: the loans live in another program and take them.

use std::process::ExitCode;

use books::Shelf;
use clap::Parser as _;
use library::{Arguments, Failed, ended, program, run};
use unisono::{log, told_to_stop};

#[tokio::main]
async fn main() -> ExitCode {
    log::Log::new(log::Format::Text, log::Level::INFO).start();
    ended("books", start(&Arguments::parse()).await)
}

async fn start(arguments: &Arguments) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("books", arguments).await?;
    let shelf = Shelf::new();
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let open = program.open(&[books, copies])?;
    run(&program, arguments, open.merge(where_to_sign_in), stop).await
}
