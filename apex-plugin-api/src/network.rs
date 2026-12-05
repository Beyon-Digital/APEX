//! Network permissions: one exact host, a port, methods and paths. The URL that is checked is the
//! parsed URL that is sent.

use serde::{Deserialize, Serialize};
use url::Url;

/// The longest URL a plugin may ask for.
pub const MAX_URL_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Method {
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "HEAD")]
    Head,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    #[default]
    Https,
    /// Loopback only.
    Http,
}

impl Scheme {
    pub fn is_default(&self) -> bool {
        *self == Self::Https
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Http => "http",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Https => 443,
            Self::Http => 80,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkPermission {
    /// An exact host name, or `localhost`, `127.0.0.1` or `[::1]`.
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Scheme::is_default")]
    pub scheme: Scheme,
    pub methods: Vec<Method>,
    /// Exact paths, or prefixes ending in `/*`.
    pub paths: Vec<String>,
}

impl NetworkPermission {
    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or(self.scheme.default_port())
    }

    /// Whether this permission names the scheme, host and port of `url`.
    pub fn is_origin_of(&self, url: &Url) -> bool {
        url.scheme() == self.scheme.as_str()
            && url.host_str() == Some(self.host.as_str())
            && url.port_or_known_default() == Some(self.effective_port())
    }

    /// Whether one of the declared paths covers `path`.
    pub fn covers_path(&self, path: &str) -> bool {
        self.paths
            .iter()
            .any(|declared| match declared.strip_suffix('*') {
                Some(prefix) => path.len() > prefix.len() && path.starts_with(prefix),
                None => path == declared,
            })
    }

    /// Whether this permission allows at least what `method` on `other`'s declared `path` allows.
    pub(crate) fn includes(&self, other: &Self, method: Method, path: &str) -> bool {
        self.host == other.host
            && self.scheme == other.scheme
            && self.effective_port() == other.effective_port()
            && self.methods.contains(&method)
            && match path.strip_suffix('*') {
                Some(prefix) => self.paths.iter().any(|mine| {
                    mine.strip_suffix('*')
                        .is_some_and(|wider| prefix.starts_with(wider))
                }),
                None => self.covers_path(path),
            }
    }

    /// Why the declaration itself is unacceptable.
    pub(crate) fn problem(&self) -> Option<String> {
        if !is_permitted_host_name(&self.host) {
            return Some(format!(
                "{:?} is not an exact lower case host name, localhost, 127.0.0.1 or [::1]",
                self.host
            ));
        }
        if self.port == Some(0) {
            return Some("port 0 is not a port".into());
        }
        if self.scheme == Scheme::Http && !is_loopback_host(&self.host) {
            return Some("http is allowed to a loopback host only".into());
        }
        if self.methods.is_empty() {
            return Some("no methods".into());
        }
        if self.paths.is_empty() || self.paths.len() > 64 {
            return Some("1 to 64 paths are needed".into());
        }
        self.paths
            .iter()
            .find(|path| !is_declarable_path(path))
            .map(|path| format!("{path:?} is not an absolute path, or one ending in \"/*\""))
    }
}

/// `localhost`, `127.0.0.1` or `[::1]`.
pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether `host` may be named in a permission. A name must be written the way a parsed URL writes
/// it, and its last label starts with a letter so that it cannot be read as an IP address.
fn is_permitted_host_name(host: &str) -> bool {
    if is_loopback_host(host) {
        return true;
    }
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| label(l))
        && labels
            .last()
            .is_some_and(|top| top.starts_with(|c: char| c.is_ascii_lowercase()))
        && Url::parse(&format!("https://{host}/")).is_ok_and(|url| url.host_str() == Some(host))
}

fn is_declarable_path(path: &str) -> bool {
    let body = path.strip_suffix("/*").unwrap_or(path);
    path.starts_with('/')
        && path.len() <= 512
        && body
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"?#%\\*".contains(&b))
        && !body.split('/').any(|part| part == "." || part == "..")
}

/// Why a request is refused. No variant repeats a query string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("not a valid URL")]
    Url,
    #[error("the URL is longer than 8 KiB")]
    TooLong,
    #[error("only https is allowed, or http to a loopback host")]
    Scheme,
    #[error("a URL may not carry a user name or password")]
    UserInfo,
    #[error("the path could be read as another one by a server")]
    EncodedPath,
    #[error("the query asks to override the method")]
    MethodOverride,
    #[error("no permission for host {0}")]
    Host(String),
    #[error("no permission for {method} on {path} at {host}")]
    Route {
        method: &'static str,
        host: String,
        path: String,
    },
}

/// The URL to send for `method url`, if the permissions allow it.
pub fn authorise<'p>(
    permissions: impl IntoIterator<Item = &'p NetworkPermission>,
    method: Method,
    url: &str,
) -> Result<Url, Refusal> {
    if url.len() > MAX_URL_BYTES {
        return Err(Refusal::TooLong);
    }
    let mut url = Url::parse(url).map_err(|_| Refusal::Url)?;
    url.set_fragment(None);
    let host = url.host_str().map(str::to_owned);
    match url.scheme() {
        "https" => {}
        "http" if host.as_deref().is_some_and(is_loopback_host) => {}
        _ => return Err(Refusal::Scheme),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refusal::UserInfo);
    }
    let host = host.ok_or(Refusal::Url)?;
    let here: Vec<&NetworkPermission> = permissions
        .into_iter()
        .filter(|permission| permission.is_origin_of(&url))
        .collect();
    if here.is_empty() {
        return Err(Refusal::Host(host));
    }
    // Dot segments are already resolved; what is left encoded a server might still decode.
    let path = url.path().to_ascii_lowercase();
    let encoded = ["%2f", "%5c", "%2e", "%25", "%00"]
        .iter()
        .any(|e| path.contains(e));
    // Some servers drop what follows ';' in a segment, which would uncover a dot segment.
    let hidden_dots = path
        .split('/')
        .filter_map(|segment| segment.split_once(';'))
        .any(|(name, _)| name == "." || name == "..");
    if encoded || hidden_dots {
        return Err(Refusal::EncodedPath);
    }
    if url
        .query_pairs()
        .any(|(key, _)| key.eq_ignore_ascii_case("_method"))
    {
        return Err(Refusal::MethodOverride);
    }
    if !here
        .iter()
        .any(|p| p.methods.contains(&method) && p.covers_path(url.path()))
    {
        return Err(Refusal::Route {
            method: method.as_str(),
            host,
            path: url.path().to_owned(),
        });
    }
    Ok(url)
}
