//! The journal of the library: who has called what, and how it ended. It is an extension of the
//! example itself: its option stands in `library/journal/v1/journal.proto`, and here is the code
//! that carries it out. The framework knows of neither.

use std::{io, path::Path, sync::Arc};

use connectrpc::{
    ConnectError, Interceptor, Next, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use serde_json::{Value, json};
use tokio::{
    fs::{File, OpenOptions},
    io::AsyncWriteExt as _,
    sync::Mutex,
};
use tracing::error;
use unisono::{Extension, Method, log::Trace};
use unisono_sign_in::Caller;

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/library.journal.v1.rs");
}

use generated::__buffa::ext::JOURNALED;

/// The extension.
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

impl Extension for Journal {
    fn options(&self) -> &'static [&'static str] {
        &["library.journal.v1.journaled"]
    }
}

#[async_trait]
impl Interceptor for Journal {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let known = request.ctx.extensions();
        let method = known.get::<Arc<Method>>();
        let Some(event) = method.and_then(|method| method.option(&JOURNALED)) else {
            return next.run(request).await;
        };
        let caller = known.get::<Caller>().map(|caller| caller.id.clone());
        let call = known.get::<Trace>().map(|trace| trace.id.clone());
        let answer = next.run(request).await;
        let how = answer
            .as_ref()
            .err()
            .map_or("ok", |error| error.code.as_str());
        let line = json!({ "event": event, "caller": caller, "how": how, "call": call });
        if let Err(why) = self.write(&line).await {
            error!(%why, "a line of the journal is lost");
        }
        answer
    }
}
