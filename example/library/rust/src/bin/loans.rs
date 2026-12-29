//! The loans alone. The books live in another program: `--books http://…`.

use std::process::ExitCode;

use clap::Parser;
use library::{Arguments, Books, Failed, ended, program, run};
use loans::Desk;
use unisono::log;

#[derive(Parser)]
struct Loans {
    #[command(flatten)]
    arguments: Arguments,
    #[command(flatten)]
    books: Books,
}

#[tokio::main]
async fn main() -> ExitCode {
    log::start(log::Format::Text, log::Level::INFO);
    ended("loans", start(Loans::parse()).await)
}

async fn start(Loans { arguments, books }: Loans) -> Result<(), Failed> {
    let (program, where_to_sign_in) = program("loans", &arguments).await?;
    let mut neighbour = program.at(books.books)?;
    if books.over_mcp {
        neighbour = neighbour.over_mcp("/mcp")?;
    }
    let loans = program.component(Desk::new(&neighbour).loans())?;
    let open = program.open(&[loans])?;
    run(&program, &arguments, open.merge(where_to_sign_in)).await
}
