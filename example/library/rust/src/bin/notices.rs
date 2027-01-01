//! The notices alone. The books and the loans live in other programs: `--books http://… --loans http://…`.

use std::process::ExitCode;

use clap::Parser;
use http::Uri;
use library::{Arguments, Failed, Way, WithNotices, program, run, serve};
use unisono::told_to_stop;
use unisono_telemetry::Telemetry;

#[derive(Parser)]
struct Program {
    #[command(flatten)]
    arguments: Arguments,
    /// The program with the books, such as `http://127.0.0.1:9001`.
    #[arg(long)]
    books: Uri,
    /// The program with the loans, such as `http://127.0.0.1:9002`.
    #[arg(long)]
    loans: Uri,
    #[command(flatten)]
    way: Way,
    #[command(flatten)]
    notices: WithNotices,
}

#[tokio::main]
async fn main() -> ExitCode {
    let all = Program::parse();
    run("notices", &all.arguments, |telemetry| {
        start(&all, telemetry)
    })
    .await
}

async fn start(all: &Program, telemetry: Option<Telemetry>) -> Result<(), Failed> {
    let stop = told_to_stop();
    let arguments = &all.arguments;
    let (program, where_to_sign_in) = program("notices", arguments, telemetry).await?;
    let books = all.way.to(&program, &all.books)?;
    let loans = all.way.to(&program, &all.loans)?;
    let notices = all.notices.start(&program, arguments, &books, &loans);
    let open = program.open(&[notices.await?])?;
    serve(&program, arguments, open.merge(where_to_sign_in), stop).await
}
