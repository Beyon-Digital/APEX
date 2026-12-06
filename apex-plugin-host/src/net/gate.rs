//! The one way out for one plugin: its permissions, its handles and its request budget. It
//! outlives the plugin's instances, so a fault does not refill the budget.

use super::directives::{self, Outgoing, Vault};
use super::redact::Redactor;
use super::transport::{self, SendError};
use crate::bindings::apex::plugin::http;
use crate::credentials::{CredentialStore, Secret};
use apex_plugin_api::network::{authorise, MAX_URL_BYTES};
use apex_plugin_api::{CredentialPermission, Limits, Method, NetworkPermission, MIN_SECRET_BYTES};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const MAX_REQUEST_HEADERS: usize = 32;
const MAX_REQUEST_HEADER_BYTES: usize = 16 << 10;
const MINUTE: Duration = Duration::from_secs(60);
/// The refused requests kept until the caller takes them; the oldest go first.
const MAX_DENIALS: usize = 64;
const MAX_TARGET_BYTES: usize = 256;

/// A request that permissions or the rules of the host refused. It carries no query string and no
/// header, which is where a secret could be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub method: &'static str,
    /// Scheme, host, port and path of what was asked for.
    pub target: String,
    pub reason: String,
}

fn target_of(url: &str) -> String {
    let Ok(url) = url::Url::parse(url) else {
        return "an unreadable URL".into();
    };
    let host = url.host_str().unwrap_or_default();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let mut target = format!("{}://{host}{port}{}", url.scheme(), url.path());
    let mut end = target.len().min(MAX_TARGET_BYTES);
    while !target.is_char_boundary(end) {
        end -= 1;
    }
    target.truncate(end);
    target
}

pub(crate) struct Gate {
    plugin: String,
    /// Declared in the manifest and granted by the user.
    network: Vec<NetworkPermission>,
    handles: Vec<CredentialPermission>,
    store: Arc<dyn CredentialStore>,
    limits: Limits,
    runtime: Handle,
    client: reqwest::Client,
    recent: VecDeque<Instant>,
    deadline: Instant,
    this_call: u32,
    pub(crate) sent: u64,
    pub(crate) denied: u64,
    pub(crate) denials: VecDeque<Denial>,
}

pub(crate) struct GateParts {
    pub plugin: String,
    pub network: Vec<NetworkPermission>,
    pub handles: Vec<CredentialPermission>,
    pub store: Arc<dyn CredentialStore>,
    pub limits: Limits,
    pub runtime: Handle,
    pub client: reqwest::Client,
}

/// The handles as seen by a request to one host.
struct Bound<'a> {
    gate: &'a Gate,
    host: &'a str,
}

impl Vault for Bound<'_> {
    fn secret(&self, handle: &str, field: &str) -> Result<Secret, http::Error> {
        let missing = |why: String| http::Error::Credential(why);
        let permission = self
            .gate
            .handles
            .iter()
            .find(|c| c.name == handle)
            .ok_or_else(|| missing("no such credential is declared and granted".into()))?;
        if !permission.hosts.iter().any(|h| h == self.host) {
            return Err(http::Error::Denied(format!(
                "credential {} may not be sent to {}",
                permission.name, self.host
            )));
        }
        if !permission.fields.iter().any(|f| f == field) {
            return Err(missing(format!(
                "credential {} has no such field",
                permission.name
            )));
        }
        self.gate
            .value(&permission.name, field)
            .ok_or_else(|| missing(format!("credential {} is not filled in", permission.name)))
    }
}

impl Gate {
    pub(crate) fn new(parts: GateParts) -> Self {
        Self {
            plugin: parts.plugin,
            network: parts.network,
            handles: parts.handles,
            store: parts.store,
            limits: parts.limits,
            runtime: parts.runtime,
            client: parts.client,
            recent: VecDeque::new(),
            deadline: Instant::now(),
            this_call: 0,
            sent: 0,
            denied: 0,
            denials: VecDeque::new(),
        }
    }

    pub(crate) fn begin_call(&mut self, deadline: Instant) {
        self.deadline = deadline;
        self.this_call = 0;
    }

    /// A value long enough to be a key.
    fn value(&self, handle: &str, field: &str) -> Option<Secret> {
        self.store
            .get(&self.plugin, handle, field)
            .filter(|secret| secret.expose().len() >= MIN_SECRET_BYTES)
    }

    /// The handles that can be used: every field filled.
    pub(crate) fn available(&self) -> Vec<String> {
        self.handles
            .iter()
            .filter(|c| c.fields.iter().all(|f| self.value(&c.name, f).is_some()))
            .map(|c| c.name.clone())
            .collect()
    }

