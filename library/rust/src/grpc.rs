//! The calls to a neighbour over gRPC.

use std::time::Instant;

use axum::body::Bytes;
use connectrpc::{
    ConnectError, Protocol,
    client::{ClientBody, ClientTransport as _, full_body},
    envelope::{Envelope, HEADER_SIZE},
};
use http::{
    HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode,
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, TE},
};
use http_body::Frame;
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};

use crate::{
    connections::{Body, Connections},
    follow::{SAYS_THE_END, of_grpc},
    neighbour::code,
    waits,
};

const ENCODING: HeaderName = HeaderName::from_static("grpc-encoding");
pub(crate) const ACCEPTS: HeaderName = HeaderName::from_static("grpc-accept-encoding");
/// What Connect says of the messages of a stream. Of a single one HTTP says it.
pub(crate) const ENCODING_OF_A_STREAM: HeaderName =
    HeaderName::from_static("connect-content-encoding");
pub(crate) const ACCEPTS_IN_A_STREAM: HeaderName =
    HeaderName::from_static("connect-accept-encoding");

/// Carries the calls of a client of Connect over gRPC. That of connect-rust for gRPC makes some
/// errors by itself, such as that of an answer that is too large, and nobody could tell them from
/// those of the logic.
#[derive(Clone)]
pub(crate) struct OverGrpc {
    below: Connections,
    /// The most bytes that the message of an answer may have.
    largest: usize,
}

impl OverGrpc {
    pub(crate) const fn new(below: Connections, largest: usize) -> Self {
        Self { below, largest }
    }

    pub(crate) async fn send(
        self,
        request: Request<ClientBody>,
    ) -> Result<Response<Body>, ConnectError> {
        let form = request
            .headers()
            .get(CONTENT_TYPE)
            .map(HeaderValue::as_bytes);
        let (form, over_grpc) = match form {
            Some(b"application/proto") => ("application/proto", "application/grpc+proto"),
            Some(b"application/json") => ("application/json", "application/grpc+json"),
            Some(b"application/connect+proto") => return self.stream(request).await,
            // The program has given its client another form than the neighbour had for it.
            _ => return self.below.send(request).await,
        };
        let (mut parts, body) = request.into_parts();
        let message = packed(&mut parts.headers, body.collect().await?.to_bytes())?;
        goes_over_grpc(&mut parts.headers, over_grpc);
        let request = Request::from_parts(parts, full_body(message));

        let (mut parts, body) = self.below.send(request).await?.into_parts();
        let (message, trailers) = match read(parts.status, &parts.headers, body, self.largest).await
        {
            Ok(answer) => answer,
            Err(error) => return Err(error.with_headers(parts.headers)),
        };
        // So a client of Connect finds them.
        for (name, value) in &trailers {
            if let Ok(name) = HeaderName::try_from(format!("trailer-{name}")) {
                parts.headers.append(name, value.clone());
            }
        }
        let encoding = parts.headers.remove(ENCODING);
        if let Some(encoding) = encoding.filter(|_| message.is_compressed()) {
            parts.headers.insert(CONTENT_ENCODING, encoding);
        }
        parts.headers.remove(CONTENT_LENGTH);
        parts
            .headers
            .insert(CONTENT_TYPE, HeaderValue::from_static(form));
        let body = Full::new(message.data).map_err(Into::into).boxed_unsync();
        Ok(Response::from_parts(parts, body))
    }

    /// Carries a call whose answers are a stream. Each message looks the same in both, and only the last
    /// word of it is another one.
    async fn stream(self, request: Request<ClientBody>) -> Result<Response<Body>, ConnectError> {
        let (mut parts, body) = request.into_parts();
        for (of_connect, of_grpc) in [
            (ENCODING_OF_A_STREAM, ENCODING),
            (ACCEPTS_IN_A_STREAM, ACCEPTS),
        ] {
            if let Some(said) = parts.headers.remove(of_connect) {
                parts.headers.insert(of_grpc, said);
            }
        }
        goes_over_grpc(&mut parts.headers, "application/grpc+proto");
        let request = Request::from_parts(parts, body);

        let (mut parts, body) = self.below.send(request).await?.into_parts();
        if parts.status == StatusCode::OK {
            let said = HeaderValue::from_static("application/connect+proto");
            parts.headers.insert(CONTENT_TYPE, said);
        }
        if let Some(encoding) = parts.headers.remove(ENCODING) {
            parts.headers.insert(ENCODING_OF_A_STREAM, encoding);
        }
        // It stands in the head when nothing else comes.
        let body = if of_grpc(&parts.headers).is_some() {
            Full::new(last_word(&parts.headers))
                .map_err(Into::into)
                .boxed_unsync()
        } else {
            let last = |frame: Frame<Bytes>| match frame.into_trailers() {
                Ok(trailers) => Frame::data(last_word(&trailers)),
                Err(frame) => frame,
            };
            body.map_frame(last).boxed_unsync()
        };
        Ok(Response::from_parts(parts, body))
    }
}

