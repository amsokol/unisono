//! Whether a program runs, and whether it can do its work, for the system that runs it. A program puts
//! both at the addresses that it wants, or does not have them:
//!
//! ```
//! # async fn database_answers() -> Result<(), String> { Ok(()) }
//! let routes: axum::Router = axum::Router::new()
//!     .route("/health/live", unisono::health::live())
//!     .route("/health/ready", unisono::health::ready(database_answers));
//! ```
//!
//! Anybody who reaches the program may ask, so an answer says no more than `{"status":"UP"}` or
//! `{"status":"DOWN"}`.

use std::{fmt::Display, panic::AssertUnwindSafe, sync::Arc, time::Duration};

use axum::{
    Json,
    response::{IntoResponse, Response},
    routing::{MethodRouter, get},
};
use futures_util::FutureExt as _;
use http::{HeaderValue, StatusCode, header::CACHE_CONTROL};
use serde_json::json;
use tokio::{
    sync::Mutex,
    time::{Instant, timeout},
};
use tracing::warn;

/// Whoever asks waits only a few seconds, and takes no answer for a dead program.
const AT_MOST: Duration = Duration::from_secs(2);

/// The program runs. It says nothing of what it needs: to start the program anew would not bring that
/// back.
pub fn live() -> MethodRouter {
    get(|| async { says(true) })
}

/// The program can do its work, when this check says so within 2 seconds. Why it cannot is written into
/// the log alone. However many ask at once, one check is at work, and its answer is for all who have
/// asked before its end.
pub fn ready<Check, Checked, Why>(check: Check) -> MethodRouter
where
    Check: Fn() -> Checked + Clone + Send + Sync + 'static,
    Checked: Future<Output = Result<(), Why>> + Send,
    Why: Display + Send,
{
    let last = Arc::new(Mutex::new(None));
    get(move || async move {
        let asked = Instant::now();
        let mut last = last.lock().await;
        if let Some((ended, is_up)) = *last
            && ended > asked
        {
            return says(is_up);
        }
        let checked = AssertUnwindSafe(async { check().await }).catch_unwind();
        let why = match timeout(AT_MOST, checked).await {
            Ok(Ok(Ok(()))) => None,
            Ok(Ok(Err(why))) => Some(why.to_string()),
            Ok(Err(_)) => Some("the check broke".to_owned()),
            Err(_) => Some(format!(
                "the check took longer than {} seconds",
                AT_MOST.as_secs()
            )),
        };
        if let Some(why) = &why {
            warn!(why, "the program is not ready");
        }
        *last = Some((Instant::now(), why.is_none()));
        says(why.is_none())
    })
}

fn says(is_up: bool) -> Response {
    let (status, word) = if is_up {
        (StatusCode::OK, "UP")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "DOWN")
    };
    let now = [(CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    (status, now, Json(json!({ "status": word }))).into_response()
}

#[cfg(test)]
mod tests {
    use std::{
        future::pending,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
        time::Duration,
    };

    use axum::{body::Body, routing::MethodRouter};
    use http::{Request, header::CACHE_CONTROL};
    use http_body_util::BodyExt as _;
    use tokio::{
        task::JoinSet,
        time::{Instant, sleep},
    };
    use tower::ServiceExt as _;

    use super::{live, ready};

    async fn asked(router: MethodRouter) -> (u16, String) {
        let answer = router.oneshot(Request::new(Body::empty())).await.unwrap();
        assert_eq!(answer.headers()[CACHE_CONTROL], "no-store");
        let status = answer.status().as_u16();
        let text = answer.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(text.to_vec()).unwrap())
    }

    const UP: (u16, &str) = (200, r#"{"status":"UP"}"#);
    const DOWN: (u16, &str) = (503, r#"{"status":"DOWN"}"#);

    fn is(answer: &(u16, String), expected: (u16, &str)) -> bool {
        (answer.0, &*answer.1) == expected
    }

    /// Why it is not ready is not for whoever asks.
    #[tokio::test(start_paused = true)]
    async fn an_answer_says_only_whether_the_program_can_work() {
        assert!(is(&asked(live()).await, UP));
        let ready_when = async |check: fn() -> Result<(), &'static str>| {
            asked(ready(move || async move { check() })).await
        };
        assert!(is(&ready_when(|| Ok(())).await, UP));
        assert!(is(&ready_when(|| Err("the database is away")).await, DOWN));
        assert!(is(
            &ready_when(|| panic!("this is what the test is about")).await,
            DOWN
        ));
        let begun = Instant::now();
        assert!(is(&asked(ready(pending::<Result<(), String>>)).await, DOWN));
        assert_eq!(begun.elapsed(), Duration::from_secs(2));
    }

    /// Nobody has to sign in to ask, so asking must not cost much.
    #[tokio::test(start_paused = true)]
    async fn one_check_is_for_all_who_wait_for_it() {
        let checks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&checks);
        let router = ready(move || {
            let number = counted.fetch_add(1, Relaxed);
            async move {
                sleep(Duration::from_secs(1)).await;
                if number == 0 {
                    Ok(())
                } else {
                    Err("it is away")
                }
            }
        });
        let mut waiting: JoinSet<_> = (0..100).map(|_| asked(router.clone())).collect();
        while let Some(answer) = waiting.join_next().await {
            assert!(is(&answer.unwrap(), UP));
        }
        assert_eq!(checks.load(Relaxed), 1);
        assert!(
            is(&asked(router).await, DOWN),
            "a later one is checked anew"
        );
    }
}
