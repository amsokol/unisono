//! The whole library as one program. Only what is for readers is open; the copies are there for
//! the loans alone. The letters have subscribed to the books and to the loans.

use std::{process::ExitCode, sync::Arc, time::Duration};

use books::{Orders, Shelf};
use books_api::ReturnedBook;
use clap::Parser;
use letters::Letters;
use library::{Arguments, Failed, program, run, serve};
use loans::Desk;
use loans_api::NewLoan;
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[derive(Parser)]
struct Library {
    #[command(flatten)]
    arguments: Arguments,
    /// How many milliseconds the post takes for a letter. The letters of the example never leave it.
    #[arg(long, default_value_t)]
    post_takes: u64,
}

#[tokio::main]
async fn main() -> ExitCode {
    let Library {
        arguments,
        post_takes,
    } = Library::parse();
    let post_takes = Duration::from_millis(post_takes);
    let work = |telemetry| start(&arguments, post_takes, telemetry);
    run("library", &arguments, work).await
}

async fn start(
    arguments: &Arguments,
    post_takes: Duration,
    telemetry: Option<Telemetry>,
) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("library", arguments, telemetry).await?;
    let shelf = Shelf::new(program.publisher()?);
    let books = program.component(shelf.books())?;
    let copies = program.component(shelf.copies())?;
    let orders = program.component(Orders::service())?;
    let desk = Desk::new(&program.nearby(&copies), program.publisher()?);
    let loans = program.component(desk.loans())?;
    let (to_books, to_loans) = (program.nearby(&books), program.nearby(&loans));
    let letters = Letters::new(&to_books, post_takes);
    let post = program.component(letters.letters())?;
    program.subscribe::<ReturnedBook>(&to_books, Arc::clone(&letters))?;
    program.subscribe::<NewLoan>(&to_loans, letters)?;
    let open = program.open(&[books, orders, loans, post])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
