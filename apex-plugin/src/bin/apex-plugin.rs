//! Make, sign and check plugin packages and catalogs.

use apex_plugin::component::componentize;
use apex_plugin::package::{self, Package, SignatureState};
use apex_plugin::{catalog, PublicKey, SigningKey, TrustStore};
use apex_plugin_api::{host_api, Manifest};
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "\
usage: apex-plugin keygen <key-file>
       apex-plugin pack --manifest <plugin.toml> --wasm <file> --out <package>
       apex-plugin sign <package | index.json> --key <key-file> --out <file>
       apex-plugin verify <package> --publisher <id>=<public-key>...
       apex-plugin verify <package> --catalog <file> --root-key <public-key>...
       apex-plugin verify <catalog> --root-key <public-key>... [--min-serial <n>]
       apex-plugin inspect <package>

  pack     takes a component, or a wasm32-unknown-unknown module which it makes into one
  sign     signs an unsigned package, or a catalog index
  inspect  shows what a package asks for; it does not say whether to trust it

exit status: 0 done or verified, 1 refused, 2 usage or I/O error";

enum Failure {
    /// The command could not be carried out as asked.
    Unusable(String),
    /// The thing was examined and found wanting.
    Refused(String),
}

use Failure::{Refused, Unusable};

fn refused(error: impl std::fmt::Display) -> Failure {
    Refused(error.to_string())
}

fn unusable(error: impl std::fmt::Display) -> Failure {
    Unusable(error.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(text) => {
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Err(Unusable(message)) => {
            eprintln!("apex-plugin: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(Refused(message)) => {
            eprintln!("apex-plugin: {message}");
            ExitCode::from(1)
        }
    }
}

/// Positional arguments and `--name value` options.
struct Args<'a> {
    positional: Vec<&'a str>,
    options: Vec<(&'a str, &'a str)>,
}

impl<'a> Args<'a> {
    fn parse(args: &'a [String], allowed: &[&str]) -> Result<Self, Failure> {
        let mut parsed = Args {
            positional: Vec::new(),
            options: Vec::new(),
        };
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.strip_prefix("--") {
                Some(name) if allowed.contains(&name) => {
                    let value = rest
                        .next()
                        .ok_or_else(|| Unusable(format!("{arg} needs a value")))?;
                    parsed.options.push((name, value));
                }
                Some(_) => return Err(Unusable(format!("unknown option {arg}"))),
                None => parsed.positional.push(arg),
            }
        }
        Ok(parsed)
    }

    fn one_file(&self) -> Result<&'a str, Failure> {
        match self.positional[..] {
            [file] => Ok(file),
            _ => Err(Unusable("exactly one file is needed".into())),
        }
    }

    fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'a str> + 's {
        self.options
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, value)| *value)
    }

    fn optional(&self, name: &str) -> Result<Option<&'a str>, Failure> {
        let mut values = self.all(name);
        let first = values.next();
        match values.next() {
            Some(_) => Err(Unusable(format!("--{name} is given twice"))),
            None => Ok(first),
        }
    }

    fn required(&self, name: &str) -> Result<&'a str, Failure> {
        self.optional(name)?
            .ok_or_else(|| Unusable(format!("--{name} is needed")))
    }
}

fn read(path: &str) -> Result<Vec<u8>, Failure> {
    std::fs::read(path).map_err(|e| Unusable(format!("{path}: {e}")))
}

fn write(path: &str, bytes: &[u8]) -> Result<(), Failure> {
    std::fs::write(path, bytes).map_err(|e| Unusable(format!("{path}: {e}")))
}

fn public_key(text: &str) -> Result<PublicKey, Failure> {
    text.parse().map_err(unusable)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(u64::MAX)
}

fn run(args: &[String]) -> Result<String, Failure> {
    let (command, rest) = args
        .split_first()
        .ok_or_else(|| Unusable("which command?".into()))?;
    match command.as_str() {
        "keygen" => keygen(&Args::parse(rest, &[])?),
        "pack" => pack(&Args::parse(rest, &["manifest", "wasm", "out"])?),
        "sign" => sign(&Args::parse(rest, &["key", "out"])?),
        "verify" => verify(&Args::parse(
            rest,
            &["publisher", "catalog", "root-key", "min-serial"],
        )?),
        "inspect" => inspect(&Args::parse(rest, &[])?),
        "help" | "--help" | "-h" => Ok(format!("{USAGE}\n")),
        other => Err(Unusable(format!("unknown command {other}"))),
    }
}

fn keygen(args: &Args) -> Result<String, Failure> {
    let path = args.one_file()?;
    let key = SigningKey::generate().map_err(unusable)?;
    key.save_new(Path::new(path)).map_err(unusable)?;
    Ok(format!("{}\n", key.public_key()))
}

fn pack(args: &Args) -> Result<String, Failure> {
    if !args.positional.is_empty() {
        return Err(Unusable("pack takes options only".into()));
    }
    let manifest = args.required("manifest")?;
    let wasm = args.required("wasm")?;
    let out = args.required("out")?;
    let manifest = String::from_utf8(read(manifest)?).map_err(refused)?;
    let component = componentize(&read(wasm)?).map_err(refused)?;
    let bytes = package::pack(&manifest, &component).map_err(refused)?;
    write(out, &bytes)?;
    Ok(format!("{out}: {} bytes, unsigned\n", bytes.len()))
}

