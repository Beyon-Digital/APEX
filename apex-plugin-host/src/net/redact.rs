//! Takes secrets back out of what a server sends, in the forms a server is likely to echo them.
//! It is a second line: the first is that a secret only goes to hosts the user bound it to.

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use zeroize::Zeroizing;

const MARK: &[u8] = b"[redacted]";

#[derive(Default)]
pub(crate) struct Redactor {
    needles: Vec<Zeroizing<Vec<u8>>>,
}

impl Redactor {
    pub(crate) fn add(&mut self, secret: &str) {
        if secret.is_empty() {
            return;
        }
        let form: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
        let percent = form.replace('+', "%20");
        let json = serde_json::Value::from(secret).to_string();
        let mut forms = vec![
            secret.to_owned(),
            lower_escapes(&form),
            lower_escapes(&percent),
            form,
            percent,
            json[1..json.len() - 1].to_owned(),
        ];
        for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
            forms.push(engine.encode(secret));
        }
        for form in forms {
            let needle = Zeroizing::new(form.into_bytes());
            if !self.needles.contains(&needle) {
                self.needles.push(needle);
            }
        }
    }

    pub(crate) fn clean(&self, bytes: Vec<u8>) -> Vec<u8> {
        // Every occurrence first, so that one secret inside or across another leaves no remains.
        let mut found: Vec<(usize, usize)> = Vec::new();
        for needle in &self.needles {
            let first = needle[0];
            for (start, window) in bytes.windows(needle.len()).enumerate() {
                if window[0] == first && window == needle.as_slice() {
                    found.push((start, start + needle.len()));
                }
            }
        }
        if found.is_empty() {
            return bytes;
        }
        found.sort_unstable();
        let mut out = Vec::with_capacity(bytes.len());
        let (mut copied, mut hidden) = (0, 0);
        for (start, end) in found {
            if start >= hidden {
                out.extend_from_slice(&bytes[copied.max(hidden)..start]);
                out.extend_from_slice(MARK);
            }
            hidden = hidden.max(end);
            copied = hidden;
        }
        out.extend_from_slice(&bytes[hidden..]);
        out
    }

    pub(crate) fn clean_text(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.clean(text.as_bytes().to_vec())).into_owned()
    }
}

/// `%2B` as `%2b`.
fn lower_escapes(text: &str) -> String {
    let mut escaped = 0;
    text.chars()
        .map(|c| {
            if c == '%' {
                escaped = 2;
                return c;
            }
            if escaped > 0 {
                escaped -= 1;
                return c.to_ascii_lowercase();
            }
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor(secret: &str) -> Redactor {
        let mut redactor = Redactor::default();
        redactor.add(secret);
        redactor
    }

    #[test]
    fn removes_the_secret_in_its_likely_forms() {
        let secret = "s3cr3t+/\"value\" here";
        let echoed = [
            secret,
            "s3cr3t%2B%2F%22value%22+here",
            "s3cr3t%2B%2F%22value%22%20here",
            "czNjcjN0Ky8idmFsdWUiIGhlcmU=",
            "czNjcjN0Ky8idmFsdWUiIGhlcmU",
            "s3cr3t+/\\\"value\\\" here",
        ];
        let body = format!("<{}>", echoed.join("|"));
        let cleaned = redactor(secret).clean_text(&body);
        assert_eq!(cleaned, format!("<{}>", ["[redacted]"; 6].join("|")));
    }

    #[test]
    fn leaves_other_bytes_alone() {
        let body = vec![0, 159, 146, 150, b'a', b'b'];
        assert_eq!(redactor("secret-value").clean(body.clone()), body);
        assert_eq!(Redactor::default().clean(body.clone()), body);
    }

    #[test]
    fn repeated_and_overlapping_secrets() {
        let mut redactor = redactor("abcdefgh");
        redactor.add("abcdefghijkl");
        assert_eq!(
            redactor.clean_text("abcdefghijkl abcdefghabcdefgh"),
            "[redacted] [redacted][redacted]"
        );
    }
}
