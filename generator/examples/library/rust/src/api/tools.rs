// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The tools of MCP.

use std::{fmt::Write as _, sync::LazyLock};

use axum::{
    body::to_bytes,
    http::{
        Extensions, HeaderMap, StatusCode,
        header::{CONTENT_LENGTH, CONTENT_TYPE},
        request::Parts,
    },
    response::Response,
};
use jsonschema::error::ValidationErrorKind;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
        ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value, json};
use serde_path_to_error::Segment;

use super::{
    Defaults, Host, Logic, OPERATIONS, Operation, Refusal,
    call::{answer, is_shown},
    calls::{Calls, INSTRUCTIONS, NAME, SUMS, VERSION},
    service::InvalidParameter,
    whole::sum,
    wrong::{add, right},
};

/// The answer to a call, or why its arguments are not taken.
pub(super) type Answer = Result<Response, Refusal>;

/// The operations that can be called over MCP. A server of `rmcp` takes it as its handler.
#[derive(Clone, Debug)]
pub struct Tools<T, H> {
    logic: Defaults<T>,
    host: H,
}

impl<T: Logic, H: Host> Tools<T, H> {
    pub(super) const fn new(logic: Defaults<T>, host: H) -> Self {
        Self { logic, host }
    }
}

struct Entry {
    operation: &'static Operation,
    tool: Tool,
    check: jsonschema::Validator,
}

const TOLD: &str = include_str!("tools.json");

/// The code does not compile with another `tools.json` than the one that was written with it:
/// have openapi-mcp-rust write it anew.
#[allow(long_running_const_eval, reason = "a contract can have many tools")]
const TOOLS_JSON_IS_AS_IT_WAS_WRITTEN: [(); 1] = [(); is_written(TOLD) as usize];

/// Whether it is the text that was written, with whatever ends of the lines.
const fn is_written(text: &str) -> bool {
    let sum = sum(text.as_bytes());
    sum == SUMS[0] || sum == SUMS[1]
}

static TOOLS: LazyLock<Result<Vec<Entry>, String>> = LazyLock::new(|| {
    let [()] = TOOLS_JSON_IS_AS_IT_WAS_WRITTEN;
    entries(TOLD)
});

/// The tools, or why there are none: a client is not told of an empty list then.
fn told() -> Result<&'static [Entry], ErrorData> {
    let tools = TOOLS.as_deref();
    tools.map_err(|error| ErrorData::internal_error(format!("tools.json: {error}"), None))
}

/// The tools that stand in a text, each with its operation.
fn entries(text: &str) -> Result<Vec<Entry>, String> {
    let tools: Vec<Tool> = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let entries = tools.into_iter().map(|tool| {
        let mut operations = OPERATIONS.iter();
        let operation = operations.find(|operation| operation.tool == Some(&*tool.name));
        let operation =
            operation.ok_or_else(|| format!("no operation has the tool `{}`", tool.name))?;
        let check = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .should_validate_formats(true)
            .with_pattern_options(jsonschema::PatternOptions::regex())
            .build(&Value::Object((*tool.input_schema).clone()))
            .map_err(|error| format!("the schema of `{}` cannot be used: {error}", tool.name))?;
        Ok(Entry {
            operation,
            tool,
            check,
        })
    });
    let entries: Vec<Entry> = entries.collect::<Result<_, String>>()?;
    for name in OPERATIONS.iter().filter_map(|operation| operation.tool) {
        if !entries.iter().any(|entry| entry.tool.name == name) {
            return Err(format!("the tool `{name}` is not there"));
        }
    }
    Ok(entries)
}

