//! Putting a request that has passed every check on the wire.
//!
//! No redirect is followed, no proxy is used (it would resolve names itself and defeat the address
//! check), and no cookie is kept. Errors are reduced to a few words: the library's own messages
//! carry the URL, which may carry a secret.

use super::addresses;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderName, HeaderValue};
use std::net::SocketAddr;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use url::Url;

const MAX_RESPONSE_HEADERS: usize = 100;
const MAX_RESPONSE_HEADER_BYTES: usize = 32 << 10;

pub(crate) struct Response {
    pub status: u16,
    pub headers: Vec<(String, Vec<u8>)>,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub(crate) enum SendError {
    Timeout,
    /// The name has no address a plugin may connect to.
    NoAddress,
    Connect,
    Failed,
    TooLarge,
}

#[derive(Debug, thiserror::Error)]
#[error("no permitted address")]
struct NoAddress;

struct Resolver {
    loopback: bool,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let loopback = self.loopback;
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .map(|address| address.ip())
                .collect();
            let allowed = addresses::allowed(&host, found, loopback);
            if allowed.is_empty() {
                return Err(NoAddress.into());
            }
            let allowed = allowed.into_iter().map(|ip| SocketAddr::new(ip, 0));
            Ok(Box::new(allowed) as Addrs)
        })
    }
}

/// A client of one plugin's own, so that plugins share no connections.
pub(crate) fn client(loopback: bool) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .dns_resolver(Arc::new(Resolver { loopback }))
        .user_agent(concat!("apex-plugin-host/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub(crate) struct Send {
    pub head: bool,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub timeout: Duration,
    pub max_body: usize,
}

/// Sends and waits, for no longer than the timeout. Works from any thread: the I/O runs on the
/// host's own runtime.
pub(crate) fn send(
    runtime: &Handle,
    client: &reqwest::Client,
    request: Send,
) -> Result<Response, SendError> {
    let timeout = request.timeout;
    let client = client.clone();
    let (answer, answered) = mpsc::sync_channel(1);
    let task = runtime.spawn(async move {
        let _ = answer.send(exchange(client, request).await);
    });
    // The client times out by itself; the margin is for the answer to arrive.
    match answered.recv_timeout(timeout + Duration::from_millis(100)) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            task.abort();
            Err(SendError::Timeout)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(SendError::Failed),
    }
}

async fn exchange(client: reqwest::Client, request: Send) -> Result<Response, SendError> {
    let method = if request.head {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let mut builder = client.request(method, request.url).timeout(request.timeout);
    for (name, value) in &request.headers {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| SendError::Failed)?;
        let value = HeaderValue::from_str(value).map_err(|_| SendError::Failed)?;
        builder = builder.header(name, value);
    }
    let mut response = builder.send().await.map_err(reduce)?;
    let headers: Vec<(String, Vec<u8>)> = response
        .headers()
        .iter()
        .map(|(n, v)| (n.as_str().to_owned(), v.as_bytes().to_vec()))
        .collect();
    let header_bytes: usize = headers.iter().map(|(n, v)| n.len() + v.len()).sum();
    if headers.len() > MAX_RESPONSE_HEADERS || header_bytes > MAX_RESPONSE_HEADER_BYTES {
        return Err(SendError::TooLarge);
    }
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(reduce)? {
        if chunk.len() > request.max_body - body.len() {
            return Err(SendError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn reduce(error: reqwest::Error) -> SendError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(cause) = source {
        if cause.is::<NoAddress>() {
            return SendError::NoAddress;
        }
        source = cause.source();
    }
    if error.is_timeout() {
        SendError::Timeout
    } else if error.is_connect() {
        SendError::Connect
    } else {
        SendError::Failed
    }
}
