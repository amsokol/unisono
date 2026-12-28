//! A program that is put together of components and extensions.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt, io,
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};

use axum::{Router, extract::DefaultBodyLimit, middleware};
use tokio::{net::TcpListener, signal, time::sleep};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tracing::info;
use url::Url;

use crate::{
    call::{Around, Host},
    component::Component,
    connection::{LIMITS, answer},
    contract::{Contract, Misfit},
    extension::Extension,
    mcp,
    neighbour::{self, Known, Neighbours, Place},
    problem::{METHOD_NOT_ALLOWED, NO_SUCH_ADDRESS},
    request::{self, LARGEST_BODY},
};

/// Where MCP is served.
pub const MCP: &str = "/mcp";

/// How long a program that was told to stop finishes what it has begun. Whoever stops it has to
/// wait longer than this.
const FINISH_WITHIN: Duration = Duration::from_secs(20);

/// What is open to the outside. The contract can narrow it for an operation with `@only`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Open {
    /// The operations as tools of MCP, at `/mcp`.
    pub mcp: bool,
    /// The operations at their addresses.
    pub http: bool,
}

/// Where a program is reached, and where it reaches others. Which component lives where is
/// said here and nowhere in the code.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The address for everybody. Without it nobody outside reaches the program.
    pub listen: Option<SocketAddr>,
    /// The address for neighbours in other programs. It is needed only when a component of this
    /// program is called from there. It answers every operation, so no stranger may reach it.
    pub listen_to_neighbours: Option<SocketAddr>,
    /// The neighbours that live in other programs, each with the address for neighbours there.
    pub at: Vec<(String, Url)>,
    /// The places whose pages may call MCP from a browser, such as `https://library.example`.
    pub pages: Vec<Url>,
}

