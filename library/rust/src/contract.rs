//! What a contract says of its methods.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use buffa::{
    Extension, ExtensionSet, UnknownFields,
    extension::{ExtensionCodec, codecs::Bool},
};
use buffa_descriptor::{
    DescriptorPool, EnumDescriptor, FieldKind, MessageDescriptor, MessageIndex, ServiceDescriptor,
    SingularKind, generated::descriptor::MethodOptions,
};
use connectrpc_mcp::METHOD;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{InputField, Limits, StartError};

/// A contract, as `mise run gen` writes it into the crate of the contract: `CONTRACT`.
#[derive(Clone, Copy, Debug)]
pub struct Contract {
    /// The contract itself: the files of proto, compiled.
    pub descriptors: &'static [u8],
    /// Its tools and events for an agent, as MCP describes them.
    pub tools: &'static str,
    /// The limits of each method.
    pub limits: &'static [Limits],
}

/// A method of a contract. An interceptor finds that of its call in the extensions of the call:
/// `extensions().get::<Arc<Method>>()`.
#[derive(Clone, Debug)]
pub struct Method {
    /// `/library.books.v1.BooksService/GetBook`
    pub path: String,
    options: MethodOptions,
    /// Those of its input that hold one text or one whole number, by their names.
    fields: HashMap<String, InputField>,
    streams: bool,
    /// The same of every copy.
    here: Arc<AtomicBool>,
    pub(crate) limits: Limits,
}

impl Method {
    /// Whether it answers with a stream.
    #[must_use]
    pub const fn streams(&self) -> bool {
        self.streams
    }

    /// Whether a component of this program answers it. The program knows the contracts of its neighbours
    /// elsewhere too. The components come after [`Extension::check`](crate::Extension::check), so ask when
    /// there is a call.
    #[must_use]
    pub fn is_here(&self) -> bool {
        self.here.load(Relaxed)
    }

    pub(crate) fn comes_here(&self) {
        self.here.store(true, Relaxed);
    }

    /// What the contract says with this option.
    #[must_use]
    pub fn option<Codec: ExtensionCodec>(&self, option: &Extension<Codec>) -> Codec::Output {
        self.options.extension(option)
    }

    /// The field of its input with this name, for an extension whose option names one. There is none when
    /// the input has no such field, or when it holds anything but one text or one whole number, or stands
    /// in a oneof: there another field can take its place.
    #[must_use]
    pub fn input_field(&self, name: &str) -> Option<&InputField> {
        self.fields.get(name)
    }

    /// The full name of its service: `library.books.v1.BooksService`.
    #[must_use]
    pub fn service(&self) -> &str {
        let path = self.path.trim_start_matches('/');
        path.split_once('/').map_or(path, |(service, _)| service)
    }
}

/// The methods that a program opens to everybody. The address of MCP speaks for all of them, so an
/// interceptor finds them there where a call of one method has its [`Method`].
#[derive(Clone, Debug)]
pub struct Open(pub Arc<[Arc<Method>]>);

pub(crate) type Methods = HashMap<String, Arc<Method>>;

/// Reads the contracts. Every option that they name has to be one that somebody carries out.
pub(crate) fn read(contracts: &[Contract], carried_out: &[&str]) -> Result<Methods, StartError> {
    let mut methods = Methods::new();
    for contract in contracts {
        let pool = DescriptorPool::decode(contract.descriptors)
            .map_err(|error| StartError::Contract(error.to_string()))?;
        let mut options = Options {
            pool: &pool,
            carried_out,
            seen: HashSet::new(),
        };
        let (mut tools, mut events) = (BTreeSet::new(), BTreeSet::new());
        for limits in contract.limits {
            let path = limits.path.trim_start_matches('/');
            let (service, method) = path
                .split_once('/')
                .and_then(|(service, method)| {
                    let service = pool.service_by_name(service)?;
                    Some((service, service.method(method)?))
                })
                .ok_or_else(|| StartError::Contract(format!("it has no method {path}")))?;
            options.of_service(service)?;
            options.at(limits.path, method.options())?;
            options.of_message(method.input())?;
            options.of_message(method.output())?;
            let method = Method {
                path: limits.path.to_owned(),
                options: method.options().cloned().unwrap_or_default(),
                fields: fields(pool.message(method.input()), limits),
                streams: method.is_server_streaming(),
                here: Arc::default(),
                limits: *limits,
            };
            if method.option(&TOOL) == Some(true) {
                tools.insert(method.path.clone());
            }
            let mut said = method.options.unknown_fields().iter();
            if said.any(|option| option.number == EVENT) {
                events.insert(method.path.clone());
            }
            methods.insert(method.path.clone(), Arc::new(method));
        }
        let described = Description::read(contract.tools)?;
        for (what, marked, described) in [
            ("tools", tools, described.tools),
            ("events", events, described.events),
        ] {
            let described = described.iter().filter_map(Described::method);
            if let Some(other) = marked.symmetric_difference(&described.collect()).next() {
                let why = format!("its {what} are not the methods that it marks: {other}");
                return Err(StartError::Contract(why));
            }
        }
    }
    Ok(methods)
}

