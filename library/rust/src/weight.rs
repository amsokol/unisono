//! Tells of a message in JSON, while it is read, how much of the memory its parts take. An empty
//! message in a list has three bytes on its way, and in the memory as many as any other of its kind.
//! buffa counts them when it reads proto, and nothing counts them in JSON.
//!
//! What is counted is what buffa counts: the place that each element of a list and each entry of a
//! map takes. Beside it each message counts that lies alone, and each list and map, because they have
//! a place of their own, and a map the room that comes with its first entry. A text takes as much as
//! it has on its way.

use std::{cell::Cell, fmt};

use buffa::{DecodeError, DecodeOptions, MessageView, bytes::Bytes, view::OwnedView};
use connectrpc::ConnectError;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor},
    forward_to_deserialize_any,
};

/// A message of so many bytes takes little in the memory, whatever is in it.
const LIGHT: usize = 16 * 1024;

/// What whoever sends such a message hears.
pub(crate) fn too_heavy() -> ConnectError {
    ConnectError::resource_exhausted("The message has too many small parts.")
}

/// Whether the parts of a message in proto take more than so many bytes when it is read.
pub(crate) fn proto_exceeds<View: MessageView<'static>>(message: &Bytes, most: usize) -> bool {
    if message.len() <= LIGHT {
        return false;
    }
    let options = DecodeOptions::new().with_element_memory_limit(most);
    let read = OwnedView::<View>::decode_with_options(message.clone(), &options);
    // Whoever reads it says what else is wrong with it.
    matches!(read, Err(DecodeError::ElementMemoryLimitExceeded))
}

/// The same for one in JSON. It is read, and what is read is thrown away: connect-rust takes nothing
/// but the bytes.
pub(crate) fn json_exceeds<'text, Message: Deserialize<'text>>(
    message: &'text [u8],
    most: usize,
) -> bool {
    if message.len() <= LIGHT {
        return false;
    }
    let scales = Scales(Cell::new(Some(most)));
    let mut text = serde_json::Deserializer::from_slice(message);
    // Whoever reads it says what else is wrong with it.
    let _ = Message::deserialize(On {
        part: &mut text,
        scales: &scales,
        lies_alone: true,
        has_entries: false,
    });
    scales.0.get().is_none()
}

/// So many entries a map has room for as soon as it has one.
const ROOM: usize = 4;

/// How many bytes are left. There are none any more when the message is too heavy.
struct Scales(Cell<Option<usize>>);

impl Scales {
    /// Breaks the reading off, so nothing of a message that is too heavy comes into the memory.
    fn put<Broken: Error>(&self, bytes: usize) -> Result<(), Broken> {
        let left = self.0.get().and_then(|left| left.checked_sub(bytes));
        self.0.set(left);
        left.map(|_| ())
            .ok_or_else(|| Broken::custom("too many small parts"))
    }
}

/// What reads one value, or what is made of it, with the scales, which it hands on to all that is
/// further inside.
struct On<'scales, Part> {
    part: Part,
    scales: &'scales Scales,
    /// No list and no map around the value has counted it. When it has parts itself, it takes a place
    /// of its own.
    lies_alone: bool,
    /// A map is one of the contract, and not a message with its fields: those lie in its place.
    has_entries: bool,
}

impl<'scales, Part> On<'scales, Part> {
    fn hand<Other>(&self, to: Other) -> On<'scales, Other> {
        On {
            part: to,
            scales: self.scales,
            lies_alone: self.lies_alone,
            has_entries: self.has_entries,
        }
    }
}

/// What the code that buffa makes asks for tells what comes: a structure or a map is a message, and
/// a list or a map of the contract is read as anything. So is a `Value`, which has counted already and
/// only points to the list or the map in it.
impl<'de, Reader: Deserializer<'de>> Deserializer<'de> for On<'_, Reader> {
    type Error = Reader::Error;

