//! What a component hears of although nobody calls it: Anna waits for a book, Ben brings it back, and the
//! library writes to her. The notices hear the books and the loans, in the same program or in another.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::time::sleep;
use unisono_authz::Thing;

use crate::{
    LEND_BOOK, LIST_LETTERS, LIST_NEW_LOANS, LIST_RETURNED_BOOKS, NOVEL, RARE, RETURN_BOOK,
    WAIT_FOR_BOOK,
    agent::Agent,
    events::{ask_at, refused},
    programs::{FORMS, Form, Library, NOTICES, Reply},
};

const RETURNED: &str = "book.returned";
const WRITTEN: &str = "letter.written";

/// What the log says when a listener has kept its first mark.
const BEGINS: &str = "it begins with what is new from now on";

impl Library {
    /// Opens it, and waits until the notices listen: of what was there before they do not hear.
    async fn that_listens(form: Form) -> Self {
        let library = Self::open(form).await;
        library
            .until_it_says(Self::of_notices(form), BEGINS, 2)
            .await;
        library
    }

    /// The name of the program with the notices.
    fn of_notices(form: Form) -> &'static str {
        if form == Form::Together {
            "library"
        } else {
            "notices"
        }
    }

    async fn lend(&self, person: &str, book: &str) -> Value {
        let input = json!({ "bookId": book });
        let token = self.token(person);
        self.call(LEND_BOOK, Some(&token), &input).await.good()
    }

    async fn bring_back(&self, person: &str, book: &str) {
        let input = json!({ "bookId": book });
        let token = self.token(person);
        self.call(RETURN_BOOK, Some(&token), &input).await.good();
    }

    async fn wait_for(&self, person: &str, book: &str) -> Reply {
        let input = json!({ "bookId": book });
        let token = self.token(person);
        self.call(WAIT_FOR_BOOK, Some(&token), &input).await
    }

    /// All letters to a person. The mark 0 stands before the first.
    async fn letters(&self, person: &str) -> Vec<Value> {
        let (mut all, mut after) = (Vec::new(), "0".to_owned());
        loop {
            let input = json!({ "after": after });
            let token = self.token(person);
            let mut answer = self.call(LIST_LETTERS, Some(&token), &input).await.good();
            let Value::Array(more) = answer["events"].take() else {
                return all;
            };
            all.extend(more);
            answer["mark"].as_str().unwrap().clone_into(&mut after);
        }
    }

    /// The same, as soon as there are so many of them.
    async fn letters_when(&self, person: &str, many: usize) -> Vec<Value> {
        for _ in 0..400 {
            let letters = self.letters(person).await;
            if letters.len() >= many {
                return letters;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("{person} never gets {many} letters");
    }

    /// Waits until the log of a program says this so often.
    async fn until_it_says(&self, program: &str, text: &str, often: usize) {
        for _ in 0..400 {
            if self.log(program).matches(text).count() >= often {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("never: {text}\n{}", self.log(program));
    }

    /// Waits until one line of it says both. In one program others write into it too.
    async fn until_a_line_says(&self, program: &str, both: [&str; 2]) {
        for _ in 0..400 {
            let log = self.log(program);
            if log
                .lines()
                .any(|line| both.iter().all(|one| line.contains(one)))
            {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("never: {both:?}\n{}", self.log(program));
    }
}

fn about(letters: &[Value]) -> Vec<(&str, &str)> {
    let said = |letter: &'_ Value, name: &str| letter[name].as_str().map(str::len);
    assert!(letters.iter().all(|one| said(one, "eventId") > Some(0)));
    let letters = letters.iter();
    letters
        .map(|one| {
            let subject = one["subject"].as_str().unwrap();
            (subject, one["bookId"].as_str().unwrap())
        })
        .collect()
}

const BACK: &str = "SUBJECT_BOOK_IS_BACK";
const LENT: &str = "SUBJECT_BOOK_IS_LENT";

#[tokio::test]
async fn the_library_writes_when_the_book_is_back() {
    join_all(FORMS.map(async |form| {
        let library = Library::that_listens(form).await;
        let lent = library.lend("ben", RARE).await;
        library.wait_for("anna", RARE).await.good();
        // To wait twice is to wait once.
        library.wait_for("anna", RARE).await.good();
        library.lend("ben", "dracula").await;
        library.bring_back("ben", "dracula").await;
        let to_ben = library.letters_when("ben", 2).await;
        assert_eq!(
            about(&to_ben),
            [(LENT, RARE), (LENT, "dracula")],
            "{form:?}"
        );
        assert_eq!(to_ben[0]["due"], lent["loan"]["due"], "{form:?}");
        assert_eq!(library.letters("anna").await, [Value::Null; 0], "{form:?}");

        library.bring_back("ben", RARE).await;
        let to_anna = library.letters_when("anna", 1).await;
        assert_eq!(about(&to_anna), [(BACK, RARE)], "{form:?}");
        assert_eq!(to_anna[0]["title"], "Songs of Innocence", "{form:?}");

        // Her wish has ended with it, and that of Cara begins.
        library.lend("ben", RARE).await;
        library.wait_for("cara", RARE).await.good();
        library.bring_back("ben", RARE).await;
        let to_cara = library.letters_when("cara", 1).await;
        assert_eq!(about(&to_cara), [(BACK, RARE)], "{form:?}");
        assert_eq!(library.letters("anna").await.len(), 1, "{form:?}");
    }))
    .await;
}

#[tokio::test]
async fn whoever_waits_for_what_is_there_hears_it_at_once() {
    for form in FORMS {
        let library = Library::open(form).await;
        library.wait_for("anna", NOVEL).await.good();
        let letters = library.letters("anna").await;
        assert_eq!(about(&letters), [(BACK, NOVEL)], "{form:?}");
        let unknown = library.wait_for("anna", "no-such-book").await;
        assert_eq!(unknown.refusal(), (404, "not_found"), "{form:?}");
        let problem = unknown.problem();
        assert_eq!(problem.as_deref(), Some("BOOK_NOT_FOUND"), "{form:?}");
    }
}

/// What has happened since the cursor, for an agent.
async fn poll(address: &str, library: &Library, event: &str, token: &str, params: Value) -> Value {
    let mut params = params;
    params["name"] = event.into();
    let answer = ask_at(address, library, Some(token), "events/poll", event, params);
    answer.await.good()
}

fn told(answer: &Value) -> Vec<&str> {
    let events = answer["result"]["events"].as_array().unwrap().iter();
    events
        .map(|event| event["data"]["book"]["id"].as_str().unwrap())
        .collect()
}

/// This is what all of it is for: she asks once, and her agent hears of the one book by itself.
#[tokio::test]
async fn an_agent_hears_of_the_book_that_its_person_waits_for() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let of_the_books = async |params| {
            let params = json!({ "cursor": params, "arguments": { "bookId": RARE } });
            poll(&library.books, &library, RETURNED, &anna, params).await
        };
        library.lend("ben", RARE).await;
        let begun = of_the_books(Value::Null).await;
        let start = begun["result"]["cursor"].clone();
        library.lend("ben", "dracula").await;
        library.bring_back("ben", "dracula").await;
        let quiet = of_the_books(start.clone()).await;
        assert_eq!(told(&quiet), [""; 0], "{form:?}");
        library.bring_back("ben", RARE).await;
        for cursor in [&start, &quiet["result"]["cursor"]] {
            let heard = of_the_books(cursor.clone()).await;
            assert_eq!(told(&heard), [RARE], "{form:?}");
            let event = &heard["result"]["events"][0]["data"];
            assert_eq!(event["book"]["copies"], 1, "{form:?}");
            // Who has had it is nobody's business.
            assert!(!event.to_string().contains("ben"), "{form:?}: {event}");
            let then = of_the_books(heard["result"]["cursor"].clone()).await;
            assert_eq!(told(&then), [""; 0], "{form:?}");
        }
        // Without a number it hears of all of them.
        let all = json!({ "cursor": start });
        let all = poll(&library.books, &library, RETURNED, &anna, all).await;
        assert_eq!(told(&all), ["dracula", RARE], "{form:?}");

        let unknown = json!({ "cursor": null, "arguments": { "bookId": "no-such-book" } });
        let unknown = refused(&library, &anna, RETURNED, unknown).await;
        let said = unknown.to_string();
        assert!(said.contains("BOOK_NOT_FOUND"), "{form:?}: {said}");
    }
}

/// An agent that does not listen for long asks the library to write, and hears of the letter later.
#[tokio::test]
async fn an_agent_hears_of_a_letter() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let letters = async |cursor: Value| {
            let params = json!({ "cursor": cursor });
            poll(&library.notices, &library, WRITTEN, &anna, params).await
        };
        let begun = letters(Value::Null).await["result"]["cursor"].take();
        let agent = Agent::connect(&library.notices, Some(&anna)).await;
        let input = json!({ "bookId": NOVEL });
        agent.call("WaitForBook", &input).await.unwrap();
        let heard = letters(begun).await;
        let event = &heard["result"]["events"][0]["data"];
        assert_eq!(event["bookId"], NOVEL, "{form:?}: {heard}");
    }
}

/// It says what people read, so it is for components that may hear it, and no agent is told that it is
/// there.
#[tokio::test]
async fn who_has_got_which_book_is_told_to_whoever_may_hear_it() {
    join_all(FORMS.map(async |form| {
        let library = Library::that_listens(form).await;
        let notices = Library::of_notices(form);
        let everything = Thing::new("application", "library");
        library.rights.take_all();
        library
            .rights
            .give("ben", "loans.lend", Thing::new("book", NOVEL));
        let anna = library.token("anna");
        let stranger = library.call(LIST_NEW_LOANS, None, &json!({})).await;
        assert_eq!(stranger.refusal(), (401, "unauthenticated"), "{form:?}");
        let refused = library.call(LIST_NEW_LOANS, Some(&anna), &json!({})).await;
        assert_eq!(refused.refusal(), (403, "permission_denied"), "{form:?}");
        let all = ask_at(
            &library.loans,
            &library,
            Some(&anna),
            "events/list",
            "",
            json!({}),
        );
        let all = all.await;
        assert!(
            !all.body.to_string().contains("loan.begun"),
            "{form:?}: {all:?}"
        );
        // The loans alone have no other event, so they do not know the word.
        let status = if form == Form::Together { 200 } else { 404 };
        assert_eq!(all.status, status, "{form:?}");

        // The notices may not hear it any more, and say so and do not wait in silence.
        library.lend("ben", NOVEL).await;
        library
            .until_a_line_says(notices, ["loan.begun", "permission_denied"])
            .await;
        assert_eq!(library.letters("ben").await, [Value::Null; 0], "{form:?}");
        // They hear it as soon as they may.
        for person in ["anna", NOTICES] {
            library
                .rights
                .give(person, "loans.hear", everything.clone());
        }
        let letters = library.letters_when("ben", 1).await;
        assert_eq!(about(&letters), [(LENT, NOVEL)], "{form:?}");
        let begun = library.call(LIST_NEW_LOANS, Some(&anna), &json!({})).await;
        let input = json!({ "after": begun.good()["mark"] });
        library.lend("ben", NOVEL).await;
        let heard = library.call(LIST_NEW_LOANS, Some(&anna), &input).await;
        assert_eq!(heard.good()["events"][0]["reader"], "ben", "{form:?}");
    }))
    .await;
}

/// The sources stand in memory and have to run on, so this is for notices in a program of their own. What
/// happens in one program the tests of the library itself show. Books are lent all the time and the
/// notices hear without a pause, so of so many ends some come in the middle of their work.
#[tokio::test]
async fn nothing_is_lost_and_nothing_done_twice_when_the_listener_breaks_off() {
    const READERS: usize = 15;
    let mut library = Library::that_listens(Form::Apart).await;
    library.hear_without_a_pause().await;
    library.lend("dora", RARE).await;
    for reader in 0..READERS {
        let waits = library.wait_for(&format!("reader-{reader}"), RARE).await;
        waits.good();
    }
    let goes_on = Arc::new(AtomicBool::new(true));
    let lenders = [(); 2].map(|()| {
        let addresses = [LEND_BOOK, RETURN_BOOK].map(|method| library.address(method));
        let (token, goes_on) = (library.token("ben"), Arc::clone(&goes_on));
        tokio::spawn(async move {
            let http = reqwest::Client::new();
            let mut lent = 0;
            while goes_on.load(Relaxed) {
                for address in &addresses {
                    let call = http.post(address).bearer_auth(&token);
                    let call = call.json(&json!({ "bookId": NOVEL }));
                    assert_eq!(call.send().await.unwrap().status(), 200);
                }
                lent += 1;
                sleep(Duration::from_millis(3)).await;
            }
            lent
        })
    });
    for round in 0..25 {
        sleep(Duration::from_millis(20 + 7 * (round % 6))).await;
        if round == 12 {
            library.bring_back("dora", RARE).await;
        }
        library.stop("notices");
        library.start_again("notices").await;
    }
    goes_on.store(false, Relaxed);
    let mut lent = 0;
    for lender in lenders {
        lent += lender.await.unwrap();
    }
    assert!(lent > 100, "only {lent} books were lent");
    library.letters_when("ben", lent).await;
    library.lend("cara", NOVEL).await;
    library.letters_when("cara", 1).await;
    assert_eq!(library.letters("ben").await.len(), lent);
    for reader in 0..READERS {
        let reader = format!("reader-{reader}");
        let letters = library.letters_when(&reader, 1).await;
        assert_eq!(about(&letters), [(BACK, RARE)], "{reader}");
    }
}

/// Both ask without a pause while books are lent all the time, so often they have the same to do.
#[tokio::test]
async fn two_copies_write_each_letter_once() {
    const LENT: usize = 600;
    let mut library = Library::that_listens(Form::Apart).await;
    library.hear_without_a_pause().await;
    let other = library.another_copy().await;
    library.lend("dora", RARE).await;
    library.wait_for("anna", RARE).await.good();
    join_all((0..4).map(async |_| {
        for _ in 0..LENT / 4 {
            library.lend("ben", NOVEL).await;
        }
    }))
    .await;
    library.bring_back("dora", RARE).await;
    library.letters_when("anna", 1).await;
    library.letters_when("ben", LENT).await;
    library.lend("cara", NOVEL).await;
    library.letters_when("cara", 1).await;
    let first = library.letters("ben").await;
    assert_eq!(first.len(), LENT);
    assert_eq!(library.letters("anna").await.len(), 1);
    for name in ["notices", "notices-2"] {
        let heard = library.log(name).matches("heard").count();
        assert!(heard > 10, "{name} has heard little, {heard} times");
    }
    // Both tell the same.
    library.notices = other;
    assert_eq!(library.letters("ben").await, first);
    assert_eq!(library.letters("anna").await.len(), 1);
}

/// Its first mark is kept before it has heard of anything.
#[tokio::test]
async fn what_happens_while_the_listener_is_away_it_hears_later() {
    let mut library = Library::that_listens(Form::Apart).await;
    library.lend("ben", RARE).await;
    library.wait_for("anna", RARE).await.good();
    library.stop("notices");
    library.bring_back("ben", RARE).await;
    // Nobody learns any more from how things stand that it was there.
    library.lend("ben", RARE).await;
    library.start_again("notices").await;
    let letters = library.letters_when("anna", 1).await;
    assert_eq!(about(&letters), [(BACK, RARE)]);
}

/// The books begin anew with their program, and have forgotten what came after which mark. So the notices
/// look at the shelf.
#[tokio::test]
async fn a_source_that_has_forgotten_or_was_away_is_heard_again() {
    let mut library = Library::that_listens(Form::Apart).await;
    library.lend("ben", RARE).await;
    library.wait_for("anna", RARE).await.good();
    library.letters_when("ben", 1).await;
    library.stop("books");
    library
        .until_a_line_says("notices", [RETURNED, "unavailable"])
        .await;
    library.start_again("books").await;
    let letters = library.letters_when("anna", 1).await;
    assert_eq!(about(&letters), [(BACK, RARE)]);
    library.until_it_says("notices", "it hears again", 1).await;

    library.lend("ben", RARE).await;
    library.wait_for("cara", RARE).await.good();
    library.bring_back("ben", RARE).await;
    assert_eq!(library.letters_when("cara", 1).await.len(), 1);
    assert_eq!(library.letters("anna").await.len(), 1);
}

/// Whoever runs a program sees in its log who listens to whom.
#[tokio::test]
async fn a_program_says_to_what_it_listens() {
    for form in FORMS {
        let library = Library::open(form).await;
        let notices = Library::of_notices(form);
        library.until_it_says(notices, "it listens", 2).await;
        let log = library.log(notices);
        let listens: Vec<_> = log
            .lines()
            .filter(|line| line.contains("it listens"))
            .collect();
        for (event, method) in [
            (RETURNED, LIST_RETURNED_BOOKS),
            ("loan.begun", LIST_NEW_LOANS),
        ] {
            let says = |line: &&&str| line.contains(event) && line.contains(method);
            assert_eq!(listens.iter().filter(says).count(), 1, "{form:?}: {log}");
        }
    }
}
