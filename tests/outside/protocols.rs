//! The same over gRPC and gRPC-Web, as a generated client calls it.

use std::time::Duration;

use books_api::{
    BooksServiceClient, CopiesServiceClient, FindBooksRequest, GetBookRequest, TakeCopyRequest,
    WatchReturnsRequest, WatchReturnsResponse,
};
use connectrpc::{
    CodecFormat, ConnectError, ErrorCode, Protocol,
    client::{ClientConfig, HttpClient},
};
use loans_api::{
    LendBookRequest, LoanNewsServiceClient, LoansServiceClient, WatchLoansRequest,
    WatchLoansResponse,
};
use tokio::time::timeout;
use unisono::problem;

use crate::{
    NOVEL, RARE,
    programs::{FORMS, Form, Library},
};

const SOON: Duration = Duration::from_secs(10);

pub fn configs(address: &str) -> [(String, HttpClient, ClientConfig); 6] {
    let all = [
        (Protocol::Connect, CodecFormat::Json),
        (Protocol::Connect, CodecFormat::Proto),
        (Protocol::Grpc, CodecFormat::Json),
        (Protocol::Grpc, CodecFormat::Proto),
        (Protocol::GrpcWeb, CodecFormat::Json),
        (Protocol::GrpcWeb, CodecFormat::Proto),
    ];
    all.map(|(protocol, format)| {
        let config = ClientConfig::new(address.parse().unwrap());
        let config = config.with_protocol(protocol).with_codec_format(format);
        // gRPC lives on HTTP/2 only.
        let http = if protocol == Protocol::Grpc {
            HttpClient::plaintext_http2_only()
        } else {
            HttpClient::plaintext()
        };
        (format!("{protocol:?} {format:?}"), http, config)
    })
}

#[tokio::test]
async fn every_protocol_gives_the_same() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = format!("Bearer {}", library.token("anna"));
        let mut answers = Vec::new();
        for (how, http, config) in configs(&library.books) {
            let found = BooksServiceClient::new(http.clone(), config.clone());
            let all = found.find_books(FindBooksRequest::default()).await;
            assert_eq!(all.unwrap().into_owned().books.len(), 3, "{form:?} {how}");

            let refused = found.get_book(GetBookRequest::default().with_id(NOVEL));
            let refused = refused.await.unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unauthenticated, "{form:?} {how}");

            let config = config.with_default_header("authorization", &anna);
            let books = BooksServiceClient::new(http, config);
            let book = books.get_book(GetBookRequest::default().with_id(NOVEL));
            answers.push(book.await.unwrap().into_owned().book);

            let unknown = books.get_book(GetBookRequest::default().with_id("no-such-book"));
            let unknown = unknown.await.unwrap_err();
            assert_eq!(unknown.code, ErrorCode::NotFound, "{form:?} {how}");
            let name = problem::name(&unknown);
            assert_eq!(name.as_deref(), Some("BOOK_NOT_FOUND"), "{form:?} {how}");

            let wrong = books.get_book(GetBookRequest::default().with_id("NOT A NUMBER"));
            let wrong = wrong.await.unwrap_err();
            assert_eq!(wrong.code, ErrorCode::InvalidArgument, "{form:?} {how}");
        }
        answers.dedup();
        assert_eq!(answers.len(), 1, "{form:?}");
    }
}

#[tokio::test]
async fn a_neighbour_is_called_whatever_protocol_was_used_first() {
    for form in FORMS {
        let library = Library::open(form).await;
        let anna = format!("Bearer {}", library.token("anna"));
        for (how, http, config) in configs(&library.loans) {
            let config = config.with_default_header("authorization", &anna);
            let loans = LoansServiceClient::new(http, config);
            let lent = loans.lend_book(LendBookRequest::default().with_book_id(NOVEL));
            let loan = lent.await.unwrap().into_owned().loan;
            let title = loan.title.as_deref();
            assert_eq!(title, Some("Pride and Prejudice"), "{form:?} {how}");
        }
        assert_eq!(library.times("COPY_TAKEN"), 6, "{form:?}");
    }
}

#[tokio::test]
async fn a_closed_component_is_closed_over_every_protocol() {
    let library = Library::open(Form::Together).await;
    let anna = format!("Bearer {}", library.token("anna"));
    for (how, http, config) in configs(&library.books) {
        let config = config.with_default_header("authorization", &anna);
        let news = LoanNewsServiceClient::new(http.clone(), config.clone());
        let copies = CopiesServiceClient::new(http, config);
        let hidden = copies.take_copy(TakeCopyRequest::default().with_id(RARE));
        let hidden: ConnectError = hidden.await.unwrap_err();
        assert_eq!(hidden.code, ErrorCode::Unimplemented, "{how}");
        // So is one whose method streams.
        let asked = news.watch_loans(WatchLoansRequest::default()).await;
        let heard = match asked {
            Ok(mut heard) => heard.message::<WatchLoansResponse>().await.map(|_| ()),
            Err(why) => Err(why),
        };
        assert_eq!(heard.unwrap_err().code, ErrorCode::Unimplemented, "{how}");
    }
}

/// A program that others have written hears of the books that come back with the client of its language, each
/// at once and in order, until the program stops.
#[tokio::test]
async fn whoever_watches_hears_of_each_book_that_comes_back() {
    for form in [Form::Together, Form::Apart] {
        let library = Library::open(form).await;
        let anna = format!("Bearer {}", library.token("anna"));
        let mut all = Vec::new();
        for (how, http, config) in configs(&library.books) {
            let config = config.with_default_header("authorization", &anna);
            let books = BooksServiceClient::new(http, config);
            for (asked, expected) in [
                (WatchReturnsRequest::default(), vec![NOVEL, RARE, NOVEL]),
                (
                    WatchReturnsRequest::default().with_book_id(RARE),
                    vec![RARE],
                ),
            ] {
                let heard = books.watch_returns(asked).await.unwrap();
                all.push((format!("{form:?} {how}"), heard, expected));
            }
        }
        for book in [NOVEL, RARE, NOVEL] {
            library.lend("ben", book).await;
            library.bring_back("ben", book).await;
        }
        for (how, heard, expected) in &mut all {
            for expected in expected {
                let told = timeout(SOON, heard.message::<WatchReturnsResponse>()).await;
                let told = told.expect("in time").unwrap().unwrap().to_owned_message();
                let returned = told.returned;
                assert!(returned.event_id.is_some(), "{how}");
                assert_eq!(returned.book.id.as_deref(), Some(*expected), "{how}");
            }
        }
        // Nobody has to hang up first.
        #[cfg(unix)]
        {
            let mut library = library;
            let program = if form == Form::Together {
                "library"
            } else {
                "books"
            };
            let ends = async {
                for (how, heard, _) in &mut all {
                    let end = timeout(SOON, heard.message::<WatchReturnsResponse>()).await;
                    let end = end.expect("in time").map(|one| one.is_some()).unwrap_err();
                    assert_eq!(end.code, ErrorCode::Unavailable, "{how}: {end}");
                }
            };
            let (how, ()) = tokio::join!(library.tell_to_stop(program), ends);
            assert!(how.success(), "{form:?}");
        }
    }
}