fn fields(input: &MessageDescriptor, limits: &Limits) -> HashMap<String, InputField> {
    let fields = input.fields().iter().filter_map(|field| {
        // Of a oneof the logic has only the one that comes last, and it may be another.
        let choice = field
            .oneof_index()
            .and_then(|index| input.oneofs().get(usize::from(index)));
        if choice.is_some_and(|choice| !choice.is_synthetic()) {
            return None;
        }
        let read = InputField::of(field, limits.written)?;
        Some((field.name().to_owned(), read))
    });
    fields.collect()
}

/// `(unisono.mcp.v1.tool)`
const TOOL: Extension<Bool> = Extension::new(50130, MethodOptions::PROTO_FQN);

/// `(unisono.mcp.v1.event)`
const EVENT: u32 = 50133;

/// The description of the tools and the events. It is written beside the code of a contract, and whoever
/// lays that out may take the one of another contract.
#[derive(Deserialize)]
struct Description {
    tools: Vec<Described>,
    #[serde(default)]
    events: Vec<Described>,
}

#[derive(Deserialize)]
struct Described {
    #[serde(rename = "_meta", default)]
    meta: Map<String, Value>,
}

impl Described {
    /// The path of the method that it is.
    fn method(&self) -> Option<String> {
        self.meta.get(METHOD)?.as_str().map(str::to_owned)
    }
}

impl Description {
    fn read(tools: &str) -> Result<Self, StartError> {
        serde_json::from_str(tools)
            .map_err(|error| StartError::Contract(format!("its tools: {error}")))
    }
}

/// The options that the framework carries out itself: which methods are tools of MCP, which of them
/// only begin a work that goes on, and which methods tell events of MCP.
const OWN: [&str; 4] = [
    "unisono.mcp.v1.tool",
    "unisono.mcp.v1.goes_on_in",
    "unisono.mcp.v1.goes_on",
    "unisono.mcp.v1.event",
];

/// Looks for options that nobody carries out, everywhere where a call of a method leads.
struct Options<'a> {
    pool: &'a DescriptorPool,
    carried_out: &'a [&'a str],
    /// The names of what has been looked at.
    seen: HashSet<String>,
}

impl Options<'_> {
    fn at<Of: ExtensionSet>(&self, place: &str, options: Option<&Of>) -> Result<(), StartError> {
        let extended = self.pool.message_index(Of::PROTO_FQN);
        let unknown = options.map(ExtensionSet::unknown_fields);
        for field in unknown.into_iter().flat_map(UnknownFields::iter) {
            let known = extended.and_then(|of| self.pool.extension_for(of, field.number));
            let option = known.map_or_else(
                || field.number.to_string(),
                |option| option.full_name().to_owned(),
            );
            if !OWN.contains(&&*option) && !self.carried_out.contains(&&*option) {
                return Err(StartError::NobodyCarriesOut {
                    option,
                    place: place.to_owned(),
                });
            }
        }
        Ok(())
    }

    fn of_service(&mut self, service: &ServiceDescriptor) -> Result<(), StartError> {
        let name = service.full_name();
        if !self.seen.insert(name.to_owned()) {
            return Ok(());
        }
        if let Some(file) = self.pool.file_containing_symbol(name) {
            let place = file.name.as_deref().unwrap_or(name);
            self.at(place, file.options.as_option())?;
        }
        self.at(name, service.options())
    }

    fn of_message(&mut self, message: MessageIndex) -> Result<(), StartError> {
        let message = self.pool.message(message);
        let name = message.full_name();
        if !self.seen.insert(name.to_owned()) {
            return Ok(());
        }
        self.at(name, message.options())?;
        for oneof in message.oneofs() {
            self.at(&format!("{name}.{}", oneof.name()), oneof.options())?;
        }
        for field in message.fields() {
            self.at(&format!("{name}.{}", field.name()), field.options())?;
            let (FieldKind::Singular(kind)
            | FieldKind::List(kind)
            | FieldKind::Map { value: kind, .. }) = field.kind();
            match kind {
                SingularKind::Scalar(_) => {}
                SingularKind::Enum(of) => self.of_enum(self.pool.enumeration(of))?,
                SingularKind::Message(of) => self.of_message(of)?,
            }
        }
        Ok(())
    }

    fn of_enum(&mut self, of: &EnumDescriptor) -> Result<(), StartError> {
        let name = of.full_name();
        if !self.seen.insert(name.to_owned()) {
            return Ok(());
        }
        self.at(name, of.options())?;
        for value in of.values() {
            self.at(&format!("{name}.{}", value.name()), value.options())?;
        }
        Ok(())
    }
}
