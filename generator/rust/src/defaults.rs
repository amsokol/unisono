//! Writes the part that gives the logic the defaults of the contract, which
//! openapi-to-rust leaves out.

use std::collections::BTreeSet;

use openapi_mcp_contract::{Document, Report, below};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use serde_json::{Value, json};
use syn::{Expr, Type};

use crate::calls::{Argument, Call, Part, inner};
use crate::code::{Code, Field, Form, is_option, name, within};
use crate::routes::to_neighbours;

mod lost;

use lost::{default, lost, said_of};

/// Writes the module `defaults`.
pub fn defaults(
    document: &Document,
    code: &Code,
    calls: &[Call<'_>],
    neighbours: bool,
    report: &mut Report,
) -> TokenStream {
    let mut writer = Writer {
        document,
        code,
        report,
        filled: BTreeSet::new(),
    };
    writer.find();
    let types = writer.asked(calls);
    lost(document, code, &types, calls, writer.report);
    let fills = writer.fills(&types);
    let interfaces = code.interfaces.iter().map(|interface| {
        let methods = calls
            .iter()
            .filter(|call| call.interface.name == interface.name);
        let methods: Vec<_> = methods.map(|call| writer.method(call)).collect();
        let name = &interface.name;
        quote! {
            #[async_trait::async_trait]
            impl<T: service::#name> service::#name for Defaults<T> {
                #(#methods)*
            }
        }
    });
    let interfaces: Vec<_> = interfaces.collect();
    let names: Vec<_> = code
        .interfaces
        .iter()
        .map(|interface| &interface.name)
        .collect();
    let routers = code.interfaces.iter().map(|interface| &interface.router);
    let to_neighbours = neighbours.then(|| {
        let routers = code.interfaces.iter().map(|one| to_neighbours(&one.router));
        quote! {
            /// The same for neighbours, with a route to every operation.
            pub(super) fn service_to_neighbours<T: Logic>(logic: &Defaults<T>) -> Router {
                Router::new() #(.merge(service::#routers(logic.clone())))*
            }
        }
    });
    let bounds = quote!(#(service::#names +)* Clone);
    quote! {
        use std::collections::BTreeMap;

        use axum::Router;

        use super::service;

        /// The logic behind the service: a type that has every interface of `service`.
        pub trait Logic: #bounds {}

        impl<T: #bounds> Logic for T {}

        /// The logic, which gets the defaults of the contract for what a caller left out.
        #[derive(Clone, Debug)]
        pub struct Defaults<T>(pub(super) T);

        /// The routes of openapi-to-rust, which check a request and call the logic.
        pub(super) fn service<T: Logic>(logic: &Defaults<T>) -> Router {
            Router::new() #(.merge(service::#routers(logic.clone())))*
        }

        #to_neighbours

        #(#interfaces)*

        /// Puts in the defaults of the contract where nothing was said.
        trait Fill {
            fn fill(&mut self);
        }

        impl<T: Fill> Fill for Option<T> {
            fn fill(&mut self) {
                self.iter_mut().for_each(Fill::fill);
            }
        }

        impl<T: Fill> Fill for Vec<T> {
            fn fill(&mut self) {
                self.iter_mut().for_each(Fill::fill);
            }
        }

        impl<T: Fill> Fill for BTreeMap<String, T> {
            fn fill(&mut self) {
                self.values_mut().for_each(Fill::fill);
            }
        }

        impl<T: Fill> Fill for Box<T> {
            fn fill(&mut self) {
                self.as_mut().fill();
            }
        }

        #(#fills)*
    }
}

struct Writer<'a> {
    document: &'a Document,
    code: &'a Code,
    report: &'a mut Report,
    /// The types that hold a default, themselves or deeper.
    filled: BTreeSet<String>,
}

