//! The whole library as one program. Only what is for readers is open; the copies are there for
//! the loans alone.

use std::process::ExitCode;

use books::{Orders, Shelf};
use clap::Parser;
use library::{Arguments, Failed, WithNotices, program, run, serve};
use loans::Desk;
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[derive(Parser)]
struct Library {
    #[command(flatten)]
    arguments: Arguments,
    #[command(flatten)]
    notices: WithNotices,
}

#[tokio::main]
async fn main() -> ExitCode {
    let all = Library::parse();
    run("library", &all.arguments, |telemetry| {
        start(&all, telemetry)
    })
    .await
}

async fn start(all: &Library, telemetry: Option<Telemetry>) -> Result<(), Failed> {
    let stop = told_to_stop();
    let arguments = &all.arguments;
    let (program, where_to_sign_in) = program("library", arguments, telemetry).await?;
    let shelf = Shelf::new();
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let orders = program.component(Orders::service())?;
    let loans = program.component(Desk::new(&program.nearby(&copies)).loans())?;
    let (to_books, to_loans) = (program.nearby(&books), program.nearby(&loans));
    let notices = all.notices.start(&program, arguments, &to_books, &to_loans);
    let open = program.open(&[books, orders, loans, notices.await?])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
