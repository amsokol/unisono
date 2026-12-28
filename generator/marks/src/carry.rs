//! Goes through a contract and its `OpenAPI` side by side and carries over what the
//! plugin has left out. What has no place there, or has lost it, is a problem.

mod authentication;
mod constants;
mod errors;

use std::collections::{BTreeMap, BTreeSet};

use openapi_mcp_contract::{Document, Problem, below};
use serde_json::{Value, json};

use self::errors::Found;
use crate::constant::Constant;
use crate::model::{Model, targets, text};
use crate::openapi::unfold;
use crate::traits::{self, DEPRECATED, Handling, INPUT, VALUES};

const ONE_BUILD: &str = "give the model.json and the OpenAPI document of one `smithy build`.";
/// The methods that a path of `OpenAPI` may have.
const METHODS: [&str; 8] = [
    "GET", "PUT", "POST", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE",
];
const NO_PLACE: &str =
    "take it out of the contract, or open an issue at https://github.com/amsokol/unisono/issues.";

/// A shape or a member with its traits.
#[derive(Clone)]
struct Owner<'a> {
    id: String,
    value: &'a Value,
}

impl<'a> Owner<'a> {
    fn traits(&self) -> impl Iterator<Item = (&'a str, &'a Value)> + use<'a> {
        let traits = self.value.get("traits").and_then(Value::as_object);
        traits
            .into_iter()
            .flatten()
            .map(|(id, value)| (id.as_str(), value))
    }

    /// The value of a trait of Smithy itself.
    fn get(&self, name: &str) -> Option<&'a Value> {
        let id = format!("smithy.api#{name}");
        self.traits()
            .find_map(|(other, value)| (other == id).then_some(value))
    }

    fn target(&self) -> &'a str {
        text(self.value, "target")
    }

    /// The name of a member in JSON.
    fn wire_name(&self) -> &str {
        let name = self.get("jsonName").and_then(Value::as_str);
        name.unwrap_or_else(|| self.id.rsplit('$').next().unwrap_or_default())
    }
}

/// Where the traits of an owner are written.
struct Place {
    /// The object that takes the marks and the keywords of a schema.
    node: String,
    /// The object that takes the description and the title.
    words: String,
    /// The key of the title, when there is one.
    title: Option<&'static str>,
    /// Whether the object has the keyword `deprecated`.
    has_deprecated: bool,
}

impl Place {
    fn schema(node: &str) -> Self {
        Self {
            node: node.to_owned(),
            words: node.to_owned(),
            title: Some("title"),
            has_deprecated: true,
        }
    }
}