impl Writer<'_> {
    /// Finds the types that hold a default. One may hold itself, so this goes on until
    /// nothing new is found.
    fn find(&mut self) {
        loop {
            let found: Vec<String> = self
                .code
                .types
                .iter()
                .filter(|(name, shape)| {
                    !self.filled.contains(*name)
                        && shape.place.is_some()
                        && match &shape.form {
                            Form::Alias(_) | Form::Texts(_) => false,
                            Form::Struct(fields) => fields.iter().any(|field| self.holds(field)),
                            Form::Union(variants) => variants
                                .iter()
                                .any(|(_, types)| types.iter().any(|kind| self.is_filled(kind))),
                        }
                })
                .map(|(name, _)| name.clone())
                .collect();
            if found.is_empty() {
                break;
            }
            self.filled.extend(found);
        }
    }

    fn holds(&self, field: &Field) -> bool {
        self.of(field).is_some() || self.is_filled(&field.kind)
    }

    /// The default of a field that a caller may leave out.
    fn of(&self, field: &Field) -> Option<(String, &Value)> {
        let may_be_left_out = !field.rest && is_option(&field.kind);
        let place = field.place.as_deref().filter(|_| may_be_left_out)?;
        default(self.document, place)
    }

    /// Whether a value of the type holds a default.
    fn is_filled(&self, kind: &Type) -> bool {
        let Some(own) = self.code.own(kind) else {
            return within(kind).is_some_and(|kind| self.is_filled(kind));
        };
        match self.form(&own) {
            Form::Alias(kind) => self.is_filled(kind),
            _ => self.filled.contains(&own),
        }
    }

    /// What a type of the service is. One of another crate is an empty structure.
    fn form(&self, name: &str) -> &Form {
        const NONE: &Form = &Form::Struct(Vec::new());
        self.code.types.get(name).map_or(NONE, |shape| &shape.form)
    }

    /// The types that a request can hold.
    fn asked(&self, calls: &[Call<'_>]) -> BTreeSet<String> {
        let arguments = calls.iter().flat_map(|call| &call.arguments);
        let mut left: Vec<&Type> = arguments.map(|argument| argument.kind).collect();
        let mut seen = BTreeSet::new();
        while let Some(kind) = left.pop() {
            left.extend(within(kind));
            let own = self.code.own(kind);
            let Some(name) = own.filter(|name| seen.insert(name.clone())) else {
                continue;
            };
            match self.form(&name) {
                Form::Alias(kind) => left.push(kind),
                Form::Struct(fields) => left.extend(fields.iter().map(|field| &field.kind)),
                Form::Union(variants) => left.extend(variants.iter().flat_map(|(_, types)| types)),
                Form::Texts(_) => {}
            }
        }
        seen
    }

    /// Writes how each type that can hold a default gets it.
    fn fills(&mut self, types: &BTreeSet<String>) -> Vec<TokenStream> {
        let filled: Vec<String> = types.intersection(&self.filled).cloned().collect();
        let fills = filled.iter().map(|name| {
            let lines = match self.form(name).clone() {
                Form::Struct(fields) => {
                    let lines = fields.iter().map(|field| {
                        let own = &field.name;
                        let default = self.of(field).map(|(place, value)| (place, value.clone()));
                        self.lines(&quote!(self.#own), &field.kind, default)
                    });
                    quote!(#(#lines)*)
                }
                Form::Union(variants) => {
                    let (own, rest): (Vec<_>, Vec<_>) = variants
                        .iter()
                        .partition(|(_, types)| types.iter().any(|kind| self.is_filled(kind)));
                    let own = own.iter().map(|(variant, _)| variant);
                    let rest = rest.iter().map(|(variant, _)| quote!(Self::#variant(..)));
                    let rest: Vec<_> = rest.collect();
                    let rest = (!rest.is_empty()).then(|| quote!(#(#rest)|* => {}));
                    quote!(match self { #(Self::#own(value) => value.fill(),)* #rest })
                }
                Form::Alias(_) | Form::Texts(_) => TokenStream::new(),
            };
            let name = format_ident!("{name}");
            quote! {
                impl Fill for service::#name {
                    fn fill(&mut self) { #lines }
                }
            }
        });
        fills.collect()
    }

    /// The lines that put a default into a value, and those deeper in it.
    fn lines(
        &mut self,
        value: &TokenStream,
        kind: &Type,
        default: Option<(String, Value)>,
    ) -> TokenStream {
        let mut lines = TokenStream::new();
        if let Some((place, default)) = default
            && let Some(inner) = within(kind)
        {
            match self.literal(inner, &default) {
                Some(literal) if is_cheap(&literal) => {
                    lines.extend(quote!(#value.get_or_insert(#literal);));
                }
                Some(literal) if is_empty(&literal) => {
                    lines.extend(quote!(#value.get_or_insert_default();));
                }
                Some(literal) => lines.extend(quote! {
                    if #value.is_none() {
                        #value = Some(#literal);
                    }
                }),
                None => {
                    let kind = quote!(#inner).to_string().replace(' ', "");
                    self.report.add(
                        &place,
                        format!("The default {default} of the type `{kind}` is not taken yet."),
                        "take it out, and say in the description what is done without the value.",
                    );
                }
            }
        }
        if self.is_filled(kind) {
            lines.extend(quote!(#value.fill();));
        }
        lines
    }

    fn method(&mut self, call: &Call<'_>) -> TokenStream {
        let method = &call.method.signature.ident;
        let output = call.answer();
        let mut lines = TokenStream::new();
        let mut inputs = Vec::new();
        for argument in &call.arguments {
            let (name, kind) = (argument.name, argument.kind);
            let default = argument
                .part
                .schema()
                .and_then(|place| default(self.document, place));
            let default = default
                .filter(|_| is_option(kind))
                .map(|(place, value)| (place, value.clone()))
                .or_else(|| self.nothing(argument));
            let own = self.lines(&quote!(#name), kind, default);
            let changed = (!own.is_empty()).then(|| quote!(mut));
            lines.extend(own);
            let kind = self.code.qualified(kind);
            inputs.push(quote!(#changed #name: #kind));
        }
        let names = call.arguments.iter().map(|argument| argument.name);
        quote! {
            async fn #method(&self, #(#inputs),*) -> #output {
                super::call::reached();
                #lines
                self.0.#method(#(#names),*).await
            }
        }
    }

    /// An object with nothing in it, for a body that was left out: when its members have
    /// defaults and none has to be there, a caller who says nothing means it. An optional
    /// object inside of a body is another thing, since there it says something to leave it out.
    fn nothing(&self, argument: &Argument<'_>) -> Option<(String, Value)> {
        let Part::Body(body) = argument.part else {
            return None;
        };
        let place = body.schema.as_ref().filter(|_| is_option(argument.kind))?;
        let kind = inner(argument.kind);
        let nothing = json!({});
        let is_right = self
            .fields(kind)?
            .iter()
            .any(|field| self.of(field).is_some())
            && takes_nothing(self.document, place)
            && self.literal(kind, &nothing).is_some();
        is_right.then(|| (place.clone(), nothing))
    }

    /// The fields of a structure, whatever name the type has.
    fn fields(&self, kind: &Type) -> Option<&[Field]> {
        match self.form(&self.code.own(kind)?) {
            Form::Struct(fields) => Some(fields),
            Form::Alias(kind) => self.fields(kind),
            Form::Texts(_) | Form::Union(_) => None,
        }
    }

    /// A value of JSON as one of the type, or nothing when the type is not known.
    fn literal(&self, kind: &Type, value: &Value) -> Option<TokenStream> {
        if let Some(own) = self.code.own(kind) {
            let form = self.form(&own);
            let own = format_ident!("{own}");
            return match form {
                Form::Alias(kind) => self.literal(kind, value),
                Form::Struct(fields) => self.object(&own, fields, value),
                Form::Texts(texts) => {
                    let (variant, _) = texts.iter().find(|(_, text)| value == text)?;
                    Some(quote!(service::#own::#variant))
                }
                // The first that takes the value, as the reader of the JSON chooses.
                Form::Union(variants) => variants.iter().find_map(|(variant, types)| {
                    let inner = self.literal(types.first()?, value)?;
                    Some(quote!(service::#own::#variant(#inner)))
                }),
            };
        }
        match (name(kind)?.as_str(), value) {
            ("Option", Value::Null) => Some(quote!(None)),
            ("Option", _) => {
                let inner = self.literal(within(kind)?, value)?;
                Some(quote!(Some(#inner)))
            }
            ("Box", _) => {
                let inner = self.literal(within(kind)?, value)?;
                Some(quote!(Box::new(#inner)))
            }
            ("String", Value::String(text)) if text.is_empty() => Some(quote!(String::new())),
            ("String", Value::String(text)) => Some(quote!(#text.to_owned())),
            ("bool", Value::Bool(value)) => Some(quote!(#value)),
            ("i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64", Value::Number(_)) => {
                whole(value)
            }
            ("f32" | "f64", Value::Number(number)) => {
                let text = format!("{:?}", number.as_f64()?);
                grouped(&text).parse().ok()
            }
            ("Vec", Value::Array(items)) => {
                let inner = within(kind)?;
                let items = items.iter().map(|item| self.literal(inner, item));
                let items: Vec<_> = items.collect::<Option<_>>()?;
                Some(if items.is_empty() {
                    quote!(Vec::new())
                } else {
                    quote!(vec![#(#items),*])
                })
            }
            ("BTreeMap", Value::Object(members)) => {
                let inner = within(kind)?;
                let members = members.iter().map(|(name, value)| {
                    let value = self.literal(inner, value)?;
                    Some(quote!((#name.to_owned(), #value)))
                });
                let members: Vec<_> = members.collect::<Option<_>>()?;
                Some(if members.is_empty() {
                    quote!(BTreeMap::new())
                } else {
                    quote!(BTreeMap::from([#(#members),*]))
                })
            }
            ("Value", _) => {
                let value = json(value)?;
                Some(quote!(serde_json::json!(#value)))
            }
            _ => None,
        }
    }

    fn object(&self, own: &syn::Ident, fields: &[Field], value: &Value) -> Option<TokenStream> {
        let members = value.as_object()?;
        let known = |name: &String| {
            fields
                .iter()
                .any(|field| field.wire == *name && !field.rest)
        };
        let rest = members.iter().filter(|(name, _)| !known(name));
        let rest: Value = rest
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let has_rest = rest.as_object().is_some_and(|rest| !rest.is_empty());
        if has_rest && !fields.iter().any(|field| field.rest) {
            return None;
        }
        let fields = fields.iter().map(|field| {
            let name = &field.name;
            let value = if field.rest {
                Some(&rest)
            } else {
                members.get(&field.wire)
            };
            let literal = self.literal(&field.kind, value.unwrap_or(&Value::Null))?;
            Some(quote!(#name: #literal))
        });
        let fields: Vec<_> = fields.collect::<Option<_>>()?;
        Some(quote!(service::#own { #(#fields),* }))
    }
}

/// Whether an object with nothing in it is surely a value of the schema.
fn takes_nothing(document: &Document, schema: &str) -> bool {
    const UNSURE: [&str; 6] = ["anyOf", "const", "enum", "if", "not", "oneOf"];
    said_of(document, schema).iter().all(|place| {
        let least = document.at(&below(place, "minProperties"));
        document.items(&below(place, "required")).is_empty()
            && least.is_none_or(|least| least.as_f64() == Some(0.0))
            && !UNSURE.iter().any(|key| document.find(place, key).is_some())
    })
}

/// The value as the macro `json!` takes it.
fn json(value: &Value) -> Option<TokenStream> {
    Some(match value {
        Value::Null => quote!(null),
        Value::Bool(value) => quote!(#value),
        Value::String(text) => quote!(#text),
        Value::Number(number) => {
            let kind = match (number.is_i64(), number.is_u64()) {
                (true, _) => "_i64",
                (_, true) => "_u64",
                _ => "_f64",
            };
            let number = grouped(&number.to_string()) + kind;
            number.parse().ok()?
        }
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(json).collect::<Option<_>>()?;
            quote!([#(#items),*])
        }
        Value::Object(members) => {
            let names = members.keys();
            let values: Vec<_> = members.values().map(json).collect::<Option<_>>()?;
            quote!({ #(#names: #values),* })
        }
    })
}

/// Whether the value is a constant, so that to make it costs nothing.
fn is_cheap(literal: &TokenStream) -> bool {
    fn is_constant(value: &Expr) -> bool {
        match value {
            Expr::Lit(_) | Expr::Path(_) => true,
            Expr::Unary(value) => is_constant(&value.expr),
            Expr::Call(call) => {
                let is_some = matches!(&*call.func, Expr::Path(path) if path.path.is_ident("Some"));
                is_some && call.args.iter().all(is_constant)
            }
            _ => false,
        }
    }
    syn::parse2(literal.clone()).is_ok_and(|value| is_constant(&value))
}

/// Whether it is a text, a list or a map without anything in it.
fn is_empty(literal: &TokenStream) -> bool {
    let empty = [
        quote!(String::new()),
        quote!(Vec::new()),
        quote!(BTreeMap::new()),
    ];
    empty
        .iter()
        .any(|empty| empty.to_string() == literal.to_string())
}

/// A whole number, which JSON may write as `20` and as `20.0`.
fn whole(value: &Value) -> Option<TokenStream> {
    let text = value.to_string();
    let text = text.strip_suffix(".0").unwrap_or(&text);
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_whole = !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    let written = grouped(text);
    is_whole.then(|| written.parse().ok()).flatten()
}

/// A number with `_` between the thousands, as it is read best.
pub fn grouped(number: &str) -> String {
    let (sign, number) = match number.strip_prefix('-') {
        Some(number) => ("-", number),
        None => ("", number),
    };
    let end = number.find(|letter: char| !letter.is_ascii_digit());
    let (whole, rest) = number.split_at(end.unwrap_or(number.len()));
    let mut text = String::from(sign);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            text.push('_');
        }
        text.push(digit);
    }
    let Some(fraction) = rest.strip_prefix('.') else {
        return text + rest;
    };
    text.push('.');
    let end = fraction.find(|letter: char| !letter.is_ascii_digit());
    let (digits, rest) = fraction.split_at(end.unwrap_or(fraction.len()));
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && index.is_multiple_of(3) {
            text.push('_');
        }
        text.push(digit);
    }
    text + rest
}
