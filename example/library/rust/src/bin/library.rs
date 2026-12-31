//! The whole library as one program. Only what is for readers is open; the copies are there for
//! the loans alone.

use std::process::ExitCode;

use books::{Orders, Shelf};
use clap::Parser as _;
use library::{Arguments, Failed, program, run, serve};
use loans::Desk;
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[tokio::main]
async fn main() -> ExitCode {
    let arguments = Arguments::parse();
    run("library", &arguments, |telemetry| {
        start(&arguments, telemetry)
    })
    .await
}

async fn start(arguments: &Arguments, telemetry: Option<Telemetry>) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("library", arguments, telemetry).await?;
    let shelf = Shelf::new();
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let orders = program.component(Orders::service())?;
    let loans = program.component(Desk::new(&program.nearby(&copies)).loans())?;
    let open = program.open(&[books, orders, loans])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
