//! The limits that a contract sets for the fields. [`InputCheck`] holds the input against them, where
//! the program puts it. The answer is held against them always, next to the logic, so nobody gets
//! one that breaks the contract, and the work can still be undone.
//!
//! What lies there as proto is checked as it lies, without taking a copy of it. JSON is unpacked
//! for the check.

use std::{borrow::Cow, fmt, sync::Arc};

use buffa::{
    DecodeOptions, HasMessageView, Message as _, MessageName as _, ViewReborrow, bytes::Bytes,
    view::OwnedView,
};
use connectrpc::{
    CodecFormat, ConnectError, ErrorDetail, Interceptor, JsonDeserialize, JsonSerialize, Next,
    Payload, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use protovalidate_buffa::{
    FieldPath, Subscript, Validate, ValidationError, Violation, proto::Violations,
};
use tracing::error;

use crate::{Extension, Method, Rpc, input::Written, weight};

/// The limits of a method: those of its input and those of its answer.
#[derive(Clone, Copy)]
pub struct Limits {
    pub(crate) path: &'static str,
    /// The input as proto, for whoever wants one field of it.
    pub(crate) written: Written,
    input: Check,
    answer: Check,
    /// Whether the parts of an input take more than so many bytes in the memory, and those of an
    /// answer.
    pub(crate) input_exceeds: Weigh,
    pub(crate) answer_exceeds: Weigh,
}

type Check = fn(&Payload) -> Result<(), Broken>;
type Weigh = fn(&Payload, usize) -> bool;

enum Broken {
    /// It is no such message at all.
    Unreadable(ConnectError),
    Limit(ValidationError),
}

impl Limits {
    /// The limits of this method.
    #[must_use]
    pub const fn of<Method: Rpc>() -> Self
    where
        Method::Input: HasMessageView + JsonSerialize + JsonDeserialize + Validate + 'static,
        <Method::Input as HasMessageView>::View<'static>: ViewReborrow,
        for<'a> <<Method::Input as HasMessageView>::View<'static> as ViewReborrow>::Reborrowed<'a>:
            Validate,
        Method::Answer: HasMessageView + JsonSerialize + JsonDeserialize + Validate + 'static,
        <Method::Answer as HasMessageView>::View<'static>: ViewReborrow,
        for<'a> <<Method::Answer as HasMessageView>::View<'static> as ViewReborrow>::Reborrowed<'a>:
            Validate,
    {
        Self {
            path: Method::SPEC.procedure,
            written: written::<Method::Input>,
            input: check::<Method::Input>,
            answer: check_own::<Method::Answer>,
            input_exceeds: exceeds::<Method::Input>,
            answer_exceeds: exceeds::<Method::Answer>,
        }
    }
}

impl fmt::Debug for Limits {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Limits").field(&self.path).finish()
    }
}

fn written<Message>(payload: &Payload) -> Result<Bytes, ConnectError>
where
    Message: buffa::Message + JsonSerialize + JsonDeserialize + 'static,
{
    if payload.format() == CodecFormat::Proto {
        return payload.encoded();
    }
    Ok(payload.message::<Message>()?.encode_to_bytes())
}

fn exceeds<Message>(payload: &Payload, most: usize) -> bool
where
    Message: HasMessageView + JsonDeserialize,
{
    if payload.format() == CodecFormat::Proto {
        weight::proto_exceeds::<Message::View<'static>>(payload.bytes(), most)
    } else {
        weight::json_exceeds::<Message>(payload.bytes(), most)
    }
}

fn check<Message>(payload: &Payload) -> Result<(), Broken>
where
    Message: HasMessageView + JsonSerialize + JsonDeserialize + Validate + 'static,
    Message::View<'static>: ViewReborrow,
    for<'a> <Message::View<'static> as ViewReborrow>::Reborrowed<'a>: Validate,
{
    let checked = if payload.format() == CodecFormat::Proto {
        let view = payload.view::<Message::View<'static>>();
        view.map_err(Broken::Unreadable)?.reborrow().validate()
    } else {
        let message = payload.message::<Message>();
        message.map_err(Broken::Unreadable)?.validate()
    };
    checked.map_err(Broken::Limit)
}

/// The same for what this program has made, which may be as large as it likes. Those who get it have
/// limits of their own.
fn check_own<Message>(payload: &Payload) -> Result<(), Broken>
where
    Message: HasMessageView + JsonSerialize + JsonDeserialize + Validate + 'static,
    Message::View<'static>: ViewReborrow,
    for<'a> <Message::View<'static> as ViewReborrow>::Reborrowed<'a>: Validate,
{
    if payload.format() != CodecFormat::Proto {
        return check::<Message>(payload);
    }
    let any = DecodeOptions::new().with_element_memory_limit(usize::MAX);
    let bytes = payload.encoded().map_err(Broken::Unreadable)?;
    let view = OwnedView::<Message::View<'static>>::decode_with_options(bytes, &any);
    let view = view.map_err(|error| {
        let text = "What was made here cannot be read.";
        Broken::Unreadable(ConnectError::internal(text).with_source(error))
    })?;
    view.reborrow().validate().map_err(Broken::Limit)
}

