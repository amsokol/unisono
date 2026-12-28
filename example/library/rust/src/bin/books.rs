//! The books alone. The loans live in another program and call them there.

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    library::run("books", vec![books::component()]).await
}
