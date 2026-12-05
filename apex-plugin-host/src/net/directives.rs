//! Credential directives: the plugin says where a secret goes, the host puts it there.

use super::redact::Redactor;
use crate::bindings::apex::plugin::http;
use crate::credentials::Secret;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::{digest, hmac};
use url::Url;
use zeroize::Zeroizing;

/// The secrets one plugin may use against one request's host.
pub(crate) trait Vault {
    fn secret(&self, handle: &str, field: &str) -> Result<Secret, http::Error>;
}

/// The request being built.
#[derive(Debug)]
pub(crate) struct Outgoing {
    pub method: &'static str,
    pub url: Url,
    /// Lower case names.
    pub headers: Vec<(String, String)>,
}

/// The most directives, and parts in one of them.
const MAX_DIRECTIVES: usize = 8;
const MAX_PARTS: usize = 32;

/// Applies the directives in order, noting every secret and digest in `redactor`.
pub(crate) fn apply(
    directives: &[http::Auth],
    vault: &impl Vault,
    request: &mut Outgoing,
    redactor: &mut Redactor,
) -> Result<(), http::Error> {
    if directives.len() > MAX_DIRECTIVES {
        return Err(http::Error::Limit("too many credential directives".into()));
    }
    for directive in directives {
        let (into, value) = match directive {
            http::Auth::Inject(inject) => (
                &inject.into,
                injected(inject, vault, redactor)?.as_str().to_owned(),
            ),
            http::Auth::Sign(sign) => {
                let digest = signed(sign, vault, request, redactor)?;
                redactor.add(&digest);
                (&sign.into, digest)
            }
        };
        place(request, into, Zeroizing::new(value))?;
    }
    Ok(())
}

fn reveal(
    vault: &impl Vault,
    handle: &str,
    field: &str,
    redactor: &mut Redactor,
) -> Result<Secret, http::Error> {
    let secret = vault.secret(handle, field)?;
    redactor.add(secret.expose());
    Ok(secret)
}

fn bounded<T>(parts: &[T]) -> Result<&[T], http::Error> {
    if parts.len() > MAX_PARTS {
        return Err(http::Error::Limit("too many parts in a directive".into()));
    }
    Ok(parts)
}

fn injected(
    inject: &http::Inject,
    vault: &impl Vault,
    redactor: &mut Redactor,
) -> Result<Zeroizing<String>, http::Error> {
    let mut value = Zeroizing::new(String::new());
    for part in bounded(&inject.value)? {
        match part {
            http::Part::Literal(text) => value.push_str(text),
            http::Part::Secret(field) => {
                value.push_str(reveal(vault, &inject.credential, field, redactor)?.expose());
            }
        }
    }
    Ok(value)
}

/// The digest a sign directive asks for, as text.
fn signed(
    sign: &http::Sign,
    vault: &impl Vault,
    request: &Outgoing,
    redactor: &mut Redactor,
) -> Result<String, http::Error> {
    let mut message = Zeroizing::new(String::new());
    for part in bounded(&sign.message)? {
        match part {
            http::MessagePart::Literal(text) => message.push_str(text),
            http::MessagePart::Secret(field) => {
                message.push_str(reveal(vault, &sign.credential, field, redactor)?.expose());
            }
            http::MessagePart::Method => message.push_str(request.method),
            http::MessagePart::Path => message.push_str(request.url.path()),
            http::MessagePart::Query => message.push_str(request.url.query().unwrap_or_default()),
        }
    }
    let invalid = |why: &str| http::Error::InvalidRequest(why.into());
    let digest = match (sign.algorithm, &sign.key) {
        (http::Digest::Sha256, None) => digest::digest(&digest::SHA256, message.as_bytes())
            .as_ref()
            .to_vec(),
        (http::Digest::HmacSha256, Some(field)) => {
            let secret = reveal(vault, &sign.credential, field, redactor)?;
            let key = Zeroizing::new(match sign.key_encoding {
                http::KeyEncoding::Raw => secret.expose().as_bytes().to_vec(),
                http::KeyEncoding::Base64 => STANDARD
                    .decode(secret.expose())
                    .map_err(|_| http::Error::Credential("the key is not base64".into()))?,
            });
            let key = hmac::Key::new(hmac::HMAC_SHA256, &key);
            hmac::sign(&key, message.as_bytes()).as_ref().to_vec()
        }
        (http::Digest::Sha256, Some(_)) => return Err(invalid("sha256 takes no key")),
        (http::Digest::HmacSha256, None) => return Err(invalid("hmac-sha256 needs a key")),
    };
    Ok(match sign.output {
        http::Encoding::Hex => hex::encode(digest),
        http::Encoding::Base64 => STANDARD.encode(digest),
    })
}

