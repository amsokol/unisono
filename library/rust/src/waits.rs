//! How long whoever calls waits, as each protocol says it in the head of a call.

use std::time::{Duration, Instant};

use connectrpc::Protocol;
use http::{HeaderMap, HeaderValue};

use crate::bounds::Bounds;

/// Until when they wait, from now on. The time begins with the head of the call, so that what an
/// extension waits for is a part of it.
pub(crate) fn until(headers: &HeaderMap, form: Protocol, bounds: &Bounds) -> Instant {
    let time = said(headers, form).unwrap_or(bounds.usually);
    Instant::now() + time.min(bounds.at_most)
}

/// What the header says. One that is not as the protocol has it says nothing.
pub(crate) fn said(headers: &HeaderMap, form: Protocol) -> Option<Duration> {
    let said = headers.get(form.timeout_header())?.to_str().ok()?;
    let number = |digits: &str, most: usize| {
        let is_one = (1..=most).contains(&digits.len());
        is_one.then(|| digits.parse::<u64>().ok()).flatten()
    };
    if form == Protocol::Connect {
        return number(said, 10).map(Duration::from_millis);
    }
    let (digits, unit) = said.split_at_checked(said.len().checked_sub(1)?)?;
    let number = number(digits, 8)?;
    match unit {
        "H" => Some(Duration::from_secs(number * 3600)),
        "M" => Some(Duration::from_secs(number * 60)),
        "S" => Some(Duration::from_secs(number)),
        "m" => Some(Duration::from_millis(number)),
        "u" => Some(Duration::from_micros(number)),
        "n" => Some(Duration::from_nanos(number)),
        _ => None,
    }
}

/// Writes into the header how much of the time is left.
pub(crate) fn say_left(headers: &mut HeaderMap, form: Protocol, until: Instant) {
    let left = until.saturating_duration_since(Instant::now());
    let milliseconds = left.as_millis();
    let left = match form {
        // It has no more than ten digits, which are 115 days.
        Protocol::Connect => milliseconds.min(9_999_999_999).to_string(),
        // gRPC has no more than eight.
        _ if milliseconds < 100_000_000 => format!("{milliseconds}m"),
        _ => format!("{}S", left.as_secs().min(99_999_999)),
    };
    if let Ok(left) = HeaderValue::from_str(&left) {
        headers.insert(form.timeout_header(), left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(form: Protocol, time: &'static str) -> HeaderMap {
        let time = HeaderValue::from_static(time);
        HeaderMap::from_iter([(form.timeout_header().parse().unwrap(), time)])
    }

    #[test]
    fn each_protocol_says_the_time_in_its_own_way() {
        const CONNECT: Protocol = Protocol::Connect;
        let seconds = |seconds| Some(Duration::from_secs(seconds));
        for (form, time, is) in [
            (CONNECT, "1500", Some(Duration::from_millis(1500))),
            (
                CONNECT,
                "9999999999",
                seconds(9_999_999).map(|all| all + Duration::from_millis(999)),
            ),
            (CONNECT, "10000000000", None),
            (CONNECT, "", None),
            (CONNECT, "-1", None),
            (CONNECT, "soon", None),
            (Protocol::Grpc, "2H", seconds(7200)),
            (Protocol::Grpc, "3M", seconds(180)),
            (Protocol::GrpcWeb, "4S", seconds(4)),
            (
                Protocol::GrpcWeb,
                "1500m",
                Some(Duration::from_millis(1500)),
            ),
            (Protocol::Grpc, "7u", Some(Duration::from_micros(7))),
            (Protocol::Grpc, "8n", Some(Duration::from_nanos(8))),
            (Protocol::Grpc, "99999999H", seconds(99_999_999 * 3600)),
            (Protocol::Grpc, "100000000n", None),
            (Protocol::Grpc, "S", None),
            (Protocol::Grpc, "5", None),
            (Protocol::Grpc, "5h", None),
            (Protocol::Grpc, "", None),
        ] {
            assert_eq!(said(&headers(form, time), form), is, "{form:?} {time}");
        }
        // Text that is not ASCII is no reason to break.
        let odd = HeaderMap::from_iter([(
            "grpc-timeout".parse().unwrap(),
            HeaderValue::from_bytes("5é".as_bytes()).unwrap(),
        )]);
        assert_eq!(said(&odd, Protocol::Grpc), None);
    }

    #[test]
    fn what_is_left_is_read_as_it_was_written() {
        let hours = Duration::from_hours;
        for form in [Protocol::Connect, Protocol::Grpc, Protocol::GrpcWeb] {
            for time in [
                Duration::ZERO,
                Duration::from_secs(30),
                hours(27),
                hours(28),
                hours(100 * 24),
            ] {
                let mut headers = headers(form, "1");
                say_left(&mut headers, form, Instant::now() + time);
                let left = said(&headers, form).unwrap();
                assert!(left <= time, "{form:?}: {left:?} of {time:?}");
                assert!(
                    left + Duration::from_secs(2) > time,
                    "{form:?}: {left:?} of {time:?}"
                );
                assert_eq!(headers.len(), 1, "{form:?}");
            }
        }
    }
}
