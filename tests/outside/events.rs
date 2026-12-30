//! What an agent hears of although it has not begun it: somebody orders a book on a page, and
//! somebody else decides about it there. rmcp knows no events of MCP, so they are asked for by hand,
//! as <https://modelcontextprotocol.io/extensions/events/overview> says it.

use reqwest::header::ACCEPT;
use serde_json::{Value, json};

use crate::{
    DECIDE_ORDER, LIST_ORDER_DECISIONS, ORDER_BOOK,
    programs::{FORMS, Form, Library, Reply},
};

const DECIDED: &str = "order.decided";

/// A message of an agent. `name` is what the header says of it.
async fn ask(
    library: &Library,
    token: Option<&str>,
    method: &str,
    name: &str,
    params: Value,
) -> Reply {
    let mut params = params;
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {
            "extensions": { "io.modelcontextprotocol/events": {} },
        },
    });
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let mut request = library.http.post(format!("{}/mcp", library.books));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if !name.is_empty() {
        request = request.header("mcp-name", name);
    }
    let request = request.header(ACCEPT, "application/json, text/event-stream");
    let request = request.header("mcp-protocol-version", "2026-07-28");
    let request = request.header("mcp-method", method).json(&message);
    Reply::read(request.send().await.unwrap()).await
}

/// What has happened since the cursor.
async fn poll(library: &Library, token: &str, mut params: Value) -> Value {
    params["name"] = DECIDED.into();
    let answer = ask(library, Some(token), "events/poll", DECIDED, params).await;
    let mut answer = answer.good();
    assert!(answer.get("error").is_none(), "{answer}");
    answer["result"].take()
}

/// An order of a person, about which another one decides at once. Gives its number.
async fn decided(library: &Library, person: &str, title: &str) -> String {
    let wish = json!({ "title": title });
    let token = library.token(person);
    let order = library.call(ORDER_BOOK, Some(&token), &wish).await.good();
    let number = order["order"]["orderId"].as_str().unwrap().to_owned();
    let decision = json!({ "orderId": number, "approved": true });
    let ben = library.token("ben");
    library
        .call(DECIDE_ORDER, Some(&ben), &decision)
        .await
        .good();
    number
}

fn orders(answer: &Value) -> Vec<&str> {
    let events = answer["events"].as_array().unwrap().iter();
    events
        .map(|event| event["data"]["order"]["orderId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn an_agent_hears_what_it_has_not_begun() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let found = ask(&library, Some(&anna), "server/discover", "", json!({})).await;
        let can = &found.good()["result"]["capabilities"]["extensions"];
        let events = &can["io.modelcontextprotocol/events"];
        assert_eq!(*events, json!({}), "{form:?}: {can}");
        let all = ask(&library, Some(&anna), "events/list", "", json!({})).await;
        let all = all.good();
        assert_eq!(all["result"]["resultType"], "complete", "{form:?}: {all}");
        let [event] = all["result"]["events"].as_array().unwrap().as_slice() else {
            panic!("{form:?}: there is one event: {all}");
        };
        assert_eq!(event["name"], DECIDED, "{form:?}");
        assert_eq!(event["delivery"], json!(["poll"]), "{form:?}");
        let chosen = event["inputSchema"]["properties"].as_object().unwrap();
        // How the server goes on is not for the agent.
        assert_eq!(chosen.keys().collect::<Vec<_>>(), ["orderId"], "{form:?}");

        decided(&library, "anna", "What was before").await;
        let begun = poll(&library, &anna, json!({ "cursor": null })).await;
        assert_eq!(begun["resultType"], "complete", "{form:?}: {begun}");
        assert_eq!(begun["events"], json!([]), "{form:?}");
        assert_eq!(begun["truncated"], false, "{form:?}");
        assert_eq!(begun["hasMore"], false, "{form:?}");
        assert_eq!(begun["nextPollMs"], 5000, "{form:?}");
        let quiet = poll(&library, &anna, json!({ "cursor": begun["cursor"] })).await;
        assert_eq!(quiet, begun, "{form:?}");

        let number = decided(&library, "anna", "The Turn of the Screw").await;
        let heard = poll(&library, &anna, json!({ "cursor": quiet["cursor"] })).await;
        assert_eq!(orders(&heard), [&*number], "{form:?}");
        let one = &heard["events"][0];
        jsonschema::validate(&event["payloadSchema"], &one["data"]).unwrap();
        assert_eq!(one["name"], DECIDED, "{form:?}");
        assert_eq!(one["eventId"], one["data"]["eventId"], "{form:?}");
        assert_eq!(one["timestamp"], one["data"]["happenedAt"], "{form:?}");
        assert_eq!(one["data"]["order"]["state"], "ORDER_STATE_APPROVED");
        // For everybody else it is a method like all others.
        let input = json!({ "after": quiet["cursor"] });
        let over_connect = library
            .call(LIST_ORDER_DECISIONS, Some(&anna), &input)
            .await;
        let expected = json!({ "events": [one["data"]], "mark": heard["cursor"] });
        assert_eq!(over_connect.good(), expected, "{form:?}");

        let then = poll(&library, &anna, json!({ "cursor": heard["cursor"] })).await;
        assert_eq!(orders(&then), [""; 0], "{form:?}");
        // Whose orders they are the method knows.
        let ben = library.token("ben");
        let theirs = poll(&library, &ben, json!({ "cursor": quiet["cursor"] })).await;
        assert_eq!(orders(&theirs), [""; 0], "{form:?}");
    }
}

#[tokio::test]
async fn an_agent_chooses_what_it_hears_and_how_much_at_once() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let mut cursor = poll(&library, &anna, json!({})).await["cursor"].take();
    let start = cursor.clone();
    let mut numbers = Vec::new();
    for title in ["Emma", "Persuasion", "Evelina"] {
        numbers.push(decided(&library, "anna", title).await);
    }
    for (place, number) in numbers.iter().enumerate() {
        let one = poll(&library, &anna, json!({ "cursor": cursor, "maxEvents": 1 })).await;
        assert_eq!(orders(&one), [number], "{place}");
        assert_eq!(one["hasMore"], true, "{place}");
        cursor = one["cursor"].clone();
    }
    let rest = poll(&library, &anna, json!({ "cursor": cursor, "maxEvents": 1 })).await;
    assert_eq!(orders(&rest), [""; 0]);
    assert_eq!(rest["hasMore"], false);
    // More than the contract gives at once.
    let all = poll(
        &library,
        &anna,
        json!({ "cursor": start, "maxEvents": 1000 }),
    )
    .await;
    assert_eq!(orders(&all), numbers);
    assert_eq!(all["hasMore"], false);

    let second = json!({ "cursor": start, "arguments": { "orderId": numbers[1] } });
    let heard = poll(&library, &anna, second).await;
    assert_eq!(orders(&heard), [&*numbers[1]]);
    // What an agent has misspelled would otherwise be a subscription to everything.
    let wrong = json!({ "name": DECIDED, "cursor": start, "arguments": { "order": numbers[1] } });
    let wrong = ask(&library, Some(&anna), "events/poll", DECIDED, wrong).await;
    let error = &wrong.body["error"];
    assert_eq!(error["code"], -32602, "{error}");
    let text = error["message"].as_str().unwrap();
    assert!(text.contains("There is no field \"order\""), "{text}");
}

