//! What stands in one field of an input, for an extension whose option names that field.

use buffa::{
    DecodeContext, DecodeError, UnknownField, UnknownFields,
    bytes::{Buf as _, Bytes},
    encoding::{Tag, decode_unknown_field, skip_field},
    extension::{ExtensionCodec, codecs},
};
use buffa_descriptor::{
    FieldDescriptor, FieldKind, ScalarType, SingularKind, features::FieldPresence,
};
use connectrpc::{ConnectError, Payload};

/// Gives an input as proto writes it, in whatever form it has come.
pub(crate) type Written = fn(&Payload) -> Result<Bytes, ConnectError>;

/// A field of an input that holds one text or one whole number, such as the number of the book that
/// is lent. [`Method::input_field`](crate::Method::input_field) gives it.
#[derive(Clone, Copy, Debug)]
pub struct InputField {
    number: u32,
    kind: ScalarType,
    /// Whether nobody can tell an empty text or a zero from nothing: proto leaves both out.
    empty_is_nothing: bool,
    written: Written,
}

impl InputField {
    /// Nothing, when the field may hold more than one, or something else. The caller looks whether it
    /// stands in a oneof.
    pub(crate) fn of(field: &FieldDescriptor, written: Written) -> Option<Self> {
        let FieldKind::Singular(SingularKind::Scalar(kind)) = field.kind() else {
            return None;
        };
        let is_known = !matches!(
            kind,
            ScalarType::Bool | ScalarType::Bytes | ScalarType::Double | ScalarType::Float
        );
        is_known.then(|| Self {
            number: field.number(),
            kind,
            empty_is_nothing: field.presence() == FieldPresence::Implicit,
            written,
        })
    }

    /// What stands in it, a number as its digits, and `None` when nothing does. The input is that of
    /// the method, as an `intercept_unary` has it: `request.payload`. It is the same that the logic
    /// reads there.
    ///
    /// # Errors
    ///
    /// When the input cannot be read. [`InputCheck`](crate::InputCheck) has refused such a one before,
    /// where it stands further outside.
    pub fn text(&self, input: &Payload) -> Result<Option<String>, ConnectError> {
        let said = self.last_in((self.written)(input)?).map_err(|error| {
            ConnectError::invalid_argument("The input cannot be read.").with_source(error)
        })?;
        Ok(match self.kind {
            ScalarType::String => self.read::<codecs::StringCodec, _>(&said),
            ScalarType::Int32 => self.read::<codecs::Int32, _>(&said),
            ScalarType::Int64 => self.read::<codecs::Int64, _>(&said),
            ScalarType::Uint32 => self.read::<codecs::Uint32, _>(&said),
            ScalarType::Uint64 => self.read::<codecs::Uint64, _>(&said),
            ScalarType::Sint32 => self.read::<codecs::Sint32, _>(&said),
            ScalarType::Sint64 => self.read::<codecs::Sint64, _>(&said),
            ScalarType::Fixed32 => self.read::<codecs::Fixed32, _>(&said),
            ScalarType::Fixed64 => self.read::<codecs::Fixed64, _>(&said),
            ScalarType::Sfixed32 => self.read::<codecs::Sfixed32, _>(&said),
            ScalarType::Sfixed64 => self.read::<codecs::Sfixed64, _>(&said),
            // Such a field is none of these.
            ScalarType::Bool | ScalarType::Bytes | ScalarType::Double | ScalarType::Float => None,
        })
    }

    /// The field may stand there more than once, and then the last one counts, as for whoever reads the
    /// whole message. The others are passed over and take no memory.
    fn last_in(&self, mut written: Bytes) -> Result<UnknownFields, DecodeError> {
        let mut last: Option<UnknownField> = None;
        while written.has_remaining() {
            let tag = Tag::decode(&mut written)?;
            if tag.field_number() == self.number {
                let one = std::cell::Cell::new(1);
                let context = DecodeContext::new(buffa::RECURSION_LIMIT, &one);
                last = Some(decode_unknown_field(tag, &mut written, context)?);
            } else {
                skip_field(tag, &mut written)?;
            }
        }
        let mut said = UnknownFields::new();
        if let Some(last) = last {
            said.push(last);
        }
        Ok(said)
    }

