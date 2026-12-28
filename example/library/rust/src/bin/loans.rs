//! The loans alone. The books live in another program: `--at books=http://…`.

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    library::run("loans", vec![loans::component()]).await
}