/// The example has its orders in memory, so after a restart an old mark is of what is no more, also when
/// there are as many again. An agent leaves out what it has heard already, and goes by the numbers.
#[tokio::test]
async fn an_agent_hears_that_it_has_missed_something() {
    let mut library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let begun = poll(&library, &anna, json!({})).await;
    decided(&library, "anna", "Emma").await;
    let before = poll(&library, &anna, json!({ "cursor": begun["cursor"] })).await;
    library.stop("library");
    library.start_again("library").await;
    let begun = poll(&library, &anna, json!({})).await;
    for title in ["Persuasion", "Evelina"] {
        decided(&library, "anna", title).await;
    }
    for lost in [&before["cursor"], &json!("17"), &json!("nobody-knows")] {
        let after = poll(&library, &anna, json!({ "cursor": lost })).await;
        assert_eq!(after["truncated"], true, "{lost}: {after}");
        assert_eq!(after["events"], json!([]), "{lost}");
        let number = decided(&library, "anna", "Cecilia").await;
        let heard = poll(&library, &anna, json!({ "cursor": after["cursor"] })).await;
        assert_eq!(heard["truncated"], false, "{lost}: {heard}");
        assert_eq!(orders(&heard), [&*number], "{lost}");
    }
    let all = poll(&library, &anna, json!({ "cursor": begun["cursor"] })).await;
    let all = all["events"].as_array().unwrap();
    assert_eq!(all.len(), 5, "{all:?}");
    let known = &before["events"][0]["eventId"];
    assert!(all.iter().all(|one| one["eventId"] != *known), "{all:?}");
}

#[tokio::test]
async fn who_may_not_hear_is_told_so() {
    let library = Library::open(Form::Together).await;
    let question = json!({ "name": DECIDED, "cursor": null });
    let stranger = ask(&library, None, "events/poll", DECIDED, question.clone()).await;
    assert_eq!(stranger.refusal(), (401, "unauthenticated"));
    let challenge = stranger.header("www-authenticate");
    assert!(challenge.contains("resource_metadata"), "{stranger:?}");

    let anna = library.token("anna");
    let other = json!({ "name": "order.lost", "cursor": null });
    let unknown = ask(&library, Some(&anna), "events/poll", "order.lost", other).await;
    let error = &unknown.body["error"];
    assert_eq!(error["code"], -32023, "{error}");
    assert_eq!(error["data"], json!({ "kind": "event" }));
    // By the header proxies tell the questions apart, so it has to say what is asked.
    for name in ["", "order.lost"] {
        let wrong = ask(&library, Some(&anna), "events/poll", name, question.clone()).await;
        assert_eq!(wrong.status, 400, "{name}: {wrong:?}");
        assert_eq!(wrong.body["error"]["code"], -32020, "{name}: {wrong:?}");
    }
}