    /// Adds every secret the plugin has been granted: a server may send one back in answer to a
    /// request that did not carry it.
    fn note_granted(&self, redactor: &mut Redactor) {
        for permission in &self.handles {
            for field in &permission.fields {
                if let Some(secret) = self.value(&permission.name, field) {
                    redactor.add(secret.expose());
                }
            }
        }
    }

    fn within_budget(&mut self, now: Instant) -> Result<(), http::Error> {
        if self.this_call >= self.limits.http_requests_per_call {
            return Err(http::Error::Limit("too many requests in one call".into()));
        }
        while self
            .recent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= MINUTE)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= self.limits.http_requests_per_minute as usize {
            return Err(http::Error::Limit("too many requests in a minute".into()));
        }
        Ok(())
    }

    pub(crate) fn send(&mut self, request: http::Request) -> Result<http::Response, http::Error> {
        let now = Instant::now();
        if now >= self.deadline {
            return Err(http::Error::Timeout);
        }
        self.within_budget(now)?;
        let method = match request.method {
            http::Method::Get => "GET",
            http::Method::Head => "HEAD",
        };
        let target = target_of(&request.url);
        let mut redactor = Redactor::default();
        let (head, outgoing) = match self.prepare(request, &mut redactor) {
            Ok(prepared) => prepared,
            Err(error) => {
                if let http::Error::Denied(reason) = &error {
                    self.refused(method, target, reason.clone());
                }
                return Err(error);
            }
        };
        let timeout = self.deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return Err(http::Error::Timeout);
        }
        self.this_call += 1;
        self.sent += 1;
        self.recent.push_back(now);
        let response = transport::send(
            &self.runtime,
            &self.client,
            transport::Send {
                head,
                url: outgoing.url,
                headers: outgoing.headers,
                timeout,
                max_body: usize::try_from(self.limits.response_bytes).unwrap_or(usize::MAX),
            },
        )
        .map_err(|error| match error {
            SendError::Timeout => http::Error::Timeout,
            SendError::NoAddress => {
                let reason = "the name has no public address";
                self.refused(method, target, reason.into());
                http::Error::Denied(reason.into())
            }
            SendError::Connect => http::Error::Transport("could not connect".into()),
            SendError::Failed => http::Error::Transport("the request failed".into()),
            SendError::TooLarge => http::Error::Limit("the response is too large".into()),
        })?;
        self.note_granted(&mut redactor);
        Ok(http::Response {
            status: response.status,
            headers: response
                .headers
                .into_iter()
                .map(|(name, value)| http::Header {
                    name: redactor.clean_text(&name),
                    value: String::from_utf8_lossy(&redactor.clean(value)).into_owned(),
                })
                .collect(),
            body: redactor.clean(response.body),
        })
    }

    fn refused(&mut self, method: &'static str, target: String, reason: String) {
        self.denied += 1;
        if self.denials.len() == MAX_DENIALS {
            self.denials.pop_front();
        }
        self.denials.push_back(Denial {
            method,
            target,
            reason,
        });
    }

    /// Checks the request against the permissions and puts the secrets in.
    fn prepare(
        &self,
        request: http::Request,
        redactor: &mut Redactor,
    ) -> Result<(bool, Outgoing), http::Error> {
        let method = match request.method {
            http::Method::Get => Method::Get,
            http::Method::Head => Method::Head,
        };
        let url = authorise(&self.network, method, &request.url)
            .map_err(|refusal| http::Error::Denied(refusal.to_string()))?;
        let bytes: usize = request
            .headers
            .iter()
            .map(|h| h.name.len() + h.value.len())
            .sum();
        if request.headers.len() > MAX_REQUEST_HEADERS || bytes > MAX_REQUEST_HEADER_BYTES {
            return Err(http::Error::Limit("the headers are too large".into()));
        }
        let mut headers = Vec::with_capacity(request.headers.len());
        for header in request.headers {
            if let Some(problem) = directives::header_problem(&header.name, &header.value) {
                return Err(http::Error::Denied(problem.into()));
            }
            headers.push((header.name.to_ascii_lowercase(), header.value));
        }
        let mut outgoing = Outgoing {
            method: method.as_str(),
            url,
            headers,
        };
        let host = outgoing.url.host_str().unwrap_or_default().to_owned();
        let vault = Bound {
            gate: self,
            host: &host,
        };
        directives::apply(&request.auth, &vault, &mut outgoing, redactor)?;
        if outgoing.url.as_str().len() > MAX_URL_BYTES {
            return Err(http::Error::Limit("the URL is too long".into()));
        }
        Ok((method == Method::Head, outgoing))
    }
}
