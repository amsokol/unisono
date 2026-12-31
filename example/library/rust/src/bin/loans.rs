//! The loans alone. The books live in another program: `--books http://…`.

use std::process::ExitCode;

use clap::Parser;
use library::{Arguments, Books, Failed, program, run, serve};
use loans::Desk;
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[derive(Parser)]
struct Loans {
    #[command(flatten)]
    arguments: Arguments,
    #[command(flatten)]
    books: Books,
}

#[tokio::main]
async fn main() -> ExitCode {
    let Loans { arguments, books } = Loans::parse();
    let work = |telemetry| start(&arguments, books, telemetry);
    run("loans", &arguments, work).await
}

async fn start(
    arguments: &Arguments,
    books: Books,
    telemetry: Option<Telemetry>,
) -> Result<(), Failed> {
    let stop = told_to_stop();
    let (program, where_to_sign_in) = program("loans", arguments, telemetry).await?;
    let mut neighbour = program.at(books.books)?;
    if books.over_mcp {
        neighbour = neighbour.over_mcp("/mcp")?;
    }
    let loans = program.component(Desk::new(&neighbour).loans())?;
    let open = program.open(&[loans])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
