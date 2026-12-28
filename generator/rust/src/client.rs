//! Writes the client of a component, for another one that calls it: a method for each of its
//! operations, over the library `unisono`. The document is that of the component which is
//! called, and nothing of its code is needed.

use std::collections::BTreeMap;

use openapi_mcp_contract::{
    Actions, Document, Marks, Operation, Problem, Refusal, Report, below, operations,
};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::spanned::Spanned as _;
use syn::{Ident, Item};

use crate::calls::{Call, Part, calls, placed};
use crate::code::{Code, Files, Form, INTERFACES, TYPES, Unknown, is_option, parsed};
use crate::needs::needs_of_client;
use crate::plan::nameless;
use crate::same::joined;
use crate::secrets::secrets;
use crate::service::{Service, unknown};
use crate::words::lines;
use crate::write::{NEEDS, OWN, endless, one_name, printed, together, twice};
use crate::{Failure, Plan};

/// What is asked for.
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'a> {
    /// The name of the component that is called.
    pub component: &'a str,
    /// The operations of it, by their names in the contract.
    pub operations: &'a [String],
    /// Where that is said, for messages.
    pub said_in: &'a str,
}

/// Writes the client of the component that this document describes, which stands here with its
/// name, as the files of a module.
///
/// # Errors
///
/// A [`Failure`] with everything that was found.
pub fn client(
    document: (&str, Document),
    actions: &Actions,
    wanted: Wanted<'_>,
) -> Result<Files, Failure> {
    let plan = plan(document, actions, wanted)?;
    together(&plan, |plan| join(plan, Service::write(plan)?, wanted))
}

/// Only the wanted operations of the document count.
pub fn plan(
    (name, whole): (&str, Document),
    actions: &Actions,
    wanted: Wanted<'_>,
) -> Result<Plan, Refusal> {
    let marks = Marks::read((name, &whole), (wanted.said_in, actions))?.inside(&whole);
    let all = operations((name, &whole), &marks)?;
    let mut problems = Vec::new();
    let mut operations = Vec::new();
    for id in wanted.operations {
        if let Some(operation) = all.iter().find(|operation| operation.id == *id) {
            operations.push(operation.clone());
        } else {
            let there: Vec<_> = all.iter().map(|operation| &*operation.id).collect();
            let component = wanted.component;
            problems.push(Problem::new(
                wanted.said_in,
                format!("The contract of `{component}` has no operation `{id}`."),
                format!("name some of these: {}.", there.join(", ")),
            ));
        }
    }
    if wanted.operations.is_empty() {
        let what = format!("No operation of `{}` is named.", wanted.component);
        let remedy = "name those that are called.";
        problems.push(Problem::new(wanted.said_in, what, remedy));
    }
    problems.extend(not_taken(name, &whole, &operations));
    if !problems.is_empty() {
        return Err(problems.into());
    }
    nameless(name, &operations)?;
    Ok(Plan {
        name: name.to_owned(),
        joined: joined(&whole),
        document: whole,
        marks,
        operations,
        neighbours: false,
    })
}

/// Tells of what a client is not written for yet.
fn not_taken(name: &str, document: &Document, operations: &[Operation]) -> Vec<Problem> {
    let mut report = Report::new(name);
    for operation in operations {
        for parameter in &operation.parameters {
            let is_in_cookie = parameter.within == "cookie";
            let is_one_text = document
                .at(&below(&parameter.place, "explode"))
                .is_some_and(|explode| *explode == false);
            if is_in_cookie || is_one_text {
                report.add(
                    &parameter.place,
                    "A client is not written yet for a parameter in this form.",
                    "put it into the path, the query or a header, each value for itself.",
                );
            }
        }
        if let Some(body) = operation.body.as_ref().filter(|body| body.schema.is_none()) {
            report.add(
                &body.place,
                "A client is not written yet for a body that is no JSON.",
                "describe it in JSON.",
            );
        }
        let answers = Answers::of(document, operation);
        if answers.good.len() != 1 {
            report.add(
                &operation.place,
                "A client is written for an operation with one good answer.",
                "describe exactly one, with a status from 200 to 299.",
            );
        }
        for place in &answers.not_taken {
            report.add(
                place,
                "A client is not written yet for such an answer.",
                "give it one status, JSON and no headers of its own.",
            );
        }
    }
    report.problems
}

/// The answers of an operation, each with its status and the place of its schema.
#[derive(Default)]
struct Answers {
    good: Vec<(u16, Option<String>)>,
    /// Those that say what the caller did wrong. When the component itself breaks, or cannot
    /// answer now, it is all the same to the caller, whatever the contract says of it.
    refusals: Vec<(u16, Option<String>)>,
    not_taken: Vec<String>,
}