/// Why a program does not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The contract of the component does not fit the program.
    #[error("the component {0}: {1}")]
    Contract(&'static str, Misfit),
    /// Neighbours could not say which one they mean.
    #[error("there are two components with the name {0}")]
    TwoComponents(&'static str),
    /// Whoever calls it could not say which one is meant.
    #[error("there are two tools with the name {0}")]
    TwoTools(&'static str),
    /// Two operations at one address, or at two that a request cannot tell apart.
    #[error("two components have an operation at {0}")]
    TwoAtOneAddress(String),
    /// A component calls another one that is nowhere.
    #[error(
        "the component {component} needs {needed}, which is not in this program, and no address is given for it"
    )]
    NoNeighbour {
        /// Who needs it.
        component: &'static str,
        /// What is needed.
        needed: &'static str,
    },
    /// No address to listen on was given.
    #[error("the program has no address to listen on")]
    NoAddress,
    /// The address cannot be taken.
    #[error("cannot listen on {0}: {1}")]
    Listen(SocketAddr, io::Error),
    /// The client for neighbours in other programs cannot be made.
    #[error("the client for neighbours: {0}")]
    Client(#[from] reqwest::Error),
}

/// The program was told to stop and did not finish in time.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("stopped before everything that had begun was finished")]
pub struct Unfinished;

/// A program that is put together.
pub struct App {
    name: &'static str,
    version: &'static str,
    open: Open,
    extensions: Vec<Arc<dyn Extension>>,
    components: Vec<Component>,
}

impl App {
    /// A program with this name and nothing in it yet. Everything is open to the outside.
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            version: "0.0.0",
            open: Open {
                mcp: true,
                http: true,
            },
            extensions: Vec::new(),
            components: Vec::new(),
        }
    }

    /// Its version, for agents.
    #[must_use]
    pub const fn version(mut self, version: &'static str) -> Self {
        self.version = version;
        self
    }

    /// Opens only this to the outside.
    #[must_use]
    pub const fn open(mut self, open: Open) -> Self {
        self.open = open;
        self
    }

    /// Adds an extension. The first one stands outside of all others: it is the first to see a
    /// call and the last to see its answer.
    #[must_use]
    pub fn extension(mut self, extension: impl Extension) -> Self {
        self.extensions.push(Arc::new(extension));
        self
    }

    /// Adds a component.
    #[must_use]
    pub fn component(mut self, component: Component) -> Self {
        self.components.push(component);
        self
    }

    /// Checks that everything fits together and takes the addresses. Calls are answered once
    /// [`Running::until`] is waited for.
    ///
    /// # Errors
    ///
    /// When something does not fit, such as a mark that no extension answers for or a neighbour
    /// that lives nowhere, or when an address cannot be taken.
    pub async fn start(self, settings: &Settings) -> Result<Running, StartError> {
        if settings.listen.is_none() && settings.listen_to_neighbours.is_none() {
            return Err(StartError::NoAddress);
        }
        let begun = TaskTracker::new();
        let (name, version) = (self.name, self.version);
        let Routes {
            outside,
            neighbours,
        } = self.join(settings, &begun)?;
        let outside = listen(settings.listen, outside).await?;
        let neighbours = listen(settings.listen_to_neighbours, neighbours).await?;
        let address = |listens: &Option<Listens>| listens.as_ref().map(|one| one.address);
        info!(
            name,
            version,
            outside = address(&outside).map(tracing::field::display),
            neighbours = address(&neighbours).map(tracing::field::display),
            "listening"
        );
        Ok(Running {
            outside,
            neighbours,
            begun,
        })
    }

    /// Joins all components.
    fn join(self, settings: &Settings, begun: &TaskTracker) -> Result<Routes, StartError> {
        let extensions: Arc<[Arc<dyn Extension>]> = self.extensions.into();
        let known = Arc::new(Known {
            extensions: Arc::clone(&extensions),
            places: OnceLock::new(),
        });
        let (mut names, mut needed) = (HashSet::new(), Vec::new());
        let mut offered = Offered::default();
        let (mut tools, mut by_name) = (Vec::new(), HashMap::new());
        let (mut outside, mut to_neighbours) = (Router::new(), Router::new());
        let mut places = HashMap::new();
        for component in self.components {
            let name = component.name;
            if !names.insert(name) {
                return Err(StartError::TwoComponents(name));
            }
            let mut neighbours = Neighbours {
                known: &known,
                needed: Vec::new(),
            };
            let service = (component.make)(&mut neighbours);
            needed.extend(neighbours.needed.into_iter().map(|one| (name, one)));
            let contract = (service.contract)(name).and_then(|contract| {
                contract.understood(&extensions)?;
                Ok(contract)
            });
            let contract = contract.map_err(|misfit| StartError::Contract(name, misfit))?;
            offered.add(&contract)?;
            let its_names: Vec<_> = contract
                .in_order()
                .iter()
                .filter_map(|one| one.tool)
                .collect();
            let host = Host::new(Around {
                component: name,
                contract,
                extensions: Arc::clone(&extensions),
                begun: begun.clone(),
            });
            let its_tools = (service.tools)(host.clone());
            by_name.extend(
                its_names
                    .into_iter()
                    .map(|tool| (tool, Arc::clone(&its_tools))),
            );
            tools.push(its_tools);
            outside = outside.merge((service.routes)(host.clone()));
            let its_routes = (service.routes_to_neighbours)(host);
            to_neighbours = to_neighbours.merge(its_routes.clone());
            places.insert(name, Place::Here(observed(received(its_routes))));
        }
        for (component, needed) in needed {
            if places.contains_key(needed) {
                continue;
            }
            let Some((_, address)) = settings.at.iter().find(|(name, _)| name == needed) else {
                return Err(StartError::NoNeighbour { component, needed });
            };
            places.insert(needed, Place::There(address.clone(), neighbour::http()?));
        }
        // It is set only here, so it was empty.
        let _ = known.places.set(places);

        let mut open = Router::new();
        if self.open.http {
            open = open.merge(outside);
        }
        if self.open.mcp {
            let server = mcp::Server {
                name: self.name,
                version: self.version,
                tools,
                by_name: Arc::new(by_name),
            };
            let enter = middleware::from_fn_with_state(Arc::clone(&extensions), mcp::enter);
            let server = mcp::service(server, &settings.pages);
            open = open.merge(Router::new().route_service(MCP, server).layer(enter));
        }
        let theirs = extensions.iter().map(|extension| extension.routes());
        let open = theirs.fold(open, Router::merge);
        Ok(Routes {
            outside: observed(received(open)),
            neighbours: observed(received(to_neighbours)),
        })
    }
}

impl fmt::Debug for App {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("App")
            .field("name", &self.name)
            .field("components", &self.components)
            .finish_non_exhaustive()
    }
}