    fn deserialize_any<Makes: Visitor<'de>>(
        self,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        let mut visitor = self.hand(visitor);
        visitor.lies_alone = true;
        visitor.has_entries = true;
        self.part.deserialize_any(visitor)
    }

    fn deserialize_map<Makes: Visitor<'de>>(
        self,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        let visitor = self.hand(visitor);
        self.part.deserialize_map(visitor)
    }

    fn deserialize_struct<Makes: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        let visitor = self.hand(visitor);
        self.part.deserialize_struct(name, fields, visitor)
    }

    fn deserialize_option<Makes: Visitor<'de>>(
        self,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        let visitor = self.hand(visitor);
        self.part.deserialize_option(visitor)
    }

    fn deserialize_newtype_struct<Makes: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        let visitor = self.hand(visitor);
        self.part.deserialize_newtype_struct(name, visitor)
    }

    /// Nothing in proto is read as one.
    fn deserialize_enum<Makes: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        self.part.deserialize_enum(name, variants, visitor)
    }

    fn deserialize_identifier<Makes: Visitor<'de>>(
        self,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        self.part.deserialize_identifier(visitor)
    }

    /// Nothing of it comes into the memory.
    fn deserialize_ignored_any<Makes: Visitor<'de>>(
        self,
        visitor: Makes,
    ) -> Result<Makes::Value, Self::Error> {
        self.part.deserialize_ignored_any(visitor)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct seq tuple tuple_struct
    }
}

impl<Makes> On<'_, Makes> {
    fn has_parts<'de, Broken: Error>(&self) -> Result<(), Broken>
    where
        Makes: Visitor<'de>,
    {
        let place = if self.lies_alone {
            size_of::<Makes::Value>()
        } else {
            0
        };
        self.scales.put(place)
    }
}

/// All that `serde_json` finds in a text.
impl<'de, Makes: Visitor<'de>> Visitor<'de> for On<'_, Makes> {
    type Value = Makes::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.part.expecting(formatter)
    }

    fn visit_bool<Broken: Error>(self, value: bool) -> Result<Self::Value, Broken> {
        self.part.visit_bool(value)
    }

    fn visit_i64<Broken: Error>(self, value: i64) -> Result<Self::Value, Broken> {
        self.part.visit_i64(value)
    }

    fn visit_u64<Broken: Error>(self, value: u64) -> Result<Self::Value, Broken> {
        self.part.visit_u64(value)
    }

    fn visit_f64<Broken: Error>(self, value: f64) -> Result<Self::Value, Broken> {
        self.part.visit_f64(value)
    }

    fn visit_str<Broken: Error>(self, value: &str) -> Result<Self::Value, Broken> {
        self.part.visit_str(value)
    }

    fn visit_borrowed_str<Broken: Error>(self, value: &'de str) -> Result<Self::Value, Broken> {
        self.part.visit_borrowed_str(value)
    }

    fn visit_unit<Broken: Error>(self) -> Result<Self::Value, Broken> {
        self.part.visit_unit()
    }

    fn visit_none<Broken: Error>(self) -> Result<Self::Value, Broken> {
        self.part.visit_none()
    }

    fn visit_some<Reader: Deserializer<'de>>(
        self,
        reader: Reader,
    ) -> Result<Self::Value, Reader::Error> {
        let reader = self.hand(reader);
        self.part.visit_some(reader)
    }

    fn visit_newtype_struct<Reader: Deserializer<'de>>(
        self,
        reader: Reader,
    ) -> Result<Self::Value, Reader::Error> {
        let reader = self.hand(reader);
        self.part.visit_newtype_struct(reader)
    }

    fn visit_seq<List: SeqAccess<'de>>(self, list: List) -> Result<Self::Value, List::Error> {
        self.has_parts()?;
        let list = self.hand(list);
        self.part.visit_seq(list)
    }

    fn visit_map<Map: MapAccess<'de>>(self, map: Map) -> Result<Self::Value, Map::Error> {
        self.has_parts()?;
        let map = Entries {
            key: 0,
            is_empty: true,
            map: self.hand(map),
        };
        self.part.visit_map(map)
    }
}

impl<'de, List: SeqAccess<'de>> SeqAccess<'de> for On<'_, List> {
    type Error = List::Error;

    fn next_element_seed<Seed: DeserializeSeed<'de>>(
        &mut self,
        seed: Seed,
    ) -> Result<Option<Seed::Value>, List::Error> {
        self.part.next_element_seed(Placed {
            seed,
            scales: self.scales,
            place: Some(size_of::<Seed::Value>()),
        })
    }

    fn size_hint(&self) -> Option<usize> {
        self.part.size_hint()
    }
}

