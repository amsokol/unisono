//! What the call of a neighbour costs, in the same program and over HTTP on the same machine.
//! It checks nothing, so it runs only when somebody asks for it: `mise run cost`.

use std::time::Instant;

use axum::response::{IntoResponse as _, Response};
use url::Url;

use crate::{
    App, Client, Neighbour, Request, Running, Settings, answer,
    generated::Listed,
    tests::{DO, component, component_with},
};

const CALLS: u32 = 20_000;

/// The other component, called by hand.
#[derive(Clone)]
struct Two(Neighbour);

impl Client for Two {
    const COMPONENT: &'static str = "two";

    fn new(neighbour: Neighbour) -> Self {
        Self(neighbour)
    }
}

/// Calls the neighbour again and again, and answers how long one call takes.
async fn many(two: Two) -> Response {
    answer(async {
        let mut begun = Instant::now();
        // The first half only warms up.
        for call in 0..2 * CALLS {
            if call == CALLS {
                begun = Instant::now();
            }
            let request = Request::new("Do", "POST", "/do/{what}").path("what", &"nothing");
            two.0.call(request).await?;
        }
        Ok(format!("{:?}", begun.elapsed() / CALLS).into_response())
    })
    .await
}

async fn start(app: App, at: Vec<(String, Url)>) -> Running {
    let anywhere = Some("127.0.0.1:0".parse().unwrap());
    let settings = Settings {
        listen: anywhere,
        listen_to_neighbours: anywhere,
        at,
        ..Settings::default()
    };
    app.start(&settings).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "it measures and checks nothing"]
async fn the_cost_of_a_call() {
    let ask = Listed {
        path: "/ask/{what}",
        ..DO
    };
    let one = || {
        App::new("one").component(component_with("one", ask, |neighbours| {
            let two = neighbours.client::<Two>();
            move |_| many(two.clone())
        }))
    };
    let together = start(one().component(component("two", DO)), Vec::new()).await;
    let two = start(App::new("two").component(component("two", DO)), Vec::new()).await;
    let there = format!("http://{}", two.address_for_neighbours().unwrap());
    let there = vec![("two".to_owned(), there.parse().unwrap())];
    let apart = start(one(), there).await;
    tokio::spawn(two.until(std::future::pending()));
    for (form, running) in [("in one program", together), ("over HTTP", apart)] {
        let address = format!("http://{}/ask/now", running.address().unwrap());
        tokio::spawn(running.until(std::future::pending()));
        let said = reqwest::Client::new().post(address).send().await.unwrap();
        println!("{form}: {} for a call", said.text().await.unwrap());
    }
}