fn sign(args: &Args) -> Result<String, Failure> {
    let input = args.one_file()?;
    let key = SigningKey::load(Path::new(args.required("key")?)).map_err(unusable)?;
    let out = args.required("out")?;
    let bytes = read(input)?;
    let signed = if is_package(&bytes) {
        package::sign(&bytes, &key).map_err(refused)?
    } else {
        let index = String::from_utf8(bytes).map_err(refused)?;
        catalog::sign(&index, &key).map_err(refused)?.into_bytes()
    };
    write(out, &signed)?;
    Ok(format!("{out}: signed by {}\n", key.public_key()))
}

fn is_package(bytes: &[u8]) -> bool {
    bytes.starts_with(b"APEXPKG1")
}

fn verify(args: &Args) -> Result<String, Failure> {
    let bytes = read(args.one_file()?)?;
    let roots = args
        .all("root-key")
        .map(public_key)
        .collect::<Result<Vec<_>, _>>()?;
    let min_serial = args
        .optional("min-serial")?
        .map(|n| n.parse::<u64>().map_err(unusable))
        .transpose()?;
    let catalog_file = args.optional("catalog")?;
    let mut trust = TrustStore::new();
    let mut publishers = 0;
    for pair in args.all("publisher") {
        let (id, key) = pair
            .split_once('=')
            .ok_or_else(|| Unusable("--publisher is <id>=<public-key>".into()))?;
        trust.trust(id, public_key(key)?);
        publishers += 1;
    }
    let read_catalog = |file: &[u8]| {
        if roots.is_empty() {
            return Err(Unusable("--root-key is needed".into()));
        }
        catalog::verify(file, &roots, now(), min_serial).map_err(refused)
    };

    if !is_package(&bytes) && publishers == 0 && catalog_file.is_none() {
        let catalog = read_catalog(&bytes)?;
        let index = catalog.index();
        return Ok(format!(
            "catalog verified: serial {}, {} plugins, expires at {}, signed by {}\n",
            index.serial,
            index.plugins.len(),
            index.expires_at,
            catalog.key()
        ));
    }
    let verified = match (catalog_file, publishers) {
        (Some(file), 0) => {
            let catalog = read_catalog(&read(file)?)?;
            let manifest = Package::read(&bytes)
                .and_then(|p| p.manifest())
                .map_err(refused)?;
            catalog
                .check_download(&manifest.id, &manifest.version, &bytes)
                .map_err(refused)?
        }
        (None, 1..) => package::verify(&bytes, &trust).map_err(refused)?,
        _ => return Err(Unusable("give either --publisher or --catalog".into())),
    };
    let manifest = verified.manifest();
    Ok(format!(
        "verified: {} {}, signed by {}, sha256 {}\n",
        manifest.id,
        manifest.version,
        verified.signer(),
        verified.sha256()
    ))
}

fn inspect(args: &Args) -> Result<String, Failure> {
    let bytes = read(args.one_file()?)?;
    let package = Package::read(&bytes).map_err(refused)?;
    let signature = match package.signature() {
        SignatureState::Unsigned => "none".to_owned(),
        SignatureState::Intact(key) => {
            format!("intact, by {key} (not checked against any trusted key)")
        }
        SignatureState::Broken => {
            return Err(Refused("the signature does not match the contents".into()))
        }
    };
    let manifest = package.manifest().map_err(refused)?;
    Ok(format!(
        "{}component    {} bytes\nsha256       {}\nsignature    {signature}\n",
        describe(&manifest),
        package.component().len(),
        package::sha256_hex(&bytes)
    ))
}

fn describe(manifest: &Manifest) -> String {
    let word = |value: &dyn std::fmt::Debug| format!("{value:?}").to_ascii_lowercase();
    let mut lines = vec![
        ("plugin", format!("{} {}", manifest.id, manifest.version)),
        ("name", manifest.name.clone()),
        ("publisher", manifest.publisher.clone()),
        (
            "host API",
            format!("{} (this build: {})", manifest.api, host_api()),
        ),
        ("tier", word(&manifest.tier)),
        (
            "kinds",
            manifest
                .kinds
                .iter()
                .map(|k| word(k))
                .collect::<Vec<_>>()
                .join(" "),
        ),
    ];
    for p in &manifest.permissions.network {
        let methods: Vec<&str> = p.methods.iter().map(|m| m.as_str()).collect();
        lines.push((
            "network",
            format!(
                "{} {}://{}:{} {}",
                methods.join(","),
                p.scheme.as_str(),
                p.host,
                p.effective_port(),
                p.paths.join(" ")
            ),
        ));
    }
    for c in &manifest.permissions.credentials {
        lines.push((
            "credential",
            format!(
                "{} ({}) sent to {}{}",
                c.name,
                c.fields.join(", "),
                c.hosts.join(", "),
                if c.optional { ", optional" } else { "" }
            ),
        ));
    }
    let l = &manifest.limits;
    lines.push((
        "limits",
        format!(
            "{} bytes memory, {} fuel and {} ms a call, {} requests a call, {} a minute",
            l.memory_bytes,
            l.fuel_per_call,
            l.call_timeout_ms,
            l.http_requests_per_call,
            l.http_requests_per_minute
        ),
    ));
    lines
        .into_iter()
        .map(|(label, value)| format!("{label:<13}{value}\n"))
        .collect()
}