impl<T: Logic, H: Host> ServerHandler for Tools<T, H> {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().build();
        let info =
            ServerConfig::new(capabilities).with_server_info(Implementation::new(NAME, VERSION));
        if INSTRUCTIONS.is_empty() {
            info
        } else {
            info.with_instructions(INSTRUCTIONS)
        }
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let request = request(&context);
        let mut tools = Vec::new();
        for entry in told()? {
            if is_shown(&self.host, entry.operation, &request).await {
                tools.push(entry.tool.clone());
            }
        }
        let mut list = ListToolsResult::with_all_items(tools);
        // Another caller may see other tools.
        list.cache_scope = Some(CacheScope::Private);
        Ok(list)
    }

    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(entry) = told()?.iter().find(|entry| entry.tool.name == call.name) else {
            let unknown = format!("Unknown tool: {}", call.name);
            return Err(ErrorData::invalid_params(unknown, None));
        };
        let request = request(&context);
        let operation = entry.operation;
        let arguments = call.arguments.unwrap_or_default();
        let way = || async {
            let arguments = checked(entry, arguments.clone())?;
            Calls::run(&self.logic, operation, arguments).await
        };
        let response = answer(&self.host, operation, request, way).await;
        Ok(result(operation, response).await.into())
    }
}

/// What the program has put into the extensions of the request.
fn request(context: &RequestContext<RoleServer>) -> Extensions {
    match context.extensions.get::<Parts>() {
        Some(parts) => parts.extensions.clone(),
        None => Extensions::new(),
    }
}

/// The arguments of a call.
pub(super) struct Arguments(JsonObject);

impl Arguments {
    /// The argument with the name.
    pub(super) fn take<V: DeserializeOwned>(&mut self, name: &str) -> Result<V, Refusal> {
        read(name, self.0.remove(name).unwrap_or(Value::Null))
    }

    /// The members of the body: all that is left.
    pub(super) fn rest<V: DeserializeOwned>(self) -> Result<V, Refusal> {
        read("", Value::Object(self.0))
    }

    /// The members of a body that may be left out.
    pub(super) fn rest_if_any<V: DeserializeOwned>(self) -> Result<Option<V>, Refusal> {
        if self.0.is_empty() {
            Ok(None)
        } else {
            self.rest().map(Some)
        }
    }
}

fn read<V: DeserializeOwned>(name: &str, mut value: Value) -> Result<V, Refusal> {
    let read = serde_path_to_error::deserialize(&value).or_else(|_| {
        // Only now, since a number that may have a fraction, or may be anything, is to come as
        // it was sent. When one beside it has to be changed, it is too.
        unfractioned(&mut value);
        serde_path_to_error::deserialize(&value)
    });
    // The reason itself would hold the value, which may be a secret.
    read.map_err(|error: serde_path_to_error::Error<_>| {
        let mut location = String::new();
        if !name.is_empty() {
            let _ = write!(location, "/{}", pointer(name));
        }
        for step in error.path() {
            let _ = match step {
                Segment::Seq { index } => write!(location, "/{index}"),
                Segment::Map { key } => write!(location, "/{}", pointer(key)),
                // What is wrong lies deeper, and this is as near as it is known.
                Segment::Enum { .. } | Segment::Unknown => break,
            };
        }
        let error = InvalidParameter {
            code: "format".to_owned(),
            location,
            message: "a value does not fit its format, such as a number that is too large"
                .to_owned(),
        };
        refusal(vec![error])
    })
}

/// A name as it stands in a location.
fn pointer(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// Holds the arguments against the schema of the tool, before the logic sees them.
fn checked(entry: &Entry, arguments: JsonObject) -> Result<Arguments, Refusal> {
    let whole = Value::Object(arguments);
    // As many problems at once as over HTTP, with codes of the same kind. The text says more,
    // since a model corrects its call by it, but holds no value, which may be a secret.
    let mut errors = Vec::new();
    for error in entry.check.iter_errors(&whole) {
        let mut location = error.instance_path().to_string();
        if let ValidationErrorKind::Required { property } = error.kind() {
            let property = property.as_str().unwrap_or_default();
            location = format!("{location}/{}", pointer(property));
        }
        let wrong = InvalidParameter {
            code: snake(error.kind().keyword()),
            location,
            message: right(&error).unwrap_or_else(|| error.masked().to_string()),
        };
        add(&mut errors, wrong);
        if errors.len() == 16 {
            break;
        }
    }
    errors.sort_by(|left, right| left.location.cmp(&right.location));
    match whole {
        Value::Object(arguments) if errors.is_empty() => Ok(Arguments(arguments)),
        _ => Err(refusal(errors)),
    }
}

/// Writes `5` for `5.0`. For JSON Schema both are an integer, and for a type of Rust only the
/// first is.
fn unfractioned(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(unfractioned),
        Value::Object(members) => members.values_mut().for_each(unfractioned),
        Value::Number(number) if number.is_f64() => {
            let whole = number.as_f64().filter(|number| number.fract() == 0.0);
            let digits = whole.map_or_default(|whole| format!("{whole:.0}"));
            // A larger one stays as it is.
            if let Ok(whole) = digits.parse::<i64>() {
                *number = Number::from(whole);
            } else if let Ok(whole) = digits.parse::<u64>() {
                *number = Number::from(whole);
            }
        }
        _ => {}
    }
}