fn method(request: &UnaryRequest) -> Result<Arc<Method>, ConnectError> {
    let method = request.ctx.extensions().get::<Arc<Method>>().cloned();
    method.ok_or_else(|| ConnectError::internal("The method is not known."))
}

/// The extension that refuses an input which breaks a limit of the contract. What stands further
/// inside in the list of the program sees only inputs that keep them all, and so does the logic,
/// unless an extension in between puts another one in its place. A wrong input is no line in the
/// log: its error names the fields and the rules, and [`log::Calls`](crate::log::Calls) can write
/// them.
#[derive(Clone, Copy, Debug, Default)]
pub struct InputCheck;

impl Extension for InputCheck {
    fn options(&self) -> &'static [&'static str] {
        &[
            "buf.validate.field",
            "buf.validate.message",
            "buf.validate.oneof",
        ]
    }
}

#[async_trait]
impl Interceptor for InputCheck {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let method = method(&request)?;
        match (method.limits.input)(&request.payload) {
            Ok(()) => next.run(request).await,
            Err(Broken::Unreadable(error)) => Err(error),
            Err(Broken::Limit(wrong)) if wrong.violations.is_empty() => {
                let why = rules(&wrong);
                error!(method = method.path, why, "an input cannot be checked");
                Err(ConnectError::internal("The input cannot be checked."))
            }
            Err(Broken::Limit(wrong)) => Err(wrong_input(wrong)),
        }
    }
}

/// Stands next to the logic.
pub(crate) struct AnswerCheck;

#[async_trait]
impl Interceptor for AnswerCheck {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let method = method(&request)?;
        let answer = next.run(request).await?;
        // Each of its answers would take as long to check as all the rest of its way.
        if method.streams() {
            return Ok(answer);
        }
        if let Err(broken) = (method.limits.answer)(&answer.body) {
            let why = match broken {
                Broken::Unreadable(error) => error.to_string(),
                Broken::Limit(wrong) => rules(&wrong),
            };
            error!(method = method.path, why, "an answer breaks the contract");
            return Err(ConnectError::internal("The answer breaks the contract."));
        }
        Ok(answer)
    }
}

/// Which fields of an input are wrong, and which rules they break. It goes along with the error and
/// never leaves the program.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct WrongFields(String);

pub(crate) fn wrong_fields(error: &ConnectError) -> Option<String> {
    let source = error.source_arc()?;
    let WrongFields(rules) = source.downcast_ref()?;
    Some(rules.clone())
}

/// So many bytes tell a caller what is wrong. Over gRPC all of it goes as headers, once as a text and
/// once more with the details, and many clients take no more than 8 KiB of them.
const TOLD: usize = 2048;

/// So many characters of a key of a map, and so many of what a rule says: both can come from whoever
/// calls, and be as long as they like.
const LONGEST: usize = 100;

fn wrong_input(mut wrong: ValidationError) -> ConnectError {
    let source = WrongFields(rules(&wrong));
    let all = wrong.violations.len();
    let (mut told, mut texts) = (Violations::default(), Vec::new());
    let mut room = TOLD;
    for mut one in wrong.violations.drain(..) {
        shorten(&mut one);
        let text = one_of(&one.field.to_string(), &one.message);
        let single = ValidationError {
            violations: vec![one],
            ..ValidationError::default()
        };
        let detail = single.to_proto();
        let size = text.len() + detail.encoded_len() as usize;
        if size > room && !texts.is_empty() {
            break;
        }
        room = room.saturating_sub(size);
        told.violations.extend(detail.violations);
        texts.push(text);
    }
    texts.extend(more(all, told.violations.len()));
    ConnectError::invalid_argument(texts.join("; "))
        .with_detail(ErrorDetail::from_message(Violations::FULL_NAME, &told))
        .with_source(source)
}

fn shorten(violation: &mut Violation) {
    let short = |text: &mut Cow<'static, str>| {
        if let Some((end, _)) = text.char_indices().nth(LONGEST) {
            *text = format!("{}…", &text[..end]).into();
        }
    };
    short(&mut violation.message);
    for element in &mut violation.field.elements {
        if let Some(Subscript::StringKey(key)) = &mut element.subscript {
            short(key);
        }
    }
}

/// So many of them stand in a line of the log, however many a caller breaks.
const LOGGED: usize = 10;

/// `books[2].title: string.max_len`. Never a value, and never the message of a rule: some of them
/// quote it.
fn rules(wrong: &ValidationError) -> String {
    if wrong.violations.is_empty() {
        let contract = wrong.compile_error.clone();
        return contract.unwrap_or_else(|| "a rule cannot be applied to it".to_owned());
    }
    let first = wrong.violations.iter().take(LOGGED);
    let rules = first.map(|one| one_of(&place(&one.field), &one.rule_id));
    rules
        .chain(more(wrong.violations.len(), LOGGED))
        .collect::<Vec<_>>()
        .join("; ")
}