/// Which part of an operation a structure is, with the place of the operation or of
/// the response.
enum Part<'p> {
    Input(&'p str),
    Output(&'p str),
    Error(&'p str, u64),
}

/// What goes through the two files.
struct Carrier<'a> {
    model: &'a Model,
    model_name: &'a str,
    openapi: Document,
    openapi_name: &'a str,
    /// The traits whose value is the only one of a member.
    constants: &'a [Constant],
    /// The names of extensions, each with the trait it stands for.
    names: BTreeMap<String, String>,
    /// The errors that share a status with another one in some operation.
    sharing: BTreeSet<String>,
    /// The shapes that were gone into, each with its schema.
    walked: BTreeSet<(String, String)>,
    /// The shapes and members whose traits have found their place.
    placed: BTreeSet<String>,
    problems: Vec<Problem>,
}

/// Carries what the contract says of the service into the document.
///
/// # Errors
///
/// Everything that has no place in the document or is not known.
pub fn carry(
    (model_name, model): (&str, &Model),
    (openapi_name, openapi): (&str, Document),
    service: &str,
    constants: &[Constant],
) -> Result<Document, Vec<Problem>> {
    let mut carrier = Carrier::new((model_name, model), (openapi_name, openapi), constants);
    carrier.known_constants();
    carrier.service(service);
    if carrier.problems.is_empty() {
        carrier.nothing_is_left(service);
    }
    if carrier.problems.is_empty() {
        Ok(carrier.openapi)
    } else {
        carrier.problems.sort();
        carrier.problems.dedup();
        Err(carrier.problems)
    }
}

impl<'a> Carrier<'a> {
    fn new(
        (model_name, model): (&'a str, &'a Model),
        (openapi_name, openapi): (&'a str, Document),
        constants: &'a [Constant],
    ) -> Self {
        Self {
            model,
            model_name,
            openapi,
            openapi_name,
            constants,
            names: traits::taken(),
            sharing: BTreeSet::new(),
            walked: BTreeSet::new(),
            placed: BTreeSet::new(),
            problems: Vec::new(),
        }
    }

    /// Goes through the service and its operations.
    fn service(&mut self, id: &str) {
        let Some(value) = self
            .model
            .shape(id)
            .filter(|shape| text(shape, "type") == "service")
        else {
            let known = self.model.of_type("service").join(", ");
            let remedy = match known.as_str() {
                "" => "add a service to the contract, it has none.".to_owned(),
                known => format!("name with --service one of its services: {known}."),
            };
            self.tell(id, "The model has no such service.", &remedy);
            return;
        };
        let service = Owner {
            id: id.to_owned(),
            value,
        };
        if value.get("resources").is_some() {
            self.tell(
                id,
                "The service has resources, which are not known here yet.",
                "name their operations in \"operations\" of the service.",
            );
        }
        let place = Place {
            node: String::new(),
            words: "/info".to_owned(),
            title: Some("title"),
            has_deprecated: false,
        };
        self.owners(&[&service], &place, "service");
        let authentication = self.authentication(&service);

        let mut known = self.operations();
        let operations = targets(value, "operations");
        for operation in &operations {
            let errors = self.errors(operation, value);
            self.sharing_of(&errors);
        }
        for operation in operations {
            let place = known.remove(name_of(operation));
            if !self.has_address(operation) {
                continue;
            }
            match place {
                Some(place) => {
                    self.operation(operation, &place, value);
                    if let (Some(owner), Some(of_service)) =
                        (self.shape(operation), &authentication)
                    {
                        self.authentication_of(&owner, &place, of_service);
                    }
                }
                None => self.tell(operation, "OpenAPI does not have the operation.", ONE_BUILD),
            }
        }
        for operation in known.keys() {
            self.problems.push(
                Problem::new(
                    self.openapi_name,
                    "The service of the contract does not have the operation.",
                    ONE_BUILD,
                )
                .of(operation),
            );
        }
    }

    /// The places of the operations by their names.
    fn operations(&self) -> BTreeMap<String, String> {
        let mut operations = BTreeMap::new();
        for path in self.openapi.keys("/paths") {
            let path = below("/paths", &path);
            for method in self.openapi.keys(&path) {
                let place = below(&path, &method);
                let id = self.openapi.text(&place, "operationId");
                if !id.is_empty() {
                    operations.insert(id.to_owned(), place);
                }
            }
        }
        operations
    }

    /// Whether the operation has an address that a path of `OpenAPI` can hold; if not, it
    /// is told why.
    fn has_address(&mut self, id: &str) -> bool {
        let Some(operation) = self.shape(id) else {
            return false;
        };
        let Some(http) = operation.get("http") else {
            self.tell(
                id,
                "The operation has no address.",
                "give it @http; where alone it can be called is said by a mark.",
            );
            return false;
        };
        let (method, uri) = (text(http, "method"), text(http, "uri"));
        if !METHODS.contains(&method) {
            self.tell(
                id,
                &format!("OpenAPI has no method {method}."),
                &format!("use one of {}.", METHODS.join(", ")),
            );
        } else if uri.contains('?') {
            self.tell(
                id,
                "The address has a query, which a path of OpenAPI cannot have.",
                "make it a member with @httpQuery.",
            );
        } else if uri.contains("+}") {
            self.tell(
                id,
                "The address has a label that takes several segments, which a path of OpenAPI cannot have.",
                "make it a label of one segment, or a member with @httpQuery.",
            );
        } else {
            return true;
        }
        false
    }

    fn operation(&mut self, id: &'a str, place: &str, service: &'a Value) {
        let Some(owner) = self.shape(id) else { return };
        let at = Place {
            node: place.to_owned(),
            words: place.to_owned(),
            title: Some("summary"),
            has_deprecated: true,
        };
        self.owners(&[&owner], &at, "operation");

        for input in targets(owner.value, "input") {
            self.part(input, &Part::Input(place));
        }
        let http = owner.get("http");
        let code = http.and_then(|http| http.get("code")?.as_u64());
        let code = code.unwrap_or(200).to_string();
        match self.openapi.find(&below(place, "responses"), &code) {
            Some(response) => {
                for output in targets(owner.value, "output") {
                    self.part(output, &Part::Output(&response));
                }
            }
            None => self.tell(
                id,
                &format!("OpenAPI does not have the status {code} of the operation."),
                ONE_BUILD,
            ),
        }
        for (id, status) in self.errors(id, service) {
            match self
                .openapi
                .find(&below(place, "responses"), &status.to_string())
            {
                Some(response) => self.part(id, &Part::Error(&response, status)),
                None => self.no_error(id, status),
            }
        }
    }

    /// Goes through the structure that is the input, the output or an error.
    fn part(&mut self, id: &'a str, part: &Part<'_>) {
        let Some(owner) = self.shape(id) else { return };
        let members: Vec<_> = self.members(id);
        let has_payload = members
            .iter()
            .any(|member| member.get("httpPayload").is_some());
        let content = match part {
            Part::Input(operation) => below(operation, "requestBody"),
            Part::Output(response) | Part::Error(response, _) => (*response).to_owned(),
        };
        let content = below(&content, "content");
        let schema = self
            .openapi
            .keys(&content)
            .first()
            .map(|media| below(&below(&content, media), "schema"));
        let body = if has_payload {
            None
        } else {
            schema.as_ref().map(|schema| self.openapi.resolve(schema))
        };
        let body = match part {
            Part::Error(response, status) => match self.error_body(id, response, body) {
                Found::Body(body) => Some(body),
                Found::Bare => None,
                Found::Nowhere => {
                    self.no_error(id, *status);
                    return;
                }
            },
            _ => body,
        };

        if let Some(body) = &body {
            self.no_password(body);
        }
        self.constants_of(&owner);
        self.words_of_part(&owner, part, body.as_deref());
        for member in &members {
            self.member_of_part(member, part, schema.as_deref(), body.as_deref());
        }
    }

    /// Writes what is said of the structure itself.
    fn words_of_part(&mut self, owner: &Owner<'a>, part: &Part<'_>, body: Option<&str>) {
        let place = match (body, part) {
            (Some(body), _) => Place::schema(body),
            (None, Part::Input(operation)) => {
                let says = owner.traits().any(|(id, _)| {
                    !matches!(traits::handling(id), Handling::Form | Handling::Nothing)
                });
                if !says {
                    self.placed.insert(owner.id.clone());
                    return;
                }
                Place::schema(&self.openapi.object_at(operation, INPUT))
            }
            (None, Part::Output(response) | Part::Error(response, _)) => Place {
                node: (*response).to_owned(),
                words: (*response).to_owned(),
                title: None,
                has_deprecated: false,
            },
        };
        self.owners(&[owner], &place, "structure");
    }

    /// Goes to a member of the input, the output or an error, wherever it stands.
    fn member_of_part(
        &mut self,
        member: &Owner<'a>,
        part: &Part<'_>,
        schema: Option<&str>,
        body: Option<&str>,
    ) {
        let name = member.id.rsplit('$').next().unwrap_or_default().to_owned();
        let query = member.get("httpQuery").and_then(Value::as_str);
        let header = member.get("httpHeader").and_then(Value::as_str);
        let label = member.get("httpLabel").map(|_| name.as_str());
        if let Some(header) = header
            && !self.header_can_be_said(member, header, part)
        {
            return;
        }
        let beside_the_body = match part {
            Part::Input(operation) => label
                .map(|name| ("path", name))
                .or(query.map(|name| ("query", name)))
                .or(header.map(|name| ("header", name)))
                .map(|(place, name)| self.parameter(operation, place, name)),
            Part::Output(response) | Part::Error(response, _) => {
                header.map(|name| self.openapi.find(&below(response, "headers"), name))
            }
        };
        match beside_the_body {
            Some(Some(place)) => self.beside_the_body(member, &place),
            Some(None) => self.no_member(member),
            None if member.get("httpPayload").is_some() => {
                if self.model.type_of(member.target()) == "blob" {
                    self.tell(
                        &member.id,
                        "The payload is bytes, which a tool of MCP cannot be given.",
                        "put them into a member of the body, where they are written in base64.",
                    );
                    return;
                }
                if let Part::Input(operation) = part {
                    self.required(member, &below(operation, "requestBody"));
                }
                self.member(member, schema.map(str::to_owned));
            }
            None => self.field(member, body),
        }
    }

    /// Whether `OpenAPI` has room for the header; if not, it is told why.
    fn header_can_be_said(&mut self, member: &Owner<'_>, header: &str, part: &Part<'_>) -> bool {
        let passed_over: &[&str] = match part {
            Part::Input(_) => &["Accept", "Authorization", "Content-Type"],
            Part::Output(_) | Part::Error(..) => &["Content-Type"],
        };
        if passed_over
            .iter()
            .any(|name| name.eq_ignore_ascii_case(header))
        {
            self.tell(
                &member.id,
                &format!("OpenAPI passes over a header with the name {header}."),
                "give the header another name, or take the member into the body.",
            );
            return false;
        }
        let owner = member.id.split('$').next().unwrap_or_default();
        if self.sharing.contains(owner) {
            // The plugin mixes such headers up, and drops them in other operations.
            self.tell(
                &member.id,
                "The error shares its status with another, so OpenAPI cannot say whose header this is.",
                "give the error a status of its own, or take the member into the body.",
            );
            return false;
        }
        true
    }

    /// The place of a parameter of the operation.
    fn parameter(&self, operation: &str, place: &str, name: &str) -> Option<String> {
        self.openapi
            .items(&below(operation, "parameters"))
            .into_iter()
            .find(|parameter| {
                self.openapi.text(parameter, "name") == name
                    && self.openapi.text(parameter, "in") == place
            })
    }

    /// Goes to a parameter or to a header of a response, which says of itself what its
    /// schema says too.
    fn beside_the_body(&mut self, member: &Owner<'a>, place: &str) {
        self.required(member, place);
        let shape = self.shape(member.target());
        let is_deprecated = |owner: &Owner<'_>| owner.get("deprecated").is_some();
        if is_deprecated(member) || shape.as_ref().is_some_and(is_deprecated) {
            self.openapi.set(place, "deprecated", json!(true));
        }
        let schema = self.openapi.find(place, "schema");
        self.member(member, schema);
    }

    /// Fails when a member that has to be there is not said to be so.
    fn required(&mut self, member: &Owner<'_>, place: &str) {
        let said = self.openapi.at(place).and_then(|at| at.get("required"));
        if member.get("required").is_some() && said != Some(&json!(true)) {
            self.not_required(member);
        }
    }

    fn not_required(&mut self, member: &Owner<'_>) {
        self.tell(
            &member.id,
            "The member is required in the contract and not in OpenAPI.",
            ONE_BUILD,
        );
    }

    /// Goes to a member that is a property of the object at the place.
    fn field(&mut self, member: &Owner<'a>, object: Option<&str>) {
        let name = member.wire_name().to_owned();
        let place = object.and_then(|object| {
            self.openapi
                .find(&below(object, "properties"), &name)
                .map(|place| (object, place))
        });
        let Some((object, place)) = place else {
            self.no_member(member);
            return;
        };
        let required = self.openapi.at(&below(object, "required"));
        let listed = required
            .and_then(Value::as_array)
            .is_some_and(|names| names.contains(&json!(name)));
        if member.get("required").is_some() && !listed {
            self.not_required(member);
        }
        self.member(member, Some(place));
    }

    fn no_member(&mut self, member: &Owner<'_>) {
        self.tell(&member.id, "OpenAPI does not have the member.", ONE_BUILD);
    }

    /// Goes to the schema of a member, and through it into the shape it targets.
    fn member(&mut self, member: &Owner<'a>, place: Option<String>) {
        let place = place.filter(|place| self.openapi.at(place).is_some_and(Value::is_object));
        let Some(place) = place else {
            self.no_member(member);
            return;
        };
        unfold(&mut self.openapi, &place);
        let schema = self.openapi.resolve(&place);
        let target = member.target();
        let kind = self.model.type_of(target);
        let shape = self.shape(target);
        // A trait of the member goes before the same trait of the shape.
        if schema == place {
            let owners: Vec<_> = [Some(member), shape.as_ref()]
                .into_iter()
                .flatten()
                .collect();
            self.owners(&owners, &Place::schema(&place), kind);
        } else {
            self.owners(&[member], &Place::schema(&place), kind);
            if let Some(shape) = &shape {
                self.owners(&[shape], &Place::schema(&schema), kind);
            }
        }
        self.type_of(member, kind, &schema);
        self.constant(member, kind, &place);
        if shape.is_some() {
            self.inside(target, kind, &schema);
        }
    }

    /// Writes what the plugin leaves out of a type, and fails when it has written
    /// another than the contract has.
    fn type_of(&mut self, member: &Owner<'_>, kind: &str, schema: &str) {
        // The narrow numbers have no format of their own that every generator knows.
        let bounds = match kind {
            "byte" => Some((i16::from(i8::MIN), i16::from(i8::MAX))),
            "short" => Some((i16::MIN, i16::MAX)),
            _ => None,
        };
        for (key, bound) in bounds
            .into_iter()
            .flat_map(|(least, most)| [("minimum", least), ("maximum", most)])
        {
            // A limit of the contract is there already, and is not wider.
            if self.openapi.find(schema, key).is_none() {
                self.openapi.set(schema, key, json!(bound));
            }
        }
        self.no_password(schema);
        let written = self.openapi.text(schema, "type").to_owned();
        let expected = match kind {
            "boolean" => "boolean",
            "bigDecimal" | "double" | "float" => "number",
            "enum" | "string" => "string",
            "list" => "array",
            "map" | "structure" => "object",
            _ => written.as_str(),
        };
        if written != expected {
            let what = format!("OpenAPI gives the value the type {written} instead of {expected}.");
            self.tell(&member.id, &what, ONE_BUILD);
        }
        match kind {
            "bigInteger" => {
                self.openapi.set(schema, "type", json!("integer"));
            }
            // The plugin gives the encoding the name of a format, and generators look
            // for the format.
            "blob" => {
                self.openapi.set(schema, "contentEncoding", json!("base64"));
                self.openapi.set(schema, "format", json!("byte"));
            }
            "byte" | "intEnum" | "integer" | "long" | "short" if written != "integer" => {
                self.tell(
                    &member.id,
                    "OpenAPI does not say that the number is whole.",
                    "set \"useIntegerType\" to true for the plugin openapi in smithy-build.json.",
                );
            }
            "timestamp"
                if written != "string" || self.openapi.text(schema, "format") != "date-time" =>
            {
                self.tell(
                    &member.id,
                    "OpenAPI does not say that the value is a time: it does so only for the format date-time.",
                    "put @timestampFormat(\"date-time\") on the member itself.",
                );
            }
            _ => {}
        }
    }

    /// Takes the format that the plugin gives to every secret out of one that is no text. There
    /// it says nothing, and `x-sensitive` says that it is a secret.
    fn no_password(&mut self, schema: &str) {
        let text = |key| self.openapi.text(schema, key);
        if text("format") == "password" && text("type") != "string" {
            self.openapi.remove(schema, "format");
        }
    }

    /// Goes into a shape, once for each of its schemas.
    fn inside(&mut self, id: &'a str, kind: &str, schema: &str) {
        if !self.walked.insert((id.to_owned(), schema.to_owned())) {
            return;
        }
        if let Some(owner) = self.shape(id) {
            self.constants_of(&owner);
        }
        for member in self.members(id) {
            match (kind, member.id.rsplit('$').next().unwrap_or_default()) {
                ("structure", _) => self.field(&member, Some(schema)),
                ("union", _) => {
                    let choice = self.choice(&member, schema);
                    self.field(&member, choice.as_deref());
                }
                ("enum" | "intEnum", _) => self.value(&member, schema),
                ("list", _) => self.member(&member, Some(below(schema, "items"))),
                ("map", "key") => self.member(&member, Some(below(schema, "propertyNames"))),
                ("map", _) => self.member(&member, Some(below(schema, "additionalProperties"))),
                _ => self.no_member(&member),
            }
        }
    }

    /// The choice of a union that holds the member.
    fn choice(&self, member: &Owner<'_>, schema: &str) -> Option<String> {
        let name = member.wire_name();
        self.openapi
            .items(&below(schema, "oneOf"))
            .into_iter()
            .find(|choice| {
                self.openapi
                    .find(&below(choice, "properties"), name)
                    .is_some()
            })
    }

    /// Writes what is said of a value of an enum. `OpenAPI` has no place for it but an
    /// extension.
    fn value(&mut self, member: &Owner<'a>, schema: &str) {
        let Some(value) = member.get("enumValue") else {
            self.no_member(member);
            return;
        };
        let values = self.openapi.at(&below(schema, "enum"));
        if !values
            .and_then(Value::as_array)
            .is_some_and(|values| values.contains(value))
        {
            self.no_member(member);
            return;
        }
        let says = member
            .traits()
            .any(|(id, _)| !matches!(traits::handling(id), Handling::Form | Handling::Nothing));
        if says {
            let name = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            let values = self.openapi.object_at(schema, VALUES);
            let place = self.openapi.object_at(&values, &name);
            self.owners(&[member], &Place::schema(&place), "enumValue");
        } else {
            self.placed.insert(member.id.clone());
        }
    }

    /// Writes the traits of the owners at the place, or holds them against what is
    /// there. The trait of an owner goes before the same trait of those after it.
    fn owners(&mut self, owners: &[&Owner<'a>], place: &Place, kind: &str) {
        let mut effective: BTreeMap<&str, (&Owner<'_>, &Value)> = BTreeMap::new();
        for owner in owners {
            self.placed.insert(owner.id.clone());
            for (id, value) in owner.traits() {
                effective.entry(id).or_insert((owner, value));
            }
        }
        for (id, (owner, value)) in effective {
            match traits::handling(id) {
                Handling::Mark => self.mark(owner, id, value, &place.node),
                Handling::Description => {
                    self.openapi.set(&place.words, "description", value.clone());
                }
                Handling::Title => match place.title {
                    Some(key) => {
                        self.openapi.set(&place.words, key, value.clone());
                    }
                    None => self.no_place(owner, id),
                },
                Handling::Default => self.default(owner, value, &place.node, kind),
                Handling::Deprecated => {
                    if place.has_deprecated {
                        self.openapi.set(&place.node, "deprecated", json!(true));
                    }
                    if value.as_object().is_some_and(|value| !value.is_empty()) {
                        self.openapi.set(&place.node, DEPRECATED, value.clone());
                    } else if !place.has_deprecated {
                        self.openapi.set(&place.node, DEPRECATED, json!(true));
                    }
                }
                Handling::Limit => self.limit(owner, id, value, &place.node, kind),
                Handling::Authentication | Handling::Form | Handling::Nothing => {}
                Handling::Unknown => self.tell(
                    &owner.id,
                    &format!("The trait {id} is not known here, and what it says could be lost."),
                    NO_PLACE,
                ),
            }
        }
    }

    /// Writes a mark, unless its name stands for something else already.
    fn mark(&mut self, owner: &Owner<'_>, id: &str, value: &Value, place: &str) {
        self.is_on_a_structure(owner, id);
        let (key, value) = traits::extension(self.model, id, value);
        let other = self
            .names
            .entry(key.clone())
            .or_insert_with(|| id.to_owned());
        if other != id {
            let what = format!("The trait {id} would become {key}, which stands for {other}.");
            self.tell(&owner.id, &what, "give the trait another name.");
            return;
        }
        let there = self.openapi.at(place).and_then(|at| at.get(&key));
        if there.is_some_and(|there| *there != value) {
            let what =
                format!("OpenAPI has {key} with another value than the trait {id} gives it.");
            self.tell(&owner.id, &what, "give the trait another name.");
            return;
        }
        if !self.openapi.set(place, &key, value) {
            self.no_place(owner, id);
        }
    }

    /// Writes the default, or holds it against what is there.
    fn default(&mut self, owner: &Owner<'_>, value: &Value, place: &str, kind: &str) {
        // `null` says that there is none, and the plugin writes it as a value. That of a
        // shape says nothing by itself: each member repeats it or takes it back.
        if value.is_null() || !owner.id.contains('$') {
            self.openapi.remove(place, "default");
            return;
        }
        let there = self.openapi.at(place).and_then(|at| at.get("default"));
        match there {
            Some(there) if there == value => {}
            // A time and bytes are written in another way than in the contract.
            None if !matches!(kind, "blob" | "timestamp") => {
                self.openapi.set(place, "default", value.clone());
            }
            _ => self.tell(
                &owner.id,
                "OpenAPI has another default than the contract.",
                "leave the default to the logic of the server.",
            ),
        }
    }

    /// Fails when a limit is not in `OpenAPI` as it is in the contract. A limit of a
    /// member takes the place of that of its shape, and the plugin mixes the two.
    fn limit(&mut self, owner: &Owner<'_>, id: &str, value: &Value, place: &str, kind: &str) {
        let yes = json!(true);
        let (least, most) = (value.get("min"), value.get("max"));
        let limits: &[(&str, Option<&Value>)] = match (id, kind) {
            ("smithy.api#length", "string") => &[("minLength", least), ("maxLength", most)],
            ("smithy.api#length", "list") => &[("minItems", least), ("maxItems", most)],
            ("smithy.api#length", "map") => &[("minProperties", least), ("maxProperties", most)],
            ("smithy.api#range", _) => &[("minimum", least), ("maximum", most)],
            ("smithy.api#pattern", _) => &[("pattern", Some(value))],
            ("smithy.api#uniqueItems", _) => &[("uniqueItems", Some(&yes))],
            _ => &[],
        };
        let mut kept = !limits.is_empty();
        for (key, limit) in limits {
            let there = self.openapi.at(place).and_then(|at| at.get(key));
            match limit {
                Some(limit) => kept &= there.is_some_and(|there| there == *limit),
                None => self.openapi.remove(place, key),
            }
        }
        if !kept {
            let what = format!("OpenAPI does not have the limit {id} as the contract has it.");
            self.tell(
                &owner.id,
                &what,
                "put the limit on the shape that the member targets, or on another type of shape.",
            );
        }
    }

    /// Checks that no shape and no member that the service reaches was passed by. The
    /// ways through the document are many, so this one goes through the contract alone.
    fn nothing_is_left(&mut self, service: &str) {
        let mut reached = BTreeSet::new();
        let mut next = vec![service];
        while let Some(id) = next.pop() {
            let Some(value) = self.model.shape(id) else {
                continue;
            };
            if !reached.insert(id) {
                continue;
            }
            for key in ["operations", "errors", "input", "output"] {
                next.extend(targets(value, key));
            }
            let members = self.members(id);
            next.extend(members.iter().map(Owner::target));
            let owner = Owner {
                id: id.to_owned(),
                value,
            };
            for owner in members.into_iter().chain([owner]) {
                if !self.placed.contains(&owner.id) && owner.traits().next().is_some() {
                    self.tell(&owner.id, "Its traits have no place in OpenAPI.", NO_PLACE);
                }
            }
        }
    }

    fn shape(&self, id: &str) -> Option<Owner<'a>> {
        Some(Owner {
            id: id.to_owned(),
            value: self.model.shape(id)?,
        })
    }

    fn members(&self, id: &str) -> Vec<Owner<'a>> {
        let members = self.model.members(id).into_iter();
        members
            .map(|(name, value)| Owner {
                id: format!("{id}${name}"),
                value,
            })
            .collect()
    }

    fn no_place(&mut self, owner: &Owner<'_>, id: &str) {
        let what = format!("The trait {id} has no place in OpenAPI.");
        self.tell(&owner.id, &what, NO_PLACE);
    }

    fn tell(&mut self, id: &str, what: &str, remedy: &str) {
        self.problems
            .push(Problem::new(self.model_name, what, remedy).of(id));
    }
}

/// The name of a shape, by which `OpenAPI` knows an operation and an error. A service may
/// give new names to other shapes only.
fn name_of(id: &str) -> &str {
    id.split_once('#').map_or(id, |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use openapi_mcp_contract::Source;

    use super::Carrier;
    use crate::{model, openapi};

    /// No contract that is known gets so far: this is what tells of a mistake in the
    /// ways through the document.
    #[test]
    fn what_was_passed_by_is_told() {
        let source = |name, text| Source { name, text };
        let shapes = include_str!("../tests/refused/model.json");
        let shapes = model::read(source("model.json", shapes)).unwrap();
        let document = include_str!("../tests/refused/openapi.json");
        let document = openapi::read(source("openapi.json", document)).unwrap();
        let mut carrier = Carrier::new(("model.json", &shapes), ("openapi.json", document), &[]);

        carrier.service("example.library#Library");
        carrier.nothing_is_left("example.library#Library");
        assert_eq!(carrier.problems, []);

        assert!(carrier.placed.remove("example.library#Genre$CRIME"));
        carrier.nothing_is_left("example.library#Library");
        let told: Vec<_> = carrier.problems.iter().map(ToString::to_string).collect();
        assert_eq!(
            told,
            ["model.json: example.library#Genre$CRIME
  Its traits have no place in OpenAPI.
  What to do: take it out of the contract, or open an issue at https://github.com/amsokol/unisono/issues."]
        );
    }
}
