//! Builds the plugins in this repository from source, and serves them a demo exchange on this
//! machine. Nothing leaves it.

#![allow(dead_code)]

use apex_plugin::{package, SigningKey, TrustStore, VerifiedPackage};
use apex_plugin_api::{Grant, Manifest, Scheme};
use apex_plugin_host::{CredentialStore, Host, HostPolicy, LoadError, NoCredentials, Plugin};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub const EXAMPLE: &str = "apex-plugin-example-md";
pub const HOSTILE: &str = "apex-plugin-hostile";

pub fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate is inside the workspace")
        .to_owned()
}

/// The folder cargo is building into.
fn target_directory() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.ancestors()
                .find(|folder| folder.join("CACHEDIR.TAG").is_file())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| workspace().join("target"))
}

/// The component built from a plugin crate of this workspace, for wasm32-unknown-unknown.
pub fn component(name: &str) -> Vec<u8> {
    static BUILT: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    let mut built = BUILT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    built
        .entry(name.to_owned())
        .or_insert_with(|| build(name))
        .clone()
}

fn build(name: &str) -> Vec<u8> {
    // A folder of its own, so that this cargo does not wait for the one running the tests.
    let target = target_directory().join("plugin-guest");
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(workspace())
        .args(["build", "--locked", "--profile", "plugin"])
        .args(["--target", "wasm32-unknown-unknown", "--package", name])
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("cargo runs");
    assert!(
        status.success(),
        "building {name} failed. Plugins are built for wasm32-unknown-unknown; if that target is \
         missing, install it with `rustup target add wasm32-unknown-unknown`"
    );
    let module = target
        .join("wasm32-unknown-unknown/plugin")
        .join(format!("{}.wasm", name.replace('-', "_")));
    let module = std::fs::read(&module).expect("the build leaves a module");
    apex_plugin::component::componentize(&module).expect("the module becomes a component")
}

/// Packs and signs with a fresh key, and verifies against it.
pub fn verified(manifest: &Manifest, component: &[u8]) -> VerifiedPackage {
    let key = SigningKey::generate().unwrap();
    let unsigned = package::pack(&manifest.to_toml().unwrap(), component).unwrap();
    let signed = package::sign(&unsigned, &key).unwrap();
    let mut trust = TrustStore::new();
    trust.trust(&manifest.publisher, key.public_key());
    package::verify(&signed, &trust).unwrap()
}

/// A host that, unlike the default, lets plugins reach this machine.
pub fn local_policy() -> HostPolicy {
    HostPolicy {
        allow_loopback: true,
        ..HostPolicy::default()
    }
}

pub fn load(
    host: &Host,
    manifest: &Manifest,
    component: &[u8],
    credentials: Arc<dyn CredentialStore>,
) -> Result<Plugin, LoadError> {
    host.load(
        &verified(manifest, component),
        &Grant::everything(manifest),
        credentials,
    )
}

pub fn shipped_manifest() -> Manifest {
    let path = workspace().join("plugins/example-market-data/plugin.toml");
    Manifest::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The example's manifest with its exchange moved to a server on this machine.
pub fn example_manifest(port: u16) -> Manifest {
    let mut manifest = shipped_manifest();
    for permission in &mut manifest.permissions.network {
        permission.host = "127.0.0.1".into();
        permission.port = Some(port);
        permission.scheme = Scheme::Http;
    }
    for credential in &mut manifest.permissions.credentials {
        credential.hosts = vec!["127.0.0.1".into()];
    }
    manifest
}

/// The hostile fixture, allowed `GET` on `/allowed` and below it on one local port.
pub fn hostile_manifest(port: u16) -> Manifest {
    Manifest::parse(&format!(
        r#"
manifest_version = 1
id = "tester.hostile"
name = "Hostile fixture"
version = "0.1.0"
publisher = "tester"
api = "0.1.0"
tier = "wasm"
kinds = ["market_data"]

[market_data]
snapshot = true
poll = true
decode = true
timeframes = ["1m"]

[[permissions.network]]
host = "127.0.0.1"
port = {port}
scheme = "http"
methods = ["GET"]
paths = ["/allowed", "/allowed/*"]

[[permissions.credentials]]
name = "main"
fields = ["api_key", "api_secret"]
hosts = ["127.0.0.1"]
optional = true

[limits]
memory_bytes = 67108864
fuel_per_call = 5000000000
call_timeout_ms = 3000
http_requests_per_call = 3
http_requests_per_minute = 30
response_bytes = 65536
events_per_call = 1000
"#
    ))
    .unwrap()
}

pub fn no_credentials() -> Arc<dyn CredentialStore> {
    Arc::new(NoCredentials)
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// Path and query.
    pub target: String,
    /// Lower case names.
    pub headers: Vec<(String, String)>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }

    pub fn query(&self) -> &str {
        self.target.split_once('?').map_or("", |(_, q)| q)
    }

    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.query()
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }
}

