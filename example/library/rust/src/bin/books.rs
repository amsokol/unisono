//! The books alone. The copies are open too: the loans live in another program and take them.

use std::process::ExitCode;

use books::{Orders, Shelf};
use clap::Parser as _;
use library::{Arguments, Failed, program, run, serve};
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[tokio::main]
async fn main() -> ExitCode {
    let arguments = Arguments::parse();
    run("books", &arguments, |telemetry| {
        start(&arguments, telemetry)
    })
    .await
}

async fn start(arguments: &Arguments, telemetry: Option<Telemetry>) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("books", arguments, telemetry).await?;
    let shelf = Shelf::new(program.publisher()?);
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let orders = program.component(Orders::service())?;
    let open = program.open(&[books, copies, orders])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
