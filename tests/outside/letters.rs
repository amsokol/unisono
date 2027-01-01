//! What a component does although nobody calls it: Anna waits for a book, Ben brings it back, and the library
//! writes to her. The letters have subscribed to the books and to the loans, in the same program.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    join,
    net::TcpStream,
    time::sleep,
};

use crate::{
    LEND_BOOK, LIST_LETTERS, LIST_RETURNED_BOOKS, NOVEL, RARE, RETURN_BOOK, WAIT_FOR_BOOK,
    agent::Agent,
    events::{ask, refused},
    programs::{FORMS, Form, Library, Reply},
};

const RETURNED: &str = "book.returned";
const WRITTEN: &str = "letter.written";

const BACK: &str = "SUBJECT_BOOK_IS_BACK";
const LENT: &str = "SUBJECT_BOOK_IS_LENT";

impl Library {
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

    /// The letters to a person since this mark, and without it the mark of now.
    async fn letters(&self, person: &str, after: Option<&str>) -> Value {
        let token = self.token(person);
        let input = json!({ "after": after });
        self.call(LIST_LETTERS, Some(&token), &input).await.good()
    }

    /// The same, as soon as there are so many of them: whoever brings a book back does not wait for the
    /// letters. They come as what they are about, and of which book.
    async fn letters_when(&self, person: &str, after: &str, many: usize) -> Vec<Value> {
        for _ in 0..400 {
            let mut letters = self.letters(person, Some(after)).await;
            if let Value::Array(letters) = letters["events"].take()
                && letters.len() >= many
            {
                return letters;
            }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("{person} never gets {many} letters");
    }

    /// The log, as soon as it says so many times that somebody has got one of these messages. The line
    /// comes only when their work is done, so the letter may be there before it.
    async fn log_when_received(&self, messages: &[(&str, usize)]) -> String {
        for _ in 0..400 {
            let log = self.log("library");
            if messages
                .iter()
                .all(|(what, many)| received(&log, what) >= *many)
            {
                return log;
            }
            sleep(Duration::from_millis(20)).await;
        }
        panic!("{messages:?} never come: {}", self.log("library"));
    }
}

const RETURNED_BOOK: &str = "library.books.v1.ReturnedBook";
const NEW_LOAN: &str = "library.loans.v1.NewLoan";

fn received(log: &str, what: &str) -> usize {
    let lines = log.lines().filter(|line| line.contains("received"));
    lines.filter(|line| line.contains(what)).count()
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

#[tokio::test]
async fn the_library_writes_when_the_book_is_back() {
    let library = Library::open(Form::Together).await;
    let begun = library.letters("anna", None).await;
    let begun = begun["mark"].as_str().unwrap();
    let lent = library.lend("ben", RARE).await;
    library.wait_for("anna", RARE).await.good();
    // To wait twice is to wait once.
    library.wait_for("anna", RARE).await.good();
    library.lend("ben", "dracula").await;
    library.bring_back("ben", "dracula").await;
    let to_ben = library.letters_when("ben", begun, 2).await;
    assert_eq!(about(&to_ben), [(LENT, RARE), (LENT, "dracula")]);
    assert_eq!(to_ben[0]["due"], lent["loan"]["due"]);
    let to_anna = library.letters("anna", Some(begun)).await;
    assert_eq!(to_anna["events"], Value::Null);

    library.bring_back("ben", RARE).await;
    let to_anna = library.letters_when("anna", begun, 1).await;
    assert_eq!(about(&to_anna), [(BACK, RARE)]);
    assert_eq!(to_anna[0]["title"], "Songs of Innocence");

    // Her wish has ended with it, and that of Cara begins.
    library.lend("ben", RARE).await;
    library.wait_for("cara", RARE).await.good();
    library.bring_back("ben", RARE).await;
    let to_cara = library.letters_when("cara", begun, 1).await;
    assert_eq!(about(&to_cara), [(BACK, RARE)]);
    let to_anna = library.letters_when("anna", begun, 1).await;
    assert_eq!(to_anna.len(), 1);

    // The whole book has come to the letters, and nobody has asked for it once more.
    let expected = [(RETURNED_BOOK, 3), (NEW_LOAN, 3)];
    let log = library.log_when_received(&expected).await;
    for (what, many) in expected {
        assert_eq!(received(&log, what), many, "{log}");
    }
    assert!(!log.contains(LIST_RETURNED_BOOKS), "{log}");
}

/// The call has begun when the program is told to stop, and what it publishes comes only then. That the
/// program also waits for a subscriber that is slow nobody sees here, because a letter is written at once:
/// the tests of the library look at it, in each language.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_stops_writes_the_letters_first() {
    let mut library = Library::open(Form::Together).await;
    for _ in 0..2 {
        library.lend("ben", NOVEL).await;
    }
    let (program, input) = (
        library.loans.clone(),
        json!({ "bookId": NOVEL }).to_string(),
    );
    let (begins, rest) = input.split_at(5);
    let head = format!(
        "POST /{LEND_BOOK} HTTP/1.1\r\nHost: library\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nAuthorization: Bearer {}\r\n\r\n{begins}",
        input.len(),
        library.token("anna"),
    );
    let program = program.trim_start_matches("http://");
    let mut call = TcpStream::connect(program).await.unwrap();
    call.write_all(head.as_bytes()).await.unwrap();
    // The program has to have seen the head of it: after the end it takes no new connection.
    sleep(Duration::from_millis(300)).await;
    let answer = async {
        sleep(Duration::from_millis(300)).await;
        call.write_all(rest.as_bytes()).await.unwrap();
        let mut answer = String::new();
        call.read_to_string(&mut answer).await.unwrap();
        answer
    };
    let (how, answer) = join!(library.tell_to_stop("library"), answer);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(how.success());
    let log = library.log("library");
    assert_eq!(received(&log, NEW_LOAN), 3, "{log}");
}

#[tokio::test]
async fn whoever_waits_for_what_is_there_hears_it_at_once() {
    let library = Library::open(Form::Together).await;
    let begun = library.letters("anna", None).await;
    library.wait_for("anna", NOVEL).await.good();
    let letters = library.letters("anna", begun["mark"].as_str()).await;
    assert_eq!(
        about(letters["events"].as_array().unwrap()),
        [(BACK, NOVEL)]
    );
    let unknown = library.wait_for("anna", "no-such-book").await;
    assert_eq!(unknown.refusal(), (404, "not_found"));
    assert_eq!(unknown.problem().as_deref(), Some("BOOK_NOT_FOUND"));
}

/// What has happened since the cursor, for an agent.
async fn poll(library: &Library, event: &str, token: &str, params: Value) -> Value {
    let mut params = params;
    params["name"] = event.into();
    let answer = ask(library, Some(token), "events/poll", event, params);
    answer.await.good()
}

fn told(answer: &Value) -> Vec<&str> {
    let events = answer["result"]["events"].as_array().unwrap().iter();
    events
        .map(|event| event["data"]["book"]["id"].as_str().unwrap())
        .collect()
}

/// An agent asks for the books that came back, by the method of the contract that is made for it.
#[tokio::test]
async fn an_agent_hears_of_the_book_that_its_person_waits_for() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = library.token("anna");
        let of_the_books = async |params| {
            let params = json!({ "cursor": params, "arguments": { "bookId": RARE } });
            poll(&library, RETURNED, &anna, params).await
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
        let all = poll(&library, RETURNED, &anna, all).await;
        assert_eq!(told(&all), ["dracula", RARE], "{form:?}");

        let unknown = json!({ "cursor": null, "arguments": { "bookId": "no-such-book" } });
        let unknown = refused(&library, &anna, RETURNED, unknown).await;
        let said = unknown.to_string();
        assert!(said.contains("BOOK_NOT_FOUND"), "{form:?}: {said}");
    }
}

/// An agent that is not there for long asks the library to write, and hears of the letter later.
#[tokio::test]
async fn an_agent_hears_of_a_letter() {
    let library = Library::open(Form::Together).await;
    let anna = library.token("anna");
    let letters = async |cursor: Value| {
        let params = json!({ "cursor": cursor });
        poll(&library, WRITTEN, &anna, params).await
    };
    let begun = letters(Value::Null).await["result"]["cursor"].take();
    let agent = Agent::connect(&library.books, Some(&anna)).await;
    let input = json!({ "bookId": NOVEL });
    agent.call("WaitForBook", &input).await.unwrap();
    let heard = letters(begun).await;
    let event = &heard["result"]["events"][0]["data"];
    assert_eq!(event["bookId"], NOVEL, "{heard}");
}
