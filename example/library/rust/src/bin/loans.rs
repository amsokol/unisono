//! The loans alone. The books live in another program: `--books http://…`.

use std::process::ExitCode;

use clap::Parser;
use http::Uri;
use library::{Arguments, Failed, Way, program, run, serve};
use loans::Desk;
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[derive(Parser)]
struct Loans {
    #[command(flatten)]
    arguments: Arguments,
    /// The program with the books, such as `http://127.0.0.1:9001`.
    #[arg(long)]
    books: Uri,
    #[command(flatten)]
    way: Way,
}

#[tokio::main]
async fn main() -> ExitCode {
    let all = Loans::parse();
    run("loans", &all.arguments, |telemetry| start(&all, telemetry)).await
}

async fn start(all: &Loans, telemetry: Option<Telemetry>) -> Result<(), Failed> {
    let arguments = &all.arguments;
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("loans", arguments, telemetry).await?;
    let books = all.way.to(&program, &all.books)?;
    let loans = program.component(Desk::new(&books).loans())?;
    let open = program.open(&[loans])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