fn place(
    request: &mut Outgoing,
    into: &http::Placement,
    value: Zeroizing<String>,
) -> Result<(), http::Error> {
    match into {
        http::Placement::Header(name) => {
            if let Some(problem) = header_problem(name, &value) {
                return Err(http::Error::Denied(problem.into()));
            }
            let name = name.to_ascii_lowercase();
            request.headers.retain(|(existing, _)| *existing != name);
            request.headers.push((name, value.as_str().to_owned()));
        }
        http::Placement::Query(name) => {
            if name.is_empty() || name.eq_ignore_ascii_case("_method") {
                return Err(http::Error::Denied(
                    "not a query parameter a credential may fill".into(),
                ));
            }
            request.url.query_pairs_mut().append_pair(name, &value);
        }
    }
    Ok(())
}

/// Headers that frame the message, route it, change what it means, or would let a secret come back
/// compressed or in pieces and so slip past redaction.
const HOSTS_HEADERS: [&str; 17] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "expect",
    "accept-encoding",
    "range",
    "if-range",
    "x-http-method-override",
    "x-method-override",
    "x-http-method",
    // Some servers route by these in place of the path that was checked.
    "x-original-url",
    "x-rewrite-url",
];

/// Why a header may not be set, by a plugin or by a directive.
pub(crate) fn header_problem(name: &str, value: &str) -> Option<&'static str> {
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || name.len() > 128 || !name.bytes().all(token) {
        return Some("not a header name");
    }
    let name = name.to_ascii_lowercase();
    if HOSTS_HEADERS.contains(&name.as_str()) || name.starts_with("proxy-") {
        return Some("this header is not a plugin's to set");
    }
    if value.len() > 8192
        || !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..0x7f).contains(&b))
    {
        return Some("not a header value");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Fields(HashMap<&'static str, &'static str>);

    impl Vault for Fields {
        fn secret(&self, handle: &str, field: &str) -> Result<Secret, http::Error> {
            assert_eq!(handle, "broker");
            self.0
                .get(field)
                .map(|v| Secret::new(*v))
                .ok_or_else(|| http::Error::Credential("no such field".into()))
        }
    }

    fn vault() -> Fields {
        Fields(HashMap::from([
            ("api_key", "kitekey123"),
            ("access_token", "token456789"),
            ("request_token", "request987"),
            ("api_secret", "secretXYZ42"),
            ("binary", "CwsLCwsLCwsLCwsLCwsLCwsLCws="),
        ]))
    }

    fn outgoing(url: &str) -> Outgoing {
        Outgoing {
            method: "GET",
            url: Url::parse(url).unwrap(),
            headers: vec![("authorization".into(), "from the plugin".into())],
        }
    }

    fn run(directives: &[http::Auth], url: &str) -> Result<Outgoing, http::Error> {
        let mut request = outgoing(url);
        apply(directives, &vault(), &mut request, &mut Redactor::default())?;
        Ok(request)
    }

    fn secret(field: &str) -> http::Part {
        http::Part::Secret(field.into())
    }

    fn literal(text: &str) -> http::Part {
        http::Part::Literal(text.into())
    }

    fn inject(into: http::Placement, value: Vec<http::Part>) -> http::Auth {
        http::Auth::Inject(http::Inject {
            credential: "broker".into(),
            into,
            value,
        })
    }

    fn sign(
        algorithm: http::Digest,
        key: Option<&str>,
        message: Vec<http::MessagePart>,
        into: http::Placement,
    ) -> http::Sign {
        http::Sign {
            credential: "broker".into(),
            algorithm,
            key: key.map(Into::into),
            key_encoding: http::KeyEncoding::Raw,
            message,
            output: http::Encoding::Hex,
            into,
        }
    }

    #[test]
    fn the_kite_authorization_header_replaces_whatever_the_plugin_put_there() {
        let request = run(
            &[inject(
                http::Placement::Header("Authorization".into()),
                vec![
                    literal("token "),
                    secret("api_key"),
                    literal(":"),
                    secret("access_token"),
                ],
            )],
            "https://api.kite.trade/quote",
        )
        .unwrap();
        assert_eq!(
            request.headers,
            [(
                "authorization".to_owned(),
                "token kitekey123:token456789".to_owned()
            )]
        );
    }

    #[test]
    fn query_parameters_are_encoded() {
        let request = run(
            &[inject(
                http::Placement::Query("api key".into()),
                vec![literal("a&b="), secret("api_key")],
            )],
            "https://x.example/?mode=full",
        )
        .unwrap();
        assert_eq!(
            request.url.query(),
            Some("mode=full&api+key=a%26b%3Dkitekey123")
        );
    }

    #[test]
    fn a_binance_style_signature_covers_the_query_as_it_stands() {
        // printf 'symbol=LTCBTC&timestamp=1499827319559' | openssl dgst -sha256 -hmac secretXYZ42
        let request = run(
            &[http::Auth::Sign(sign(
                http::Digest::HmacSha256,
                Some("api_secret"),
                vec![http::MessagePart::Query],
                http::Placement::Query("signature".into()),
            ))],
            "https://api.binance.com/api/v3/account?symbol=LTCBTC&timestamp=1499827319559",
        )
        .unwrap();
        assert_eq!(
            request.url.query().unwrap(),
            format!("symbol=LTCBTC&timestamp=1499827319559&signature={BINANCE_STYLE}")
        );
    }

    const BINANCE_STYLE: &str = "f6483181b97f12b0b80d9b47e79979f7b8b1bee9168ae1a6766bbb660c460ce9";
    /// printf 'kitekey123request987secretXYZ42' | shasum -a 256
    const KITE_CHECKSUM: &str = "55435eb5cb9c8d4bd48e40aa7e02c893b4d9175641ebef1d8061d2236947eb8f";

    #[test]
    fn the_kite_login_checksum_is_a_digest_over_three_fields() {
        let request = run(
            &[http::Auth::Sign(sign(
                http::Digest::Sha256,
                None,
                ["api_key", "request_token", "api_secret"]
                    .map(|f| http::MessagePart::Secret(f.into()))
                    .to_vec(),
                http::Placement::Query("checksum".into()),
            ))],
            "https://api.kite.trade/session",
        )
        .unwrap();
        assert_eq!(
            request.url.query().unwrap(),
            format!("checksum={KITE_CHECKSUM}")
        );
    }

    #[test]
    fn hmac_with_a_base64_key_and_a_message_of_literals() {
        // RFC 4231, test case 1: twenty bytes of 0x0b over "Hi There".
        let mut directive = sign(
            http::Digest::HmacSha256,
            Some("binary"),
            vec![http::MessagePart::Literal("Hi There".into())],
            http::Placement::Header("x-sign".into()),
        );
        directive.key_encoding = http::KeyEncoding::Base64;
        let request = run(&[http::Auth::Sign(directive)], "https://x.example/").unwrap();
        assert_eq!(
            request.headers[1].1,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn method_and_path_in_base64() {
        // printf 'GET/v1/orders' | openssl dgst -sha256 -binary | base64
        let mut directive = sign(
            http::Digest::Sha256,
            None,
            vec![http::MessagePart::Method, http::MessagePart::Path],
            http::Placement::Header("x-digest".into()),
        );
        directive.output = http::Encoding::Base64;
        let request = run(
            &[http::Auth::Sign(directive)],
            "https://x.example/v1/orders?a=1",
        )
        .unwrap();
        assert_eq!(
            request.headers[1].1,
            "a7t9uY6nja0oseSV0l8qg8fFhCPUnyGkbK5yRYtgcxY="
        );
    }

    #[test]
    fn refused_directives() {
        let url = "https://x.example/";
        let header = |name: &str| http::Placement::Header(name.into());
        let bad = [
            inject(header("Host"), vec![secret("api_key")]),
            inject(header("x\r\ny"), vec![secret("api_key")]),
            inject(header("x-a"), vec![literal("a\r\nb: c")]),
            inject(header("x-a"), vec![secret("nothing")]),
            inject(http::Placement::Query("".into()), vec![secret("api_key")]),
            inject(
                http::Placement::Query("_method".into()),
                vec![literal("delete")],
            ),
            http::Auth::Sign(sign(http::Digest::HmacSha256, None, vec![], header("x-a"))),
            http::Auth::Sign(sign(
                http::Digest::Sha256,
                Some("api_secret"),
                vec![],
                header("x-a"),
            )),
        ];
        for directive in bad {
            assert!(
                run(std::slice::from_ref(&directive), url).is_err(),
                "{directive:?}"
            );
        }
        let mut not_base64 = sign(
            http::Digest::HmacSha256,
            Some("api_secret"),
            vec![],
            header("x-a"),
        );
        not_base64.key_encoding = http::KeyEncoding::Base64;
        let error = run(&[http::Auth::Sign(not_base64)], url).unwrap_err();
        assert!(!format!("{error:?}").contains("secretXYZ42"));
    }

    #[test]
    fn secrets_and_digests_are_noted_for_redaction() {
        let mut request = outgoing("https://x.example/");
        let mut redactor = Redactor::default();
        apply(
            &[http::Auth::Sign(sign(
                http::Digest::Sha256,
                None,
                vec![http::MessagePart::Secret("api_secret".into())],
                http::Placement::Header("x-sum".into()),
            ))],
            &vault(),
            &mut request,
            &mut redactor,
        )
        .unwrap();
        let echo = format!("secretXYZ42 {}", request.headers[1].1);
        assert_eq!(redactor.clean_text(&echo), "[redacted] [redacted]");
    }

    #[test]
    fn headers_a_plugin_may_not_set() {
        for name in [
            "Host",
            "content-length",
            "Transfer-Encoding",
            "connection",
            "keep-alive",
            "upgrade",
            "te",
            "trailer",
            "expect",
            "proxy-authorization",
            "Proxy-Connection",
            "accept-encoding",
            "range",
            "if-range",
            "x-http-method-override",
            "x-method-override",
            "x-http-method",
            "X-Original-URL",
            "x-rewrite-url",
            "",
            "a b",
            "a:b",
        ] {
            assert!(header_problem(name, "v").is_some(), "{name:?}");
        }
        assert!(header_problem("x-api-key", "a\nb").is_some());
        assert!(header_problem("x-api-key", "a\0b").is_some());
        assert!(header_problem("Accept", "application/json").is_none());
    }
}