struct Entries<'scales, Map> {
    /// What the last key takes.
    key: usize,
    is_empty: bool,
    map: On<'scales, Map>,
}

impl<Map> Entries<'_, Map> {
    /// What one more entry takes.
    fn place(&mut self, key: usize, value: usize) -> usize {
        let room = if self.is_empty { ROOM } else { 1 };
        self.is_empty = false;
        room * (key + value)
    }
}

impl<'de, Map: MapAccess<'de>> MapAccess<'de> for Entries<'_, Map> {
    type Error = Map::Error;

    fn next_key_seed<Key: DeserializeSeed<'de>>(
        &mut self,
        key: Key,
    ) -> Result<Option<Key::Value>, Map::Error> {
        self.key = size_of::<Key::Value>();
        self.map.part.next_key_seed(key)
    }

    fn next_value_seed<Seed: DeserializeSeed<'de>>(
        &mut self,
        seed: Seed,
    ) -> Result<Seed::Value, Map::Error> {
        let is_entry = self.map.has_entries;
        let place = is_entry.then(|| self.place(self.key, size_of::<Seed::Value>()));
        self.map.part.next_value_seed(Placed {
            seed,
            scales: self.map.scales,
            place,
        })
    }

    /// Only a map asks for both at once, also one that stands for a message, as `Struct` does. A
    /// message has to know the name of a field before it reads it.
    fn next_entry_seed<Key: DeserializeSeed<'de>, Seed: DeserializeSeed<'de>>(
        &mut self,
        key: Key,
        seed: Seed,
    ) -> Result<Option<(Key::Value, Seed::Value)>, Map::Error> {
        // Nothing is put on the scales for it when there is no entry any more.
        let place = self.place(size_of::<Key::Value>(), size_of::<Seed::Value>());
        let seed = Placed {
            seed,
            scales: self.map.scales,
            place: Some(place),
        };
        self.map.part.next_entry_seed(key, seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.map.part.size_hint()
    }
}

/// Makes a value, for which a list or a map has this place. The value of a field has none.
struct Placed<'scales, Seed> {
    seed: Seed,
    scales: &'scales Scales,
    place: Option<usize>,
}

impl<'de, Seed: DeserializeSeed<'de>> DeserializeSeed<'de> for Placed<'_, Seed> {
    type Value = Seed::Value;

