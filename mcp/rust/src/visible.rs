//! What of the tools and events an agent gets to see.

use std::{fmt, panic::AssertUnwindSafe, pin::Pin, sync::Arc};

use connectrpc::{ConnectError, ErrorCode};
use futures_util::FutureExt as _;

/// Lets whoever stands before the [`Server`](crate::Server) decide what whoever asks gets to see. They
/// put it into the extensions of the request, and it is asked when an agent wants the list of the tools
/// or of the events, or what the server is about: once, for all that the answer would tell of. The words
/// of a service of which nothing is shown are left out too.
///
/// It protects nothing: whoever knows the name of a tool can call it, and has to be refused by what
/// answers the method.
#[derive(Clone)]
pub struct Visible(Arc<dyn Fn(Vec<String>) -> Seen + Send + Sync>);

type Seen = Pin<Box<dyn Future<Output = Result<Vec<String>, ConnectError>> + Send>>;

impl Visible {
    /// The function gets methods that are tools or events, such as
    /// `/library.books.v1.BooksService/GetBook`, and gives back those that are shown. An error is the
    /// answer to the message, as Connect writes it over HTTP, and no list goes out. So is a panic,
    /// `internal`. When whoever asks hangs up, its work is dropped.
    pub fn new<Answer>(visible: impl Fn(Vec<String>) -> Answer + Send + Sync + 'static) -> Self
    where
        Answer: Future<Output = Result<Vec<String>, ConnectError>> + Send + 'static,
    {
        Self(Arc::new(move |methods| Box::pin(visible(methods))))
    }

    /// Those of the methods that are shown.
    pub(crate) async fn of(&self, methods: Vec<String>) -> Result<Vec<String>, ConnectError> {
        // In the task that asks nobody else would catch it, and the message would never be answered.
        let seen = AssertUnwindSafe(async { (self.0)(methods).await });
        let seen = seen.catch_unwind().await;
        seen.unwrap_or_else(|_| Err(ConnectError::new(ErrorCode::Internal, "")))
    }
}

impl fmt::Debug for Visible {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Visible").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        future::Ready,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use axum::{Extension, Router, body::Body};
    use connectrpc::ConnectError;
    use http::{Request, Response};
    use serde_json::{Value, json};
    use tokio::time::timeout;
    use tower::service_fn;

    use super::Visible;
    use crate::{Server, agent};

    const FIND: &str = "/library.v1.Books/Find";
    const ORDER: &str = "/library.v1.Orders/Order";
    const LIST: &str = "/library.v1.Orders/ListDecisions";

    /// Two services. `ListDecisions` is a tool and an event.
    fn routes() -> Router {
        let tool = |name: &str, method: &str| {
            json!({
                "name": name,
                "inputSchema": { "type": "object" },
                "_meta": { "io.github.amsokol.unisono/method": method },
            })
        };
        let description = json!({
            "services": [
                { "name": "library.v1.Books", "instructions": "Books are here." },
                { "name": "library.v1.Orders", "instructions": "A person decides." },
            ],
            "tools": [tool("Find", FIND), tool("Order", ORDER), tool("ListDecisions", LIST)],
            "events": [{
                "name": "order.decided",
                "delivery": ["poll"],
                "inputSchema": { "type": "object" },
                "_meta": {
                    "io.github.amsokol.unisono/method": LIST,
                    "io.github.amsokol.unisono/limit": 3,
                },
            }],
        });
        // Says whether the call has brought along what is for the message of MCP alone.
        let service = service_fn(async |call: Request<Body>| {
            let brought = call.extensions().get::<Visible>().is_some();
            let answer = json!({ "brought": brought }).to_string();
            Ok::<_, Infallible>(Response::new(Body::from(answer)))
        });
        let methods = [FIND, ORDER, LIST].map(|path| &path[1..]);
        let server = Server::new("test", "0.0.0");
        let server = server.with_service(&description.to_string(), methods, service);
        server.unwrap().into_router()
    }