impl Answers {
    fn of(document: &Document, operation: &Operation) -> Self {
        let mut answers = Self::default();
        let all = below(&operation.place, "responses");
        for status in document.keys(&all) {
            let place = document.end(&below(&all, &status));
            let content = document.keys(&below(&place, "content"));
            let schema = openapi_mcp_contract::json_schema(document, &place);
            let known = status.parse::<u16>().ok().filter(|_| {
                (content.is_empty() || schema.is_some())
                    && document.keys(&below(&place, "headers")).is_empty()
            });
            match known {
                Some(status) if status < 300 => answers.good.push((status, schema)),
                Some(status) if status < 500 => answers.refusals.push((status, schema)),
                Some(_) => {}
                None => answers.not_taken.push(place),
            }
        }
        answers
    }
}

/// Puts the client together with the types of openapi-to-rust.
pub fn join(plan: &Plan, service: Service, wanted: Wanted<'_>) -> Result<Files, Failure> {
    let Service { mut files, code } = service;
    let mut report = Report::new(&plan.name);
    twice(&code, &mut report);
    endless(&code, &mut report);
    let code = placed(&plan.operations, code).map_err(|what| unknown(&what))?;
    let calls = calls(&plan.operations, &code).map_err(|what| unknown(&what))?;
    one_name(&code, &mut report);
    let document = &plan.joined.document;
    let methods: Vec<_> = calls
        .iter()
        .filter_map(|call| method(document, &code, call, wanted.component, &mut report))
        .collect();
    let printed_secrets = secrets(
        (document, &plan.marks),
        &code,
        &calls,
        false,
        &mut files,
        &mut report,
    );
    let printed_secrets = printed_secrets.map_err(|what| unknown(&what))?;
    if !report.problems.is_empty() {
        return Err(Refusal::from(report.problems).into());
    }
    let own = own(wanted.component, plan, &methods);
    let types = types(&files).map_err(|what| unknown(&what))?;
    let theirs = files.remove(NEEDS).unwrap_or_default();
    let needs = needs_of_client(&theirs, &types).map_err(|what| unknown(&what))?;
    let written = |path: &str, tokens: &TokenStream| -> Result<String, Failure> {
        Ok(format!("{OWN}{}", printed(path, tokens)?))
    };
    Ok(Files::from([
        ("mod.rs".to_owned(), MODULE.to_owned()),
        ("client.rs".to_owned(), written("client.rs", &own)?),
        (
            "secrets.rs".to_owned(),
            written("secrets.rs", &printed_secrets)?,
        ),
        ("service.rs".to_owned(), types),
        (NEEDS.to_owned(), needs),
    ]))
}

const MODULE: &str = include_str!("../parts/client.rs");

/// The types of the arguments and the answers, with those that stand beside the interfaces.
fn types(files: &Files) -> Result<String, Unknown> {
    let mut types = files.get(TYPES).cloned().unwrap_or_default();
    let beside = files.get(INTERFACES).map_or("", String::as_str);
    for item in parsed(files, INTERFACES)?.items {
        if matches!(item, Item::Enum(_) | Item::Struct(_) | Item::Impl(_)) {
            let text = beside.get(item.span().byte_range());
            types.push_str(text.ok_or_else(|| format!("{INTERFACES} cannot be cut"))?);
            types.push('\n');
        }
    }
    Ok(types)
}

/// The method for an operation, and the enum with what the caller can have done wrong.
struct Method {
    call: TokenStream,
    error: TokenStream,
}

