//! Strangers who hold a connection and leave the next step to the program. None of them signs in,
//! and none ever closes it.

use std::net::SocketAddr;

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};

/// A method that is open to everybody.
const FIND_BOOKS: &str = "/library.books.v1.BooksService/FindBooks";

/// The frames of HTTP/2 that are needed here.
pub const DATA: u8 = 0;
const HEADERS: u8 = 1;
pub const SETTINGS: u8 = 4;
const PING: u8 = 6;

pub struct Stranger {
    pub who: &'static str,
    says: Vec<u8>,
    /// Shows that they are still there, as every client of HTTP/2 does by itself.
    answers_pings: bool,
    /// Lets the program send the head of an answer, and nothing of what it says.
    leaves_the_answer: bool,
}

/// One of each kind.
pub fn strangers() -> [Stranger; 6] {
    // Of an answer they take 0 bytes.
    let nothing_is_taken = frame(SETTINGS, 0, 0, &[0, 4, 0, 0, 0, 0]);
    let whole = [head_of_a_call(FIND_BOOKS), frame(DATA, 1, 1, b"{}")].concat();
    let silent = |who, says: Vec<u8>| Stranger {
        who,
        says,
        answers_pings: false,
        leaves_the_answer: false,
    };
    [
        silent("says nothing", Vec::new()),
        silent(
            "half of a head",
            b"GET /health/live HTTP/1.1\r\nhost: x\r\n".into(),
        ),
        half_of_a_call("half of a call", FIND_BOOKS),
        silent("no more than a greeting", greeting(&[])),
        Stranger {
            answers_pings: true,
            ..silent(
                "half of a call over HTTP/2",
                greeting(&head_of_a_call(FIND_BOOKS)),
            )
        },
        Stranger {
            answers_pings: true,
            leaves_the_answer: true,
            ..silent(
                "takes no answer",
                greeting(&[nothing_is_taken, whole].concat()),
            )
        },
    ]
}

/// Whoever begins to call what is at this path.
pub fn half_of_a_call(who: &'static str, path: &str) -> Stranger {
    let says = format!(
        "POST {path} HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\n\
         content-length: 100\r\n\r\n{{"
    );
    Stranger {
        who,
        says: says.into(),
        answers_pings: false,
        leaves_the_answer: false,
    }
}

impl Stranger {
    /// Comes to the program.
    pub async fn come(self, address: SocketAddr) -> Staying {
        let mut connection = TcpStream::connect(address).await.unwrap();
        connection.write_all(&self.says).await.unwrap();
        Staying {
            stranger: self,
            connection,
        }
    }
}

/// One who has come.
pub struct Staying {
    stranger: Stranger,
    connection: TcpStream,
}

impl Staying {
    /// Stays until the program ends the connection.
    pub async fn stay(mut self) {
        let (mut kinds, mut unread) = (Vec::new(), Vec::new());
        // It may be ended with an error too.
        while let Ok(1..) = self.connection.read_buf(&mut unread).await {
            if !self.stranger.answers_pings {
                continue;
            }
            while let Some((head, rest)) = unread.split_first_chunk::<9>() {
                let length = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
                let Some((said, rest)) = rest.split_at_checked(length) else {
                    break;
                };
                let (kind, flags) = (head[3], head[4]);
                kinds.push(kind);
                if kind == PING && flags == 0 {
                    // The program may have ended the connection meanwhile.
                    let _ = self.connection.write_all(&frame(PING, 1, 0, said)).await;
                }
                unread = rest.to_vec();
            }
        }
        if self.stranger.leaves_the_answer {
            let is_left = kinds.contains(&HEADERS) && !kinds.contains(&DATA);
            assert!(is_left, "{kinds:?}");
        }
    }
}

/// How a client of HTTP/2 begins, and what it says after that.
pub fn greeting(then: &[u8]) -> Vec<u8> {
    let begin = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    [begin, &*frame(SETTINGS, 0, 0, &[]), then].concat()
}

pub fn frame(kind: u8, flags: u8, stream: u32, said: &[u8]) -> Vec<u8> {
    let length = u32::try_from(said.len()).unwrap().to_be_bytes();
    let head = [length[1], length[2], length[3], kind, flags];
    [&head, &stream.to_be_bytes()[..], said].concat()
}

/// `POST` to this path, with JSON. The names stand in the table that HTTP/2 has for them.
pub fn head_of_a_call(path: &str) -> Vec<u8> {
    let text = |text: &str| [&[u8::try_from(text.len()).unwrap()], text.as_bytes()].concat();
    let (path, form) = (text(path), text("application/json"));
    let fields: [&[u8]; 6] = [
        &[0x83, 0x86, 0x04],
        &path,
        &[0x01],
        &text("x"),
        &[0x0f, 0x10],
        &form,
    ];
    frame(HEADERS, 4, 1, &fields.concat())
}