pub enum Reply {
    Send {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// Closes the connection without answering.
    HangUp,
    /// Says nothing for this long.
    Stall(Duration),
}

pub fn reply(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Reply::Send {
        status,
        headers: Vec::new(),
        body: body.into(),
    }
}

type Handler = dyn Fn(&Request) -> Reply + Send + Sync;

/// A tiny HTTP server on 127.0.0.1 that remembers what it was asked.
pub struct Server {
    pub port: u16,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
        let port = listener.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let handler: Arc<Handler> = Arc::new(handler);
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (handler, log) = (handler.clone(), log.clone());
                std::thread::spawn(move || serve(stream, &*handler, &log));
            }
        });
        Self { port, seen }
    }

    pub fn url(&self, target: &str) -> String {
        format!("http://127.0.0.1:{}{target}", self.port)
    }

    pub fn seen(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }
}

fn serve(stream: TcpStream, handler: &Handler, log: &Mutex<Vec<Request>>) {
    let Some(request) = read_request(&stream) else {
        return;
    };
    log.lock().unwrap().push(request.clone());
    let mut stream = stream;
    match handler(&request) {
        Reply::HangUp => {}
        Reply::Stall(time) => std::thread::sleep(time),
        Reply::Send {
            status,
            headers,
            body,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            if request.method != "HEAD" {
                let _ = stream.write_all(&body);
            }
        }
    }
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut lines = BufReader::new(stream).lines();
    let first = lines.next()?.ok()?;
    let mut words = first.split(' ');
    let method = words.next()?.to_owned();
    let target = words.next()?.to_owned();
    let mut headers = Vec::new();
    for line in lines {
        let line = line.ok()?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(": ")?;
        headers.push((name.to_ascii_lowercase(), value.to_owned()));
    }
    Some(Request {
        method,
        target,
        headers,
    })
}

pub const API_KEY: &str = "demo-api-key-123456";
pub const API_SECRET: &str = "demo-api-secret-abcdef";
pub const INFY: u32 = 408065;

/// The demo exchange. A request that carries a key must also be signed.
pub fn exchange() -> Server {
    Server::start(|request| {
        if let Some(key) = request.header("x-api-key") {
            let (signed, signature) = request
                .query()
                .rsplit_once("&signature=")
                .unwrap_or_default();
            let secret = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, API_SECRET.as_bytes());
            let expected = hex::encode(ring::hmac::sign(&secret, signed.as_bytes()));
            if key != API_KEY || signature != expected {
                return reply(401, "");
            }
        }
        match request.path() {
            "/v1/instruments" => reply(
                200,
                r#"{"instruments":[{"symbol":"INFY","token":408065},{"symbol":"TCS","token":2953217}]}"#,
            ),
            "/v1/quote" => {
                let quotes: Vec<String> = request
                    .parameter("symbols")
                    .unwrap_or_default()
                    .split(',')
                    .map(|symbol| {
                        format!(
                            r#"{{"symbol":"{symbol}","bid":"1501.20","ask":"1501.25","last":"1501.20","volume":"12345","ts_ms":1796000000000}}"#
                        )
                    })
                    .collect();
                reply(200, format!(r#"{{"quotes":[{}]}}"#, quotes.join(",")))
            }
            "/v1/history" if request.parameter("symbol") == Some("INFY") => {
                let from: i64 = request
                    .parameter("from")
                    .and_then(|f| f.parse().ok())
                    .unwrap_or(0);
                reply(
                    200,
                    format!(
                        r#"{{"bars":[{{"t":{from},"o":"1500","h":"1510","l":"1495.5","c":"1505","v":"100"}},{{"t":{},"o":"1505","h":"1506","l":"1500","c":"1501"}}]}}"#,
                        from + 60_000
                    ),
                )
            }
            _ => reply(404, ""),
        }
    })
}