fn method(
    document: &Document,
    code: &Code,
    call: &Call<'_>,
    component: &str,
    report: &mut Report,
) -> Option<Method> {
    let operation = call.operation;
    let answers = Answers::of(document, operation);
    let (status, good) = answers.good.first()?;
    let good = match good {
        Some(schema) => Some(kind(document, code, schema).or_else(|| {
            report.add(
                schema,
                "The answer has no type of its own.",
                "give it a name in `components/schemas` and refer to that.",
            );
            None
        })?),
        None => None,
    };
    let (gives, read) = match &good {
        Some(kind) => (quote!(service::#kind), quote!(answer.read()?)),
        None => (quote!(()), quote!(())),
    };
    let refusals = refusals(document, code, &answers.refusals, report);

    let (id, http, path) = (&operation.id, &operation.method, &operation.path);
    let name = &call.method.signature.ident;
    let error = format_ident!("{}Error", camel(&operation.name));
    let arguments = call.arguments.iter().map(|argument| {
        let (name, kind) = (argument.name, code.qualified(argument.kind));
        quote!(#name: #kind)
    });
    let parts = call.arguments.iter().map(|argument| {
        let name = argument.name;
        match argument.part {
            Part::Parameter(parameter) => {
                let wire = &parameter.name;
                let way = format_ident!("{}", parameter.within);
                quote!(let request = request.#way(#wire, &#name);)
            }
            Part::Body(_) if is_option(argument.kind) => quote! {
                let request = match &#name {
                    Some(#name) => request.body(#name),
                    None => request,
                };
            },
            Part::Body(_) => quote!(let request = request.body(&#name);),
        }
    });
    let status = proc_macro2::Literal::u16_unsuffixed(*status);
    let arms = refusals.iter().map(|refusal| {
        let variant = &refusal.variant;
        let read = refusal
            .kind
            .as_ref()
            .map_or_default(|_| quote!((answer.read()?)));
        let gives = quote!(Err(#error::#variant #read));
        if let Some(name) = &refusal.name {
            quote!(Some(#name) => #gives,)
        } else {
            let status = proc_macro2::Literal::u16_unsuffixed(refusal.status);
            quote!(_ if answer.status == #status => #gives,)
        }
    });
    let words = comment(&described(document, &operation.place));
    let call = quote! {
        #(#words)*
        #[doc = ""]
        #[doc = " # Errors"]
        #[doc = ""]
        #[doc = " What the contract says that the caller can do wrong, or that no answer came."]
        pub async fn #name(&self, #(#arguments),*) -> Result<#gives, #error> {
            let request = Request::new(#id, #http, #path);
            #(#parts)*
            let answer = self.0.call(request).await?;
            if answer.status == #status {
                return Ok(#read);
            }
            match answer.code().as_deref() {
                #(#arms)*
                _ => Err(answer.unexpected().into()),
            }
        }
    };
    let error = errors(&error, component, id, document, &refusals);
    Some(Method { call, error })
}

/// The enum with everything that a call can end with instead of its answer.
fn errors(
    error: &Ident,
    component: &str,
    operation: &str,
    document: &Document,
    refusals: &[Refused],
) -> TokenStream {
    let variants = refusals.iter().map(|refusal| {
        let (variant, kind) = (&refusal.variant, &refusal.kind);
        let words = refusal.place.as_ref();
        let words = words.map(|place| document.text(place, "description").to_owned());
        let words = comment(&words.unwrap_or_default());
        let kind = kind
            .as_ref()
            .map_or_default(|kind| quote!((service::#kind)));
        quote!(#(#words)* #variant #kind,)
    });
    let told = refusals.iter().map(|refusal| {
        let name = refusal.name.clone();
        let name = name.unwrap_or_else(|| refusal.status.to_string());
        let text = format!("{component} refuses {operation}: {name}");
        let variant = &refusal.variant;
        let holds = refusal.kind.as_ref().map_or_default(|_| quote!((_)));
        quote!(Self::#variant #holds => f.write_str(#text),)
    });
    let title = format!(" What a call of `{operation}` can end with instead of its answer.");
    quote! {
        #[doc = #title]
        #[derive(Clone, Debug)]
        pub enum #error {
            #(#variants)*
            /// No answer came, or none that the caller could do anything about.
            Unavailable(Unavailable),
        }

        impl fmt::Display for #error {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    #(#told)*
                    Self::Unavailable(unavailable) => unavailable.fmt(f),
                }
            }
        }

        impl Error for #error {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                match self {
                    Self::Unavailable(unavailable) => Some(unavailable),
                    #[allow(unreachable_patterns)]
                    _ => None,
                }
            }
        }

        impl From<Unavailable> for #error {
            fn from(unavailable: Unavailable) -> Self {
                Self::Unavailable(unavailable)
            }
        }
    }
}

/// An error of the contract that the caller can do something about.
struct Refused {
    status: u16,
    /// Its name, by which it is known in an answer. Without one it is known by the status.
    name: Option<String>,
    variant: Ident,
    /// The type of what it holds, and the place of that.
    kind: Option<Ident>,
    place: Option<String>,
}

fn refusals(
    document: &Document,
    code: &Code,
    answers: &[(u16, Option<String>)],
    report: &mut Report,
) -> Vec<Refused> {
    let mut found: BTreeMap<Ident, Refused> = BTreeMap::new();
    for (status, schema) in answers {
        let schemas = schema.as_ref().map_or_else(Vec::new, |schema| {
            let end = document.end(schema);
            let several = document.items(&below(&end, "oneOf"));
            if several.is_empty() {
                vec![schema.clone()]
            } else {
                several
            }
        });
        let is_alone = schemas.len() < 2;
        let kinds = schemas
            .iter()
            .map(|schema| (Some(document.end(schema)), kind(document, code, schema)));
        let kinds: Vec<_> = if schemas.is_empty() {
            vec![(None, None)]
        } else {
            kinds.collect()
        };
        for (place, kind) in kinds {
            let name = place.as_ref().and_then(|place| {
                let member = below(&below(place, "properties"), "code");
                let member = document.end(&member);
                let name = document.text(&member, "const").to_owned();
                (!name.is_empty()).then_some(name)
            });
            let at = place.clone().unwrap_or_default();
            if (place.is_some() && kind.is_none()) || (name.is_none() && !is_alone) {
                report.add(
                    &at,
                    format!("Nothing tells this error of status {status} from others."),
                    "give it a name in `components/schemas`, and a member `code` with one value.",
                );
                continue;
            }
            let variant = match &name {
                Some(name) => camel(&name.to_lowercase()),
                None => format!("Status{status}"),
            };
            let refused = Refused {
                status: *status,
                name,
                variant: format_ident!("{variant}"),
                kind,
                place,
            };
            let variant = refused.variant.clone();
            let is_same = |other: &Refused| other.place == refused.place;
            if variant == "Unavailable" || found.get(&variant).is_some_and(|other| !is_same(other))
            {
                report.add(
                    &at,
                    format!("Two errors would have the name `{variant}` in the code."),
                    "give one of them another `code`.",
                );
            }
            found.insert(variant, refused);
        }
    }
    let mut all: Vec<_> = found.into_values().collect();
    // Those with a name are looked for first: a status can stand for any of its errors.
    all.sort_by_key(|refused| (refused.name.is_none(), refused.status));
    all
}

/// The type that was written for a schema, by its own name or by that of what it leads to.
fn kind(document: &Document, code: &Code, schema: &str) -> Option<Ident> {
    let chain = document.chain(schema);
    let named = |place: &String| {
        let mut types = code.types.iter();
        let found = types.find(|(_, shape)| {
            shape.place.as_ref() == Some(place) && !matches!(shape.form, Form::Alias(_))
        });
        let alias = || {
            let mut types = code.types.iter();
            types.find(|(_, shape)| shape.place.as_ref() == Some(place))
        };
        found
            .or_else(alias)
            .map(|(name, _)| format_ident!("{name}"))
    };
    chain.iter().rev().find_map(named)
}

/// What the document says of an operation: its summary and its description.
fn described(document: &Document, operation: &str) -> String {
    let words = ["summary", "description"].map(|key| document.text(operation, key).trim());
    let words: Vec<_> = words
        .into_iter()
        .filter(|words| !words.is_empty())
        .collect();
    words.join("\n\n")
}

fn comment(words: &str) -> Vec<TokenStream> {
    let lines = lines(words).into_iter().map(|line| {
        let line = if line.is_empty() {
            line
        } else {
            format!(" {line}")
        };
        quote!(#[doc = #line])
    });
    lines.collect()
}

/// `take_copy` as `TakeCopy`.
fn camel(name: &str) -> String {
    let words = name
        .split(|letter: char| !letter.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let words = words.map(|word| {
        let (first, rest) = word.split_at(1);
        format!("{}{rest}", first.to_ascii_uppercase())
    });
    words.collect()
}

/// Writes the module `client`.
fn own(component: &str, plan: &Plan, methods: &[Method]) -> TokenStream {
    let name = format_ident!("{}", camel(component));
    let title = format!(" The component `{component}`, wherever it lives.");
    let about = comment(plan.document.text("/info", "description"));
    let calls = methods.iter().map(|method| &method.call);
    let errors = methods.iter().map(|method| &method.error);
    let more = (!about.is_empty()).then(|| quote!(#[doc = ""]));
    quote! {
        use std::{error::Error, fmt};

        use unisono::{Client, Neighbour, Request, Unavailable};

        use super::service;
        pub use super::service::*;

        #[doc = #title]
        #more
        #(#about)*
        #[derive(Clone, Debug)]
        pub struct #name(Neighbour);

        impl Client for #name {
            const COMPONENT: &'static str = #component;

            fn new(neighbour: Neighbour) -> Self {
                Self(neighbour)
            }
        }

        impl #name {
            #(#calls)*
        }

        #(#errors)*
    }
}