fn more(all: usize, said: usize) -> Option<String> {
    (all > said).then(|| format!("and {} more", all - said))
}

/// A rule for the whole message has no field.
fn one_of(place: &str, what: &str) -> String {
    if place.is_empty() {
        what.to_owned()
    } else {
        format!("{place}: {what}")
    }
}

/// Where the field is, for the log: a key of a map comes from whoever calls, so it is left out.
fn place(path: &FieldPath) -> String {
    let names = path.elements.iter().map(|element| {
        let name = element.field_name.as_deref().unwrap_or_default();
        match &element.subscript {
            None => name.to_owned(),
            Some(Subscript::Index(index)) => format!("{name}[{index}]"),
            Some(_) => format!("{name}[…]"),
        }
    });
    names.collect::<Vec<_>>().join(".")
}

#[cfg(test)]
mod tests {
    use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
    use buffa::Message as _;
    use connectrpc::ErrorDetail;
    use protovalidate_buffa::{
        FieldPath, FieldPathElement, Subscript, ValidationError, Violation, proto::Violations,
    };

    use super::{LONGEST, TOLD, rules, wrong_fields, wrong_input};

    const PRIVATE: &str = "somebody@example.test";

    fn element(name: &'static str, subscript: Option<Subscript>) -> FieldPathElement {
        FieldPathElement {
            field_name: Some(name.into()),
            subscript,
            ..FieldPathElement::default()
        }
    }

    /// So many times that the title of a book is too long, in the shelves of whoever has this name.
    fn wrong(times: u64, name: &str) -> ValidationError {
        let shelves = Subscript::StringKey(name.to_owned().into());
        let one = |index| Violation {
            field: FieldPath {
                elements: vec![
                    element("shelves", Some(shelves.clone())),
                    element("books", Some(Subscript::Index(index))),
                    element("title", None),
                ],
            },
            rule: FieldPath {
                elements: vec![element("string", None), element("max_len", None)],
            },
            rule_id: "string.max_len".into(),
            message: format!("{name} is too long").into(),
            for_key: false,
        };
        ValidationError {
            violations: (0..times).map(one).collect(),
            ..ValidationError::default()
        }
    }

    fn decoded(detail: &ErrorDetail) -> Violations {
        let bytes = STANDARD_NO_PAD.decode(detail.value.as_deref().unwrap());
        Violations::decode_from_slice(&bytes.unwrap()).unwrap()
    }

    /// Whoever calls may read their own words again, and the log may not have them.
    #[test]
    fn the_log_learns_which_fields_are_wrong_and_nothing_that_stands_in_them() {
        let said = "shelves[…].books[0].title: string.max_len";
        assert_eq!(rules(&wrong(1, PRIVATE)), said);
        let error = wrong_input(wrong(1, PRIVATE));
        assert_eq!(wrong_fields(&error).as_deref(), Some(said));
        let told = format!("shelves[\"{PRIVATE}\"].books[0].title: {PRIVATE} is too long");
        assert_eq!(error.message, Some(told));

        let many = rules(&wrong(100, PRIVATE));
        assert!(!many.contains(PRIVATE), "{many}");
        assert_eq!(many.matches("string.max_len").count(), 10, "{many}");
        assert!(many.ends_with("; and 90 more"), "{many}");
        let whole = Violation {
            field: FieldPath::default(),
            ..wrong(1, "").violations.remove(0)
        };
        let whole = ValidationError {
            violations: vec![whole],
            ..ValidationError::default()
        };
        assert_eq!(
            rules(&whole),
            "string.max_len",
            "a rule for the whole message"
        );
    }

    /// Over gRPC an error that is larger than what a client takes for headers would not arrive at all.
    #[test]
    fn an_error_stays_small_whatever_a_caller_sends() {
        for (times, name) in [
            (100, PRIVATE),
            (100, &"ä".repeat(1024)),
            (1, &"ä".repeat(1024)),
        ] {
            let error = wrong_input(wrong(times, name));
            let text = error.message.clone().unwrap();
            let detail = &error.details[0];
            let told: Violations = decoded(detail);
            let size = text.len() + told.encoded_len() as usize;
            assert!(size < TOLD + 100, "{size}");
            let named = told.violations.len();
            assert!(
                named > 0 && text.matches("too long").count() <= named,
                "{text}"
            );
            let left = usize::try_from(times).unwrap() - named;
            assert_eq!(
                text.ends_with(&format!("; and {left} more")),
                left > 0,
                "{text}"
            );
            assert!(text.matches('ä').count() <= 2 * LONGEST * named, "{text}");
        }
    }
}
