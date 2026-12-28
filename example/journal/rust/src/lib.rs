//! The journal of the library: who has called what, and how it ended. It is an extension of the
//! example itself. The mark stands in `journal.v1.smithy`, and here is the code that answers for
//! it. Neither the framework nor the generator knows of them.

use std::{io, path::Path};

use async_trait::async_trait;
use axum::response::Response;
use serde_json::{Value, json};
use tokio::{
    fs::{File, OpenOptions},
    io::AsyncWriteExt as _,
    sync::Mutex,
};
use tracing::error;
use unisono::{Extension, Next, Operation, Received};
use unisono_sign_in::Caller;

/// `@journaled` in the document of a contract.
const JOURNALED: &str = "x-journaled";

/// The extension. Put it before the check of who calls, and it sees who was refused too.
#[derive(Debug)]
pub struct Journal(Mutex<File>);

impl Journal {
    /// Writes into this file, below what is there.
    ///
    /// # Errors
    ///
    /// When the file cannot be opened.
    pub async fn open(path: &Path) -> io::Result<Self> {
        let mut how = OpenOptions::new();
        let file = how.create(true).append(true).open(path).await?;
        Ok(Self(Mutex::new(file)))
    }

    async fn write(&self, line: &Value) -> io::Result<()> {
        let mut file = self.0.lock().await;
        file.write_all(format!("{line}\n").as_bytes()).await?;
        file.flush().await
    }
}

#[async_trait]
impl Extension for Journal {
    fn marks(&self) -> &'static [&'static str] {
        &[JOURNALED]
    }

    fn read(&self, operation: &Operation) -> Result<(), String> {
        match operation.mark(JOURNALED) {
            None | Some(Value::String(_)) => Ok(()),
            Some(_) => Err("@journaled has no name of an event".to_owned()),
        }
    }

    async fn received(&self, call: &mut Received, next: Next<'_>) -> Response {
        let operation = call.operation.clone();
        let answer = next.run(call).await;
        if let Some(event) = operation.and_then(|one| one.mark(JOURNALED).cloned()) {
            let line = json!({
                "event": event,
                "caller": call.known.get::<Caller>().map(|caller| &caller.id),
                "status": answer.status().as_u16(),
                "call": call.correlation_id,
            });
            if let Err(why) = self.write(&line).await {
                error!(%why, "a line of the journal is lost");
            }
        }
        answer
    }
}