/// How a stream ends, as Connect says it: <https://connectrpc.com/docs/protocol/#error-end-stream>.
fn last_word(said: &HeaderMap) -> Bytes {
    let end = of_grpc(said).unwrap_or_else(|| Err(no_end()));
    let error = end.err().map(serde_json::to_value);
    let mut last = serde_json::Map::new();
    if let Some(Ok(error)) = error {
        last.insert("error".to_owned(), error);
    }
    Envelope::end_stream(serde_json::Value::from(last).to_string().into()).encode()
}

fn no_end() -> ConnectError {
    ConnectError::internal("The answer does not say how the call has ended.")
}

/// Says in the head of a call what every one over gRPC says, in place of what one over Connect does.
fn goes_over_grpc(headers: &mut HeaderMap, form: &'static str) {
    if let Some(time) = waits::said(headers, Protocol::Connect) {
        waits::say_left(headers, Protocol::Grpc, Instant::now() + time);
    }
    for of_connect in [
        Protocol::Connect.timeout_header(),
        "connect-protocol-version",
        CONTENT_LENGTH.as_str(),
    ] {
        headers.remove(of_connect);
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(form));
    headers.insert(TE, HeaderValue::from_static("trailers"));
}

/// The message as gRPC has it, and the headers that say it.
fn packed(headers: &mut HeaderMap, message: Bytes) -> Result<Bytes, ConnectError> {
    if u32::try_from(message.len()).is_err() {
        let error = "Over gRPC no message is larger than 4 GiB.";
        return Err(ConnectError::resource_exhausted(error));
    }
    if let Some(accepts) = headers.remove(ACCEPT_ENCODING) {
        headers.insert(ACCEPTS, accepts);
    }
    let Some(encoding) = headers.remove(CONTENT_ENCODING) else {
        return Ok(Envelope::data(message).encode());
    };
    headers.insert(ENCODING, encoding);
    Ok(Envelope::compressed(message).encode())
}

