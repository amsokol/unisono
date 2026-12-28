//! A program: the contracts that it knows, the extensions that carry them out, its components, and
//! what of them is open.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    middleware::{self, Next as NextLayer},
    response::{IntoResponse as _, Response},
};
use connectrpc::{
    ConnectError, ConnectRpcService, DeadlinePolicy, Interceptor, Next, RequestHead, Router,
    async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use connectrpc_mcp::{Server, ToolError};
use http::Uri;

use crate::{
    Contract, Extension, Method, Neighbour, Open,
    contract::{Methods, read},
    current,
    limits::KeepLimits,
    panic::Panics,
    problem::Problems,
    serve::{AT_MOST, USUALLY},
};

/// The address of MCP.
pub(crate) const MCP: &str = "/mcp";

/// Why a program does not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    /// The generated constant is not what the generator writes.
    #[error("A contract cannot be read: {0}")]
    Contract(String),
    /// The contract would promise what the program does not keep.
    #[error("{place} has the option {option}, and no extension of the program carries it out")]
    NobodyCarriesOut {
        /// The path of the method, or the name of what else has the option.
        place: String,
        /// The full name of the option.
        option: String,
    },
    /// An extension wants more of the contract.
    #[error("{method}: {why}")]
    Method {
        /// The path of the method.
        method: String,
        /// What is wrong with it.
        why: String,
    },
    /// The program was not given the contract of the component.
    #[error("The program does not know the contract of {0}")]
    UnknownMethod(String),
    /// The address of a neighbour is one that the program cannot call.
    #[error("A neighbour is reached at http://…, and this is {0}")]
    Address(Uri),
    /// The methods cannot be tools of MCP.
    #[error(transparent)]
    Tool(#[from] ToolError),
}

/// What all components of a program have in common.
#[derive(Clone)]
pub struct Program {
    itself: (&'static str, &'static str),
    contracts: Arc<[Contract]>,
    pub(crate) methods: Arc<Methods>,
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
}

/// A component that is ready to answer.
#[derive(Clone)]
pub struct Component {
    pub(crate) service: ConnectRpcService<Router>,
}

impl Program {
    /// A program with its name and version, the contracts of all its components and of all their
    /// neighbours, and the extensions. The first of them stands outside: it sees a call first and
    /// its answer last.
    ///
    /// # Errors
    ///
    /// When nobody carries an option of a contract out, or an extension wants more of a contract.
    pub fn new(
        name: &'static str,
        version: &'static str,
        contracts: &[Contract],
        mut extensions: Vec<Arc<dyn Extension>>,
    ) -> Result<Self, StartError> {
        extensions.push(Arc::new(Problems));
        let carried_out: Vec<&str> = extensions
            .iter()
            .flat_map(|one| one.options())
            .copied()
            .collect();
        let methods = read(contracts, &carried_out)?;
        for method in methods.values() {
            for extension in &extensions {
                extension.check(method).map_err(|why| StartError::Method {
                    method: method.path.clone(),
                    why,
                })?;
            }
        }
        Ok(Self {
            itself: (name, version),
            contracts: contracts.into(),
            methods: Arc::new(methods),
            extensions: extensions.into(),
        })
    }

    /// A component: its services, registered as connect-rust has it.
    ///
    /// # Errors
    ///
    /// When the program was not given the contract of a service.
    pub fn component(&self, services: Router) -> Result<Component, StartError> {
        for path in services.methods() {
            if !self.methods.contains_key(&format!("/{path}")) {
                return Err(StartError::UnknownMethod(path.to_owned()));
            }
        }
        let deadlines = DeadlinePolicy::new()
            .with_default_timeout(USUALLY)
            .with_max(AT_MOST);
        let service = ConnectRpcService::new(services)
            .with_deadline_policy(deadlines)
            .with_interceptor(Entry {
                methods: Arc::clone(&self.methods),
                extensions: Arc::clone(&self.extensions),
            });
        let around = |service: ConnectRpcService<Router>, extension: &Arc<dyn Extension>| {
            service.with_interceptor(Around(Arc::clone(extension)))
        };
        let service = self.extensions.iter().fold(service, around);
        Ok(Component {
            service: service
                .with_interceptor(Panics)
                .with_interceptor(KeepLimits),
        })
    }

    /// The way to a component of this program: through memory.
    #[must_use]
    pub fn nearby(&self, component: &Component) -> Neighbour {
        Neighbour::nearby(self, component)
    }

    /// The way to a component in the program at this address: over Connect.
    ///
    /// # Errors
    ///
    /// When it is no address that begins with `http://`.
    pub fn at(&self, address: Uri) -> Result<Neighbour, StartError> {
        Neighbour::at(self, address)
    }

    /// Opens components to everybody who reaches the program: over Connect, gRPC and gRPC-Web at
    /// `/<package>.<Service>/<Method>`, and over MCP at `/mcp`. A component that is not named here
    /// is only there for its neighbours in the program.
    ///
    /// # Errors
    ///
    /// When two methods would be one tool of MCP.
    pub fn open(&self, components: &[Component]) -> Result<axum::Router, StartError> {
        let (name, version) = self.itself;
        let mut routes = axum::Router::new();
        let mut agents = Server::new(name, version);
        let mut open = Vec::new();
        for Component { service } in components {
            // First the tools: a method that is given twice is one tool twice.
            for contract in self.contracts.iter() {
                agents = agents.with_service(contract.tools, service)?;
            }
            for path in service.dispatcher().methods() {
                let path = format!("/{path}");
                open.extend(self.methods.get(&path).cloned());
                routes = routes.route_service(&path, service.clone());
            }
        }
        let gate = middleware::from_fn_with_state((self.clone(), Open(open.into())), gate);
        // What is not there is refused in the way of the protocol that asks for it.
        let nothing = ConnectRpcService::new(Router::new());
        Ok(routes
            .nest_service(MCP, agents.into_router().layer(gate))
            .fallback_service(nothing))
    }
}

/// Shows the extensions who comes over MCP, before anything is read or told.
async fn gate(
    State((program, open)): State<(Program, Open)>,
    request: Request,
    next: NextLayer,
) -> Response {
    let (mut parts, body) = request.into_parts();
    parts.extensions.insert(open);
    let mut head = RequestHead::new(MCP, &parts.headers, &mut parts.extensions);
    if let Err(error) = enter(&program.extensions, &mut head).await {
        // By itself the error leaves its headers out, and they say where to sign in.
        return (error.response_headers().clone(), error).into_response();
    }
    let answer = next.run(Request::from_parts(parts, body));
    let answer = tokio::time::timeout(AT_MOST, answer).await;
    answer.unwrap_or_else(|_| {
        ConnectError::deadline_exceeded("The call took too long.").into_response()
    })
}

/// Shows the head of a call to the extensions, the first of them first. When one refuses it, those
/// that have let it pass hear of it.
async fn enter(
    extensions: &[Arc<dyn Extension>],
    head: &mut RequestHead<'_>,
) -> Result<(), ConnectError> {
    for (place, extension) in extensions.iter().enumerate() {
        if let Err(error) = extension.intercept_head(head).await {
            for outside in extensions[..place].iter().rev() {
                outside.refused(head, &error).await;
            }
            return Err(error);
        }
    }
    Ok(())
}

/// Stands before the extensions, gives them the method and lets each see the head of the call.
struct Entry {
    methods: Arc<Methods>,
    extensions: Arc<[Arc<dyn Extension>]>,
}

#[async_trait]
impl Interceptor for Entry {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let method = self.methods.get(head.path()).cloned();
        let method: Arc<Method> =
            method.ok_or_else(|| ConnectError::unimplemented("There is no such method."))?;
        head.extensions_mut().insert(method);
        enter(&self.extensions, head).await
    }

    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        current::during(request.ctx.extensions().clone(), next.run(request)).await
    }
}

/// An extension around a call that has been let in. Its look at the head is over by then.
struct Around(Arc<dyn Extension>);

#[async_trait]
impl Interceptor for Around {
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        self.0.intercept_unary(request, next).await
    }
}