    fn deserialize<Reader: Deserializer<'de>>(
        self,
        reader: Reader,
    ) -> Result<Seed::Value, Reader::Error> {
        if let Some(place) = self.place {
            self.scales.put(place)?;
        }
        self.seed.deserialize(On {
            part: reader,
            scales: self.scales,
            lies_alone: self.place.is_none(),
            has_entries: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use buffa::{HasMessageView, Message as _, MessageField};
    use buffa_types::google::protobuf::{ListValue, Struct, Value};
    use connectrpc_types::google::rpc::{
        BadRequest, DebugInfo, ErrorInfo, bad_request::FieldViolation,
    };
    use serde::{Deserialize, de::DeserializeOwned};

    use super::*;

    /// So many of them are no light message.
    const MANY: usize = 10_000;

    fn list(one: &str) -> String {
        format!("[{}]", vec![one; MANY].join(","))
    }

    fn map(one: &str) -> String {
        let entries = (0..MANY).map(|number| format!(r#""{number}":{one}"#));
        format!("{{{}}}", entries.collect::<Vec<_>>().join(","))
    }

    /// So many bytes are counted once beside the message, and so many for each of the many.
    fn takes<Message: DeserializeOwned>(json: &str, once: usize, each: usize) {
        let all = size_of::<Message>() + once + MANY * each;
        let start = &json[..40];
        serde_json::from_str::<Message>(json).expect(start);
        for (most, exceeds) in [(all, false), (all - 1, true)] {
            let said = json_exceeds::<Message>(json.as_bytes(), most);
            assert_eq!(said, exceeds, "{start}…: {each} each, {most}");
        }
    }

    /// The code that buffa makes for a message is such a structure.
    #[derive(Debug, Default, Deserialize)]
    #[serde(default)]
    struct Shelf {
        books: Vec<Shelf>,
        best: MessageField<Shelf>,
        full: bool,
    }

    #[test]
    fn each_part_of_a_message_in_json_is_counted_once() {
        let books = |one| format!(r#"{{"books":{}}}"#, list(one));
        let (shelf, vec) = (size_of::<Shelf>(), size_of::<Vec<Shelf>>());
        for (one, each) in [
            ("{}", shelf),
            (r#"{"full":true,"nobody":[{},{}]}"#, shelf),
            (r#"{"best":{}}"#, 2 * shelf),
            (r#"{"best":null}"#, shelf),
            (r#"{"books":[{},{}]}"#, 3 * shelf + vec),
        ] {
            takes::<Shelf>(&books(one), vec, each);
        }

        let violations = format!(r#"{{"fieldViolations":{}}}"#, list("{}"));
        takes::<BadRequest>(&violations, vec, size_of::<FieldViolation>());
        let text = size_of::<String>();
        let entries = format!(r#"{{"stackEntries":{}}}"#, list(r#""""#));
        takes::<DebugInfo>(&entries, vec, text);
        // The first entry of a map brings room for more.
        let table = size_of_val(&ErrorInfo::default().metadata);
        let entries = format!(r#"{{"metadata":{}}}"#, map(r#""""#));
        takes::<ErrorInfo>(&entries, table + (ROOM - 1) * 2 * text, 2 * text);
    }

    /// Where the contract allows any value of JSON, a list or an object in it lies in a place of its
    /// own, which the value only points to.
    #[test]
    fn a_value_of_any_kind_is_counted_with_all_that_it_brings() {
        let value = size_of::<Value>();
        let entry = size_of::<String>() + value;
        for (one, each) in [
            ("0", entry),
            ("{}", entry + value),
            ("[0,null]", entry + value + 2 * value),
            (r#"{"a":0}"#, entry + value + ROOM * entry),
            (r#"{"a":0,"b":0}"#, entry + value + (ROOM + 1) * entry),
        ] {
            takes::<Struct>(&map(one), (ROOM - 1) * entry, each);
        }
    }

    type List = <ListValue as HasMessageView>::View<'static>;

    /// The same as buffa counts when the message is read for the logic.
    #[test]
    fn a_message_in_proto_is_as_heavy_as_buffa_says() {
        let message = ListValue {
            values: vec![Value::default(); MANY],
            ..ListValue::default()
        };
        let message = message.encode_to_bytes();
        let all = MANY * size_of::<<Value as HasMessageView>::View<'static>>();
        assert!(!proto_exceeds::<List>(&message, all));
        assert!(proto_exceeds::<List>(&message, all - 1));
    }

    /// Whoever reads it says what is wrong with it, and that says more.
    #[test]
    fn what_cannot_be_read_is_not_too_heavy() {
        let broken = |rest| format!(r#"{{"books":{}{rest}"#, list("{}"));
        for json in [broken(""), broken(r#","full":"yes"}"#), list("0")] {
            assert!(serde_json::from_str::<Shelf>(&json).is_err());
            assert!(!json_exceeds::<Shelf>(json.as_bytes(), usize::MAX));
        }
        let nonsense = Bytes::from(vec![0xff; 2 * LIGHT]);
        assert!(!proto_exceeds::<List>(&nonsense, 0));
    }

    /// `serde_json` goes 127 deep, and a thread of tokio has 2 MiB for it.
    #[tokio::test]
    async fn a_deep_message_is_weighed_too() {
        let (into, out) = (r#"{"best":"#, "}");
        let deep = format!("{}{{}}{}", into.repeat(125), out.repeat(125));
        let books = format!(
            r#"{{"books":[{}],"best":{deep}}}"#,
            vec!["{}"; MANY].join(",")
        );
        let shelves = tokio::spawn(async move {
            let shelf = size_of::<Shelf>();
            let all = (1 + MANY + 126) * shelf + size_of::<Vec<Shelf>>();
            [all, all - 1].map(|most| json_exceeds::<Shelf>(books.as_bytes(), most))
        });
        assert_eq!(shelves.await.unwrap(), [false, true]);
    }
}