/// The message of an answer and what its trailers say beside the end of the call, or the error.
async fn read(
    status: StatusCode,
    head: &HeaderMap,
    body: Body,
    largest: usize,
) -> Result<(Envelope, HeaderMap), ConnectError> {
    let body = Limited::new(body, largest.saturating_add(HEADER_SIZE)).boxed_unsync();
    let body = match body.collect().await {
        Ok(body) => body,
        // It is an answer of somebody else, such as a proxy.
        Err(_) if status != StatusCode::OK => return Err(ConnectError::new(code(status), "")),
        Err(error) if error.is::<LengthLimitError>() => {
            let error = "The answer is larger than the program takes.";
            return Err(ConnectError::resource_exhausted(error));
        }
        Err(error) => {
            return Err(ConnectError::unavailable("The answer broke off.").with_source(error));
        }
    };
    let mut trailers = body.trailers().cloned().unwrap_or_default();
    // It stands in the head when nothing else comes.
    let end = of_grpc(&trailers).or_else(|| of_grpc(head));
    for name in SAYS_THE_END {
        trailers.remove(name);
    }
    match end {
        Some(Err(error)) => return Err(error.with_trailers(trailers)),
        _ if status != StatusCode::OK => return Err(ConnectError::new(code(status), "")),
        Some(Ok(())) => {}
        None => return Err(no_end()),
    }
    let mut body = body.to_bytes();
    match Envelope::decode_bytes_with_limit(&mut body, largest)? {
        Some(message) if message.is_compressed() && !head.contains_key(ENCODING) => Err(
            ConnectError::internal("The answer does not say how it is compressed."),
        ),
        Some(message) if body.is_empty() => Ok((message, trailers)),
        _ => Err(ConnectError::internal("The answer is not one message.")),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Bytes;
    use connectrpc::ErrorCode;
    use futures_util::stream;
    use http_body_util::StreamBody;

    use super::*;
    use crate::connections::Broken;

    fn headers(said: &[(&'static str, &str)]) -> HeaderMap {
        let said = said.iter().map(|&(name, value)| {
            let value = HeaderValue::from_str(value).unwrap();
            (HeaderName::from_static(name), value)
        });
        said.collect()
    }

    /// Else whoever subscribes would take it for the last word, and never ask again.
    #[test]
    fn a_stream_says_how_it_ends() {
        for (trailers, expected) in [
            (&[("grpc-status", "0"), ("x-more", "1")][..], "{}"),
            (
                &[("grpc-status", "5")],
                r#"{"error":{"code":"not_found","message":""}}"#,
            ),
            (
                &[("x-more", "1")],
                r#"{"error":{"code":"internal","message":"The answer does not say how the call has ended."}}"#,
            ),
        ] {
            let said = last_word(&headers(trailers));
            assert_eq!(said[0], 2, "{trailers:?}");
            assert_eq!(said[5..], *expected.as_bytes(), "{trailers:?}");
        }
    }

    #[tokio::test]
    async fn an_answer_is_one_message_and_its_end() {
        const MESSAGE: &[u8] = b"\0\0\0\0\x02ab";
        const PACKED: &[u8] = b"\x01\0\0\0\x02ab";
        const GOOD: &[(&str, &str)] = &[("grpc-status", "0"), ("x-more", "1")];
        const BAD: &[(&str, &str)] = &[("grpc-status", "5"), ("x-more", "1")];
        const GZIP: &[(&str, &str)] = &[("grpc-encoding", "gzip")];
        let twice = [MESSAGE, MESSAGE].concat();
        for (status, head, body, trailers, expected) in [
            (200, &[][..], MESSAGE, GOOD, Ok(false)),
            (200, GZIP, PACKED, GOOD, Ok(true)),
            (200, GZIP, MESSAGE, GOOD, Ok(false)),
            (200, &[], PACKED, GOOD, Err(ErrorCode::Internal)),
            (200, &[], b"", GOOD, Err(ErrorCode::Internal)),
            (200, &[], &MESSAGE[..6], GOOD, Err(ErrorCode::Internal)),
            (200, &[], &twice, GOOD, Err(ErrorCode::Internal)),
            (200, &[], MESSAGE, &[], Err(ErrorCode::Internal)),
            // The end counts, whatever came before it.
            (200, &[], MESSAGE, BAD, Err(ErrorCode::NotFound)),
            (200, BAD, b"", &[], Err(ErrorCode::NotFound)),
            (503, BAD, b"", &[], Err(ErrorCode::NotFound)),
            (
                200,
                &[],
                b"\0\0\0\0\x0babcdefghijk",
                GOOD,
                Err(ErrorCode::ResourceExhausted),
            ),
            (200, &[], b"\0\0\0\0\x0aabcdefghij", GOOD, Ok(false)),
            // A proxy answers in its own way.
            (503, &[], b"<html>", &[], Err(ErrorCode::Unavailable)),
            (503, &[], &[b'x'; 100], &[], Err(ErrorCode::Unavailable)),
            (503, &[], MESSAGE, GOOD, Err(ErrorCode::Unavailable)),
            (401, &[], b"", &[], Err(ErrorCode::Unauthenticated)),
        ] {
            let body = Full::new(Bytes::copy_from_slice(body));
            let trailers = (!trailers.is_empty()).then(|| Ok(headers(trailers)));
            let body = body.with_trailers(async { trailers });
            let body = body.map_err(|never| match never {}).boxed_unsync();
            let status = StatusCode::from_u16(status).unwrap();
            let answer = read(status, &headers(head), body, 10).await;
            let more = match &answer {
                Ok((_, trailers)) => trailers,
                Err(error) => error.trailers(),
            };
            let which = format!("{status} {head:?} {expected:?}");
            assert!(
                more.is_empty() || *more == headers(&[("x-more", "1")]),
                "{which}"
            );
            let is_packed = answer.map(|(message, _)| message.is_compressed());
            assert_eq!(is_packed.map_err(|error| error.code), expected, "{which}");
        }
    }

    #[tokio::test]
    async fn an_answer_that_breaks_off_is_no_answer() {
        for (status, code) in [
            (200, ErrorCode::Unavailable),
            (404, ErrorCode::Unimplemented),
        ] {
            let begun = Ok(Frame::data(Bytes::from_static(b"\0\0\0\0\x02a")));
            let breaks = Err(Broken::from("gone"));
            let body = StreamBody::new(stream::iter([begun, breaks])).boxed_unsync();
            let status = StatusCode::from_u16(status).unwrap();
            let error = read(status, &HeaderMap::new(), body, 10).await.unwrap_err();
            assert_eq!(error.code, code);
        }
    }

    #[test]
    fn a_call_says_over_grpc_what_it_says_over_connect() {
        let mut head = headers(&[
            ("accept-encoding", "gzip"),
            ("connect-protocol-version", "1"),
            ("connect-timeout-ms", "0"),
            ("content-encoding", "gzip"),
            ("content-length", "2"),
            ("x-more", "1"),
        ]);
        let message = packed(&mut head, Bytes::from_static(b"ab")).unwrap();
        assert_eq!(message, b"\x01\0\0\0\x02ab".as_slice());
        goes_over_grpc(&mut head, "application/grpc+proto");
        let expected = [
            ("content-type", "application/grpc+proto"),
            ("grpc-accept-encoding", "gzip"),
            ("grpc-encoding", "gzip"),
            ("grpc-timeout", "0m"),
            ("te", "trailers"),
            ("x-more", "1"),
        ];
        assert_eq!(head, headers(&expected));
        let mut head = HeaderMap::new();
        let message = packed(&mut head, Bytes::from_static(b"ab")).unwrap();
        assert_eq!(message, b"\0\0\0\0\x02ab".as_slice());
        assert!(head.is_empty(), "{head:?}");
    }
}