/// What is served at each of the two addresses.
struct Routes {
    outside: Router,
    neighbours: Router,
}

/// What the components offer so far. Every tool and every address means one operation.
#[derive(Default)]
struct Offered {
    tools: HashSet<&'static str>,
    /// The addresses without the names of their parameters, which a request does not say, each
    /// as it was written first and with its methods.
    addresses: BTreeMap<String, (&'static str, HashSet<&'static str>)>,
}

impl Offered {
    fn add(&mut self, contract: &Contract) -> Result<(), StartError> {
        for operation in contract.in_order() {
            if let Some(tool) = operation.tool.filter(|tool| !self.tools.insert(tool)) {
                return Err(StartError::TwoTools(tool));
            }
            let path = operation.path;
            let form = path
                .split('/')
                .map(|part| if part.starts_with('{') { "{}" } else { part });
            let form = form.collect::<Vec<_>>().join("/");
            let (first, methods) = self
                .addresses
                .entry(form)
                .or_insert_with(|| (path, HashSet::new()));
            if *first != path || !methods.insert(operation.method) {
                return Err(StartError::TwoAtOneAddress(path.to_owned()));
            }
        }
        Ok(())
    }
}

/// The body of each request is read before anything looks at it.
fn received(routes: Router) -> Router {
    routes
        .method_not_allowed_fallback(async || METHOD_NOT_ALLOWED)
        .layer(middleware::from_fn(request::receive))
        .layer(DefaultBodyLimit::max(LARGEST_BODY))
}

/// Each request has its number, also one that leads nowhere.
fn observed(routes: Router) -> Router {
    routes
        .fallback(async || NO_SUCH_ADDRESS)
        .layer(middleware::from_fn(request::observe))
}

struct Listens {
    address: SocketAddr,
    listener: TcpListener,
    routes: Router,
}

async fn listen(
    address: Option<SocketAddr>,
    routes: Router,
) -> Result<Option<Listens>, StartError> {
    let Some(wanted) = address else {
        return Ok(None);
    };
    let failed = |error| StartError::Listen(wanted, error);
    let listener = TcpListener::bind(wanted).await.map_err(failed)?;
    let address = listener.local_addr().map_err(failed)?;
    Ok(Some(Listens {
        address,
        listener,
        routes,
    }))
}

/// A program that has its addresses.
pub struct Running {
    outside: Option<Listens>,
    neighbours: Option<Listens>,
    begun: TaskTracker,
}

impl Running {
    /// The address for everybody. The port is a free one when the settings say 0.
    #[must_use]
    pub fn address(&self) -> Option<SocketAddr> {
        self.outside.as_ref().map(|one| one.address)
    }

    /// The address for neighbours in other programs.
    #[must_use]
    pub fn address_for_neighbours(&self) -> Option<SocketAddr> {
        self.neighbours.as_ref().map(|one| one.address)
    }

    /// Answers calls until `stop` is there, and then finishes those that have begun.
    ///
    /// # Errors
    ///
    /// When they are not finished in time.
    pub async fn until(self, stop: impl Future<Output = ()>) -> Result<(), Unfinished> {
        let stopped = CancellationToken::new();
        let serve = async |listens: Option<Listens>| {
            if let Some(Listens {
                listener, routes, ..
            }) = listens
            {
                answer(listener, routes, LIMITS, &stopped).await;
            }
        };
        let serving = async {
            tokio::join!(serve(self.outside), serve(self.neighbours));
            // A caller that did not wait for the answer has left a call behind.
            self.begun.close();
            self.begun.wait().await;
        };
        let too_late = async {
            stop.await;
            stopped.cancel();
            sleep(FINISH_WITHIN).await;
        };
        tokio::select! {
            () = serving => Ok(()),
            () = too_late => Err(Unfinished),
        }
    }
}

impl fmt::Debug for Running {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Running")
            .field("address", &self.address())
            .field("address_for_neighbours", &self.address_for_neighbours())
            .finish_non_exhaustive()
    }
}

/// Waits until the system tells the program to stop: Ctrl-C, or `SIGTERM` where there is one.
pub async fn told_to_stop() {
    let interrupted = async {
        // Without the signal the program ends as if nobody had asked for it.
        if signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminated = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminated = std::future::pending::<()>();
    tokio::select! {
        () = interrupted => {}
        () = terminated => {}
    }
}