    fn read<Codec, Value>(&self, said: &UnknownFields) -> Option<String>
    where
        Codec: ExtensionCodec<Output = Option<Value>>,
        Value: Default + PartialEq + ToString,
    {
        let value = Codec::decode(self.number, said)?;
        let is_nothing = self.empty_is_nothing && value == Value::default();
        (!is_nothing).then(|| value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use connectrpc::CodecFormat;

    use super::*;

    fn text(kind: ScalarType, empty_is_nothing: bool, written: &'static [u8]) -> Option<String> {
        let field = InputField {
            number: 2,
            kind,
            empty_is_nothing,
            written: Payload::encoded,
        };
        let input = Payload::new(Bytes::from_static(written), CodecFormat::Proto);
        field.text(&input).unwrap()
    }

    #[test]
    fn a_text_or_a_whole_number_is_read_as_proto_has_it() {
        const LONGEST: &[u8] = b"\x10\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01";
        // Another field stands before it and behind it.
        const TEXT: &[u8] = b"\x0a\x01x\x12\x04emma\x1a\x03\x12\x01y";
        assert_eq!(text(ScalarType::String, false, TEXT).unwrap(), "emma");
        for (kind, written, said) in [
            (ScalarType::Int32, b"\x10\x11".as_slice(), "17"),
            (ScalarType::Int32, LONGEST, "-1"),
            (ScalarType::Int64, LONGEST, "-1"),
            (ScalarType::Uint32, b"\x10\x11", "17"),
            (ScalarType::Uint64, LONGEST, "18446744073709551615"),
            (ScalarType::Sint32, b"\x10\x21", "-17"),
            (ScalarType::Sint64, b"\x10\x22", "17"),
            (ScalarType::Fixed32, b"\x15\x11\0\0\0", "17"),
            (ScalarType::Fixed64, b"\x11\x11\0\0\0\0\0\0\0", "17"),
            (ScalarType::Sfixed32, b"\x15\xff\xff\xff\xff", "-1"),
            (
                ScalarType::Sfixed64,
                b"\x11\xff\xff\xff\xff\xff\xff\xff\xff",
                "-1",
            ),
        ] {
            assert_eq!(
                text(kind, false, written).as_deref(),
                Some(said),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn of_two_the_last_one_counts() {
        // One that is no text takes nothing back: nobody could read such an input.
        const NO_TEXT: &[u8] = b"\x12\x04emma\x12\x01\xff";
        const TWICE: &[u8] = b"\x12\x04emma\x12\x07dracula";
        assert_eq!(text(ScalarType::String, false, TWICE).unwrap(), "dracula");
        assert_eq!(text(ScalarType::String, false, NO_TEXT), None);
    }

    #[test]
    fn nothing_is_told_from_an_empty_text_and_from_a_zero_where_proto_does() {
        assert_eq!(text(ScalarType::String, false, b"\x0a\x01x"), None);
        assert_eq!(text(ScalarType::String, false, b"\x12\0").unwrap(), "");
        assert_eq!(text(ScalarType::String, true, b"\x12\0"), None);
        assert_eq!(text(ScalarType::Int64, false, b"\x10\0").unwrap(), "0");
        assert_eq!(text(ScalarType::Int64, true, b"\x10\0"), None);
    }

    #[test]
    fn an_input_that_nobody_can_read_is_an_error() {
        let field = InputField {
            number: 2,
            kind: ScalarType::String,
            empty_is_nothing: false,
            written: Payload::encoded,
        };
        let input = Payload::new(Bytes::from_static(b"\x12\x09emma"), CodecFormat::Proto);
        assert!(field.text(&input).is_err());
    }
}
