//! A component: a contract and the logic behind it.

use std::{fmt, pin::Pin, sync::Arc};

use axum::Router;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{CallToolRequestParams, CallToolResponse, ListToolsResult},
    service::RequestContext,
};

use crate::{
    call::Host,
    contract::{Contract, Misfit},
    neighbour::Neighbours,
};

type Make = Box<dyn FnOnce(&mut Neighbours<'_>) -> Service + Send>;

/// A component, as an application takes it into its program.
pub struct Component {
    pub(crate) name: &'static str,
    pub(crate) make: Make,
}

impl Component {
    /// A component with this name, by which others find it. `make` gets the clients of the
    /// neighbours that its logic needs, and joins the logic with the contract.
    pub fn new(
        name: &'static str,
        make: impl FnOnce(&mut Neighbours<'_>) -> Service + Send + 'static,
    ) -> Self {
        let make = Box::new(make);
        Self { name, make }
    }
}

impl fmt::Debug for Component {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Component")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The contract of a component, joined with its logic. [`service!`](crate::service!) makes it.
pub struct Service {
    pub(crate) contract: Box<dyn FnOnce(&'static str) -> Result<Contract, Misfit>>,
    pub(crate) tools: Box<dyn FnOnce(Host) -> Arc<dyn Tools>>,
    pub(crate) routes: Box<dyn FnOnce(Host) -> Router>,
    pub(crate) routes_to_neighbours: Box<dyn FnOnce(Host) -> Router>,
}

impl Service {
    /// Joins what the generated code gives. All of it is made when it is known what stands
    /// around the calls.
    #[doc(hidden)]
    pub fn new<Handler: ServerHandler>(
        contract: impl FnOnce(&'static str) -> Result<Contract, Misfit> + 'static,
        tools: impl FnOnce(Host) -> Handler + 'static,
        routes: impl FnOnce(Host) -> Router + 'static,
        routes_to_neighbours: impl FnOnce(Host) -> Router + 'static,
    ) -> Self {
        Self {
            contract: Box::new(contract),
            tools: Box::new(move |host| Arc::new(tools(host))),
            routes: Box::new(routes),
            routes_to_neighbours: Box::new(routes_to_neighbours),
        }
    }
}

impl fmt::Debug for Service {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Service").finish_non_exhaustive()
    }
}

type Told<'a, Done> = Pin<Box<dyn Future<Output = Result<Done, ErrorData>> + Send + 'a>>;

/// The tools of one component. `ServerHandler` itself cannot stand in one list with those of
/// other components.
pub(crate) trait Tools: Send + Sync {
    fn list(&self, context: RequestContext<RoleServer>) -> Told<'_, ListToolsResult>;
    fn call(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Told<'_, CallToolResponse>;
}

impl<Handler: ServerHandler> Tools for Handler {
    fn list(&self, context: RequestContext<RoleServer>) -> Told<'_, ListToolsResult> {
        Box::pin(self.list_tools(None, context))
    }

    fn call(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Told<'_, CallToolResponse> {
        Box::pin(self.call_tool(call, context))
    }
}

/// Joins the generated code of a component with the framework. `service!(api, "../openapi.json")`
/// stands beside `mod api` and gives the function `service(logic)`, which makes the
/// [`Service`](crate::Service) for [`Component::new`](crate::Component::new). The document is the
/// one that the code was generated from, and its place is told from the file in which this
/// stands.
///
/// The generator writes the same names for every contract, but each time as types of their own.
/// So this is a macro.
#[macro_export]
macro_rules! service {
    ($generated:ident, $document:literal) => {
        impl $generated::Host for $crate::generated::Host {
            fn shows(
                &self,
                _: &'static $generated::Operation,
                _: &::axum::http::Extensions,
            ) -> impl ::std::future::Future<Output = bool> + Send {
                ::std::future::ready(true)
            }

            async fn call(
                &self,
                operation: &'static $generated::Operation,
                request: ::axum::http::Extensions,
                proceed: $generated::Proceed<'_>,
            ) -> ::axum::response::Response {
                let rest = |request| proceed.run(request);
                $crate::generated::Host::call(self, operation.id, request, rest).await
            }

            fn refuse(
                &self,
                _: &'static $generated::Operation,
                refusal: $generated::Refusal,
            ) -> ::axum::response::Response {
                let faults = refusal
                    .errors
                    .into_iter()
                    .map(|error| $crate::generated::Fault {
                        place: error.location,
                        message: error.message,
                    });
                let faults: ::std::vec::Vec<_> = faults.collect();
                $crate::generated::Host::refuse(self, refusal.status, &faults)
            }
        }

        /// The service of the contract with this logic behind it.
        fn service<Logic: $generated::Logic>(logic: Logic) -> $crate::Service {
            let contract = |component| {
                let listed = |operation: &$generated::Operation| $crate::generated::Listed {
                    name: operation.id,
                    method: operation.method,
                    path: operation.path,
                    over_http: operation.over_http,
                    tool: operation.tool,
                };
                let operations: ::std::vec::Vec<_> =
                    $generated::OPERATIONS.iter().map(listed).collect();
                $crate::generated::Contract::read(component, include_str!($document), &operations)
            };
            let (for_tools, for_routes) = (logic.clone(), logic.clone());
            $crate::Service::new(
                contract,
                move |host| $generated::Service::new(for_tools, host).tools(),
                move |host| $generated::Service::new(for_routes, host).routes(),
                move |host| $generated::Service::new(logic, host).routes_to_neighbours(),
            )
        }
    };
}
