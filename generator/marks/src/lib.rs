//! Carries into an `OpenAPI` document what the plugin of Smithy leaves out of it: marks,
//! descriptions and defaults. What has no place there stops it, so that nothing of a
//! contract is lost in silence.

mod carry;
mod constant;
mod model;
mod openapi;
mod traits;

use openapi_mcp_contract::{Problem, Refusal, Source};

pub use constant::Constant;

/// Completes the `OpenAPI` document of a service.
///
/// `model` is the `model.json` and `openapi` the document that one `smithy build`
/// writes, `service` the ID of the service, and `constants` the traits whose value is the
/// only one of a member. The answer is the text of the whole document.
///
/// # Errors
///
/// A [`Refusal`] with everything that was found, not only the first of it.
pub fn complete(
    model: Source<'_>,
    openapi: Source<'_>,
    service: &str,
    constants: &[Constant],
) -> Result<String, Refusal> {
    let read = (model::read(model), openapi::read(openapi));
    let (shapes, document) = match read {
        (Ok(shapes), Ok(document)) => (shapes, document),
        (shapes, document) => {
            let mut problems = shapes.err().unwrap_or_default();
            problems.extend(document.err());
            return Err(problems.into());
        }
    };
    let whole = carry::carry(
        (model.name, &shapes),
        (openapi.name, document),
        service,
        constants,
    )?;
    whole.write().map_err(|error| {
        let what = format!("The document cannot be written: {error}.");
        let remedy = "open an issue at https://github.com/amsokol/unisono/issues.";
        vec![Problem::new(openapi.name, what, remedy)].into()
    })
}
