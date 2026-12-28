//! The whole library as one program.

use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    library::run("library", vec![books::component(), loans::component()]).await
}
