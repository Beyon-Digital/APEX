use apex_plugin_api::{PluginKind, Tier, Version};

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("the sandbox cannot be set up: {0}")]
    Setup(String),
}

/// Why a package was not started.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("this host implements API {host} and the plugin was built for {plugin}")]
    Api { host: Version, plugin: Version },
    #[error("the {0:?} tier cannot be loaded; only sandboxed components")]
    Tier(Tier),
    #[error("{0:?} plugins cannot be loaded; only market data")]
    UnsupportedKind(PluginKind),
    #[error("the user has not granted: {}", .0.join("; "))]
    NotGranted(Vec<String>),
    #[error("the plugin asks for a loopback host, which this host does not allow")]
    LoopbackNotAllowed,
    #[error("the component cannot be compiled: {0}")]
    Compile(String),
    #[error("the component does not fit the contract: {0}")]
    Link(String),
    #[error("the component did not start: {0}")]
    Start(Fault),
    #[error(transparent)]
    Host(#[from] HostError),
}

/// The plugin was stopped. Its instance is gone.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("the call took longer than its time limit")]
    Timeout,
    #[error("the call used up its fuel")]
    OutOfFuel,
    #[error("the plugin asked for more memory than it may have")]
    Memory,
    #[error("the plugin trapped: {0}")]
    Trap(String),
}

/// What a plugin itself reports as having gone wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("configuration: {0}")]
    Config(String),
    #[error("unknown symbol: {0}")]
    UnknownSymbol(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("upstream: {0}")]
    Upstream(String),
    #[error("invalid data: {0}")]
    InvalidData(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PluginError {
    /// The plugin ran properly and said no.
    #[error(transparent)]
    Plugin(Failure),
    #[error(transparent)]
    Fault(Fault),
    /// What the plugin returned breaks the contract; none of it was used.
    #[error("the plugin broke the contract: {0}")]
    Contract(String),
    #[error("the plugin is disabled after repeated faults")]
    Disabled,
    /// The host was asked for something inconsistent; the plugin was not called.
    #[error("{0}")]
    Request(String),
}
