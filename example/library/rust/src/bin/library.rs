//! The whole library as one program. Only what is for readers is open; the copies are there for
//! the loans alone.

use std::process::ExitCode;

use books::Shelf;
use clap::Parser as _;
use library::{Arguments, Failed, ended, program, run};
use loans::Desk;
use unisono::{log, told_to_stop};

#[tokio::main]
async fn main() -> ExitCode {
    log::Log::new(log::Format::Text, log::Level::INFO).start();
    ended("library", start(&Arguments::parse()).await)
}

async fn start(arguments: &Arguments) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("library", arguments).await?;
    let shelf = Shelf::new();
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let loans = program.component(Desk::new(&program.nearby(&copies)).loans())?;
    let open = program.open(&[books, loans])?;
    run(&program, arguments, open.merge(where_to_sign_in), stop).await
}
