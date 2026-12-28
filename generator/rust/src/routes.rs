//! The routes that openapi-to-rust wrote. Ours ask who enters and then hand the request to
//! them, and they look at its address once more. So an operation that is not for HTTP can
//! have no route there: a request for another operation would come to it.

use std::ops::Range;

use quote::format_ident;
use syn::{Expr, ExprLit, ExprMethodCall, Ident, Item, Lit, Path, Stmt, spanned::Spanned as _};

use crate::code::{Files, ROUTER, Unknown, bare, parsed};

/// The route of an operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    /// The method of HTTP, in capitals.
    pub method: String,
    /// The address, as axum takes it. The document may write more of it: `/{name}.json` is
    /// `/{name}` there, and the function looks at the rest.
    pub address: String,
    /// The function that it leads to.
    pub handler: String,
    /// Where it stands in the file.
    place: Range<usize>,
}

/// The name of the function for a method of an interface.
pub fn handler(method: &syn::Ident) -> String {
    format!("{}_handler", bare(method))
}

/// Reads the routes.
///
/// # Errors
///
/// What is written otherwise than this program knows.
pub fn routes(files: &Files) -> Result<Vec<Route>, Unknown> {
    let text = files.get(ROUTER).map_or("", String::as_str);
    let mut routes = Vec::new();
    for item in parsed(files, ROUTER)?.items {
        let Item::Fn(function) = item else { continue };
        let Some(Stmt::Expr(end, None)) = function.block.stmts.last() else {
            continue;
        };
        // They stand in a chain, `Router::new().route(…).route(…)`, the last one outside.
        let mut left = end;
        while let Expr::MethodCall(call) = left {
            if call.method == "route" {
                let route = route(text, call);
                routes.push(route.ok_or_else(|| {
                    format!("{ROUTER} has a route of a form that is not known here")
                })?);
            }
            left = &call.receiver;
        }
    }
    routes.sort_by_key(|route| route.place.start);
    Ok(routes)
}

/// Reads `.route("/books", ::axum::routing::get(list_books_handler::<T>))`.
fn route(text: &str, call: &ExprMethodCall) -> Option<Route> {
    let mut arguments = call.args.iter();
    let (Some(address), Some(way), None) = (arguments.next(), arguments.next(), arguments.next())
    else {
        return None;
    };
    let Expr::Lit(ExprLit {
        lit: Lit::Str(address),
        ..
    }) = address
    else {
        return None;
    };
    let Expr::Call(way) = way else { return None };
    let last = |value: &Expr| match value {
        Expr::Path(path) => last(&path.path),
        _ => None,
    };
    let handler = way.args.first().filter(|_| way.args.len() == 1)?;
    let start = call.dot_token.spans.first()?.byte_range().start;
    let end = call.paren_token.span.close().byte_range().end;
    Some(Route {
        method: last(&way.func)?.to_ascii_uppercase(),
        address: address.value(),
        handler: last(handler)?,
        // With the space before it, so that no empty line is left.
        place: text.get(..start)?.trim_end().len()..end,
    })
}

fn last(path: &Path) -> Option<String> {
    let name = &path.segments.last()?.ident;
    Some(bare(name))
}

/// The name of the function that makes the routes for neighbours, beside the one that makes
/// those for everybody.
pub fn to_neighbours(router: &Ident) -> Ident {
    format_ident!("{router}_to_neighbours")
}