    /// The names of the tools, those of the events, and what the server is about.
    async fn told(routes: &Router) -> [String; 3] {
        let ask = async |method| {
            let (status, answer) = agent::send(routes, method, "", json!({}), &[]).await;
            assert_eq!(status, 200, "{answer}");
            answer["result"].clone()
        };
        let names = |all: &Value| {
            let all = all.as_array().unwrap().iter();
            let names: Vec<_> = all.map(|one| one["name"].as_str().unwrap()).collect();
            names.join(" ")
        };
        let about = ask("server/discover").await;
        [
            names(&ask("tools/list").await["tools"]),
            names(&ask("events/list").await["events"]),
            about["instructions"]
                .as_str()
                .unwrap_or("nothing")
                .to_owned(),
        ]
    }

    #[tokio::test]
    async fn whoever_stands_before_the_server_says_what_is_shown() {
        const BOOKS: &str = "Books are here.";
        const ORDERS: &str = "A person decides.";
        let both = format!("{BOOKS}\n\n{ORDERS}");
        let everything = ["Find Order ListDecisions", "order.decided", &both];
        assert_eq!(told(&routes()).await, everything, "nobody says anything");
        for (sees, expected) in [
            (&[FIND, ORDER, LIST][..], everything),
            (&[FIND, "/nobody/Nothing"], ["Find", "", BOOKS]),
            (&[ORDER], ["Order", "", ORDERS]),
            (&[LIST], ["ListDecisions", "order.decided", ORDERS]),
            (&[], ["", "", "nothing"]),
        ] {
            let asked = Arc::<Mutex<Vec<_>>>::default();
            let notes = Arc::clone(&asked);
            let visible = Visible::new(move |methods| {
                notes.lock().unwrap().push(methods.join(" "));
                async { Ok(sees.iter().map(|path| (*path).to_owned()).collect()) }
            });
            let routes = routes().layer(Extension(visible));
            assert_eq!(told(&routes).await, expected, "{sees:?}");
            let each_once = format!("{FIND} {ORDER} {LIST}");
            assert_eq!(*asked.lock().unwrap(), [&each_once, &each_once, LIST]);

            // What is hidden is there all the same, and nobody is asked for it here.
            let call = json!({ "name": "Order", "arguments": {} });
            let (_, answer) = agent::send(&routes, "tools/call", "Order", call, &[]).await;
            let said = &answer["result"]["structuredContent"];
            assert_eq!(*said, json!({ "brought": false }), "{answer}");
            assert_eq!(asked.lock().unwrap().len(), 3);
        }
    }

    #[tokio::test]
    async fn an_error_is_the_answer_in_place_of_a_list() {
        let visible = Visible::new(async |_| Err(ConnectError::unavailable("Not now.")));
        let routes = routes().layer(Extension(visible));
        for method in ["tools/list", "events/list", "server/discover"] {
            let (status, answer) = agent::send(&routes, method, "", json!({}), &[]).await;
            assert_eq!(status, 503, "{method}: {answer}");
            let expected = json!({ "code": "unavailable", "message": "Not now." });
            assert_eq!(answer, expected, "{method}");
        }
    }

    /// rmcp asks in a task of its own, and nobody would answer when that one is gone.
    #[tokio::test]
    async fn a_mistake_in_what_says_what_is_shown_ends_only_the_message() {
        for visible in [
            Visible::new(async |_| -> Result<Vec<String>, ConnectError> { panic!("private") }),
            // Before there is anything to wait for.
            Visible::new(|_| -> Ready<_> { panic!("private") }),
        ] {
            let routes = routes().layer(Extension(visible));
            for method in ["tools/list", "events/list", "server/discover"] {
                let answer = agent::send(&routes, method, "", json!({}), &[]);
                let answer = timeout(Duration::from_secs(10), answer).await;
                let (status, answer) = answer.expect(method);
                assert_eq!(status, 500, "{method}: {answer}");
                assert_eq!(answer["code"], "internal", "{method}: {answer}");
                assert!(!answer.to_string().contains("private"), "{answer}");
            }
        }
    }

    /// Else whoever says it is asked for nothing, by every agent that looks for events.
    #[tokio::test]
    async fn nobody_is_asked_about_a_server_that_has_nothing() {
        let visible = Visible::new(async |_| Err(ConnectError::unavailable("Not now.")));
        let routes = Server::new("test", "0.0.0").into_router();
        let routes = routes.layer(Extension(visible));
        for method in ["tools/list", "server/discover"] {
            let (status, answer) = agent::send(&routes, method, "", json!({}), &[]).await;
            assert_eq!(status, 200, "{method}: {answer}");
        }
    }
}