/// `min_length` for `minLength`, as over HTTP.
fn snake(keyword: &str) -> String {
    let mut text = String::new();
    for letter in keyword.chars() {
        if letter.is_ascii_uppercase() {
            text.push('_');
        }
        text.push(letter.to_ascii_lowercase());
    }
    text
}

/// The same refusal as over HTTP.
fn refusal(errors: Vec<InvalidParameter>) -> Refusal {
    Refusal {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "request_validation_failed".to_owned(),
        errors,
    }
}

/// The answer over HTTP as the result of a tool: a good one by its members, an error by
/// its text.
async fn result(operation: &Operation, response: Response) -> CallToolResult {
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, usize::MAX).await.unwrap_or_default();
    if parts.status.is_success() {
        return good(operation, parts.status, &parts.headers, &body);
    }
    let mut text = parts.status.to_string();
    for (name, value) in &parts.headers {
        if name != CONTENT_TYPE && name != CONTENT_LENGTH {
            let value = String::from_utf8_lossy(value.as_bytes());
            let _ = write!(text, "\n{name}: {value}");
        }
    }
    if !body.is_empty() {
        let _ = write!(text, "\n{}", String::from_utf8_lossy(&body));
    }
    CallToolResult::error(vec![ContentBlock::text(text)])
}

fn good(
    operation: &Operation,
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
) -> CallToolResult {
    let body = serde_json::from_slice::<Value>(body).ok();
    if operation.headers.is_empty() {
        return body.map_or_else(
            || CallToolResult::success(vec![ContentBlock::text(status.to_string())]),
            CallToolResult::structured,
        );
    }
    let mut members = match body {
        Some(Value::Object(members)) if !operation.answer_apart => members,
        Some(body) => Map::from_iter([("body".to_owned(), body)]),
        None => Map::new(),
    };
    for (name, is_json) in operation.headers {
        let Some(value) = headers.get(*name) else {
            continue;
        };
        let text = String::from_utf8_lossy(value.as_bytes());
        let value = serde_json::from_str(&text).ok().filter(|_| *is_json);
        members.insert((*name).to_owned(), value.unwrap_or_else(|| json!(text)));
    }
    CallToolResult::structured(Value::Object(members))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{OPERATIONS, TOLD, TOOLS, entries, is_written};

    #[test]
    fn every_tool_is_there() {
        let named = OPERATIONS
            .iter()
            .filter(|operation| operation.tool.is_some());
        let tools = TOOLS.as_ref().map(Vec::len);
        assert_eq!(tools, Ok(named.count()));
    }

    #[test]
    fn a_change_in_the_tools_is_seen() {
        let unix = TOLD.replace("\r\n", "\n");
        assert!(is_written(&unix));
        assert!(is_written(&unix.replace('\n', "\r\n")));
        assert!(!is_written(&unix.replacen('[', "[ ", 1)));
        assert!(!is_written(&unix.replace(']', "")));
        assert!(!is_written(""));
    }

    #[test]
    fn tools_that_cannot_be_read_are_not_passed_over() {
        let other = json!([{ "name": "", "inputSchema": { "type": "object" } }]);
        let mut texts = vec!["[{".to_owned(), other.to_string()];
        let mut all: Vec<Value> = serde_json::from_str(TOLD).unwrap_or_default();
        if let Some(tool) = all.first_mut() {
            tool["inputSchema"] = json!({ "type": "object", "pattern": "(" });
            texts.push(json!(all).to_string());
            all.remove(0);
            texts.push(json!(all).to_string());
        }
        for text in texts {
            assert!(entries(&text).is_err(), "{text}");
        }
    }
}