/// The functions that make the routes for neighbours: those of these names, as they stand in
/// the file before any route is taken out.
///
/// # Errors
///
/// What is written otherwise than this program knows.
pub fn for_neighbours(files: &Files, routers: &[&Ident]) -> Result<String, Unknown> {
    let text = files.get(ROUTER).map_or("", String::as_str);
    let mut functions = String::new();
    for item in parsed(files, ROUTER)?.items {
        let Item::Fn(function) = item else { continue };
        let name = &function.sig.ident;
        if !routers.contains(&name) {
            continue;
        }
        let from = function.vis.span().byte_range().start;
        let (before, after) = (name.span().byte_range(), function.block.span().byte_range());
        let (Some(head), Some(rest)) = (
            text.get(from..before.start),
            text.get(before.end..after.end),
        ) else {
            return Err(format!("{ROUTER} cannot be cut at `{name}`"));
        };
        let name = to_neighbours(name).to_string();
        functions.push_str("/// The same for neighbours: every operation has its route.\n");
        functions.extend([head, name.as_str(), rest, "\n"]);
    }
    Ok(functions)
}

/// Takes the routes to all other functions than these out of the file.
///
/// # Errors
///
/// What is written otherwise than this program knows.
pub fn keep(files: &mut Files, handlers: &[String]) -> Result<(), Unknown> {
    let mut found = routes(files)?;
    found.retain(|route| !handlers.contains(&route.handler));
    if let Some(text) = files.get_mut(ROUTER) {
        // From the end, so that the places before stay as they are.
        for route in found.iter().rev() {
            text.replace_range(route.place.clone(), "");
        }
    }
    let left = routes(files)?;
    let mut left: Vec<_> = left.iter().map(|route| &route.handler).collect();
    let mut wanted: Vec<_> = handlers.iter().collect();
    left.sort();
    wanted.sort();
    if left == wanted {
        Ok(())
    } else {
        Err(format!("{ROUTER} has other routes than it should"))
    }
}

#[cfg(test)]
mod tests {
    use super::{keep, routes};
    use crate::code::{Files, ROUTER};

    const CODE: &str = r#"
pub fn a_router<T>(api: T) -> ::axum::Router {
    ::axum::Router::new()
        .route("/books", ::axum::routing::get(list_handler::<T>))
        .route("/books/{name}", ::axum::routing::head(look_handler::<T>))
        .layer(::axum::extract::DefaultBodyLimit::max(2usize))
        .with_state(api)
}
pub fn b_router<T>(api: T) -> ::axum::Router {
    ::axum::Router::new().route("/a", ::axum::routing::put(put_handler::<T>)).with_state(api)
}
pub fn router<T>(a: T, b: T) -> ::axum::Router { a_router(a).merge(b_router(b)) }
"#;

    fn files(code: &str) -> Files {
        Files::from([(ROUTER.to_owned(), code.to_owned())])
    }

    #[test]
    fn a_route_is_what_axum_gets() {
        let found = routes(&files(CODE)).unwrap();
        let found: Vec<_> = found
            .iter()
            .map(|route| (&*route.method, &*route.address, &*route.handler))
            .collect();
        let expected = [
            ("GET", "/books", "list_handler"),
            ("HEAD", "/books/{name}", "look_handler"),
            ("PUT", "/a", "put_handler"),
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn a_route_goes_without_a_trace() {
        let mut files = files(CODE);
        keep(&mut files, &["list_handler".to_owned()]).unwrap();
        let look = r#"
        .route("/books/{name}", ::axum::routing::head(look_handler::<T>))"#;
        let put = r#".route("/a", ::axum::routing::put(put_handler::<T>))"#;
        let expected = CODE.replace(look, "").replace(put, "");
        assert_eq!(files.get(ROUTER), Some(&expected));
    }

    #[test]
    fn another_form_of_a_route_is_not_known() {
        for other in [
            r#".route("/a", get(a_handler).post(b_handler))"#,
            ".route(A, get(a_handler))",
            r#".route("/a", get(|| async {}))"#,
        ] {
            let code = format!("fn router() -> Router {{ Router::new(){other} }}");
            let said = routes(&files(&code)).unwrap_err();
            let expected = "server/router.rs has a route of a form that is not known here";
            assert_eq!(said, expected, "{other}");
        }
        let said = keep(&mut files(CODE), &["lend_handler".to_owned()]).unwrap_err();
        assert_eq!(said, "server/router.rs has other routes than it should");
    }
}
