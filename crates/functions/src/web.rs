//! WEBSERVICE.

use std::fmt::Debug;

use gridcraft_core::{CellError, Value};

use crate::util::{R, text};
use crate::{Arg, Ctx};

/// Longest URL WEBSERVICE accepts, in characters.
const MAX_URL: usize = 2048;
/// Longest response WEBSERVICE returns, in characters (the most a cell holds).
const MAX_RESPONSE: usize = 32_767;

/// The workbook a WEBSERVICE request comes from, as far as the host application knows it. The
/// default is what is known of no workbook: no number, no file, not trusted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebOrigin {
    /// The open document's number, unique within one run of the application. It is not the
    /// identity of a file: opening the same file again gives another number.
    pub document: Option<u64>,
    /// Where the document was opened from or last saved to, if it has a file.
    pub path: Option<String>,
    /// The engine's trust state of the document: true for one made in this session, until a paste
    /// that brings formulas or other active content from a file. False for one read from a file,
    /// and when nothing is known. It does not prove that all the content originated in this session
    /// (a values-only paste from a file leaves it true), and it is not a decision that the workbook
    /// may use the network.
    pub trusted: bool,
}

/// Why a WEBSERVICE request is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebReason {
    /// The calculation that runs as a workbook is opened, before the user has done anything in it.
    Open,
    /// A calculation of cells after that: an edit, or Calculate Now.
    Calculate,
    /// Showing what a formula gives without storing it (Evaluate Formula, `formulas.evaluate`).
    Preview,
}

/// One WEBSERVICE request, for the host to decide about and answer.
#[derive(Clone, Copy, Debug)]
pub struct WebRequest<'a> {
    /// An `http` or `https` URL that passed WEBSERVICE's checks.
    pub url: &'a str,
    pub origin: &'a WebOrigin,
    pub reason: WebReason,
}

/// Fetches what WEBSERVICE asks for. The host installs one; without it every WEBSERVICE is `#VALUE!`.
///
/// `get` runs while formulas calculate, so it should return promptly (apply a timeout) and may
/// refuse any URL: `None` means "no answer" and the cell shows `#VALUE!`. By the time it is called
/// the URL is a well-formed `http` or `https` URL of at most 2048 characters. A host that makes real
/// requests decides what a workbook may reach (local addresses, redirects, credentials, size).
pub trait WebFetcher: Debug + Send + Sync {
    /// The response body as text, or `None` when the request fails.
    fn get(&self, request: &WebRequest<'_>) -> Option<String>;
}

/// Whether `url` is an `http://` or `https://` URL with a well-formed authority (a host, and a
/// port that is a number if there is one) and no spaces or control characters.
fn is_http_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        url.get(8..)
    } else if lower.starts_with("http://") {
        url.get(7..)
    } else {
        None
    };
    rest.is_some_and(|r| is_authority(r.split(['/', '?', '#']).next().unwrap_or_default()))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `[userinfo@]host[:port]`, the host a name, an address or a bracketed IPv6 address. A backslash is
/// refused: URL libraries disagree on whether it ends the authority.
fn is_authority(authority: &str) -> bool {
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host_ok, port) = match host_port.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((host, after)) => {
                let ok = host.parse::<std::net::Ipv6Addr>().is_ok();
                match after.strip_prefix(':') {
                    Some(port) => (ok, Some(port)),
                    None => (ok && after.is_empty(), None),
                }
            }
            None => (false, None),
        },
        None => {
            let (host, port) = host_port.split_once(':').map_or((host_port, None), |(h, p)| (h, Some(p)));
            (!host.is_empty() && !host.contains(['[', ']']), port)
        }
    };
    host_ok && !authority.contains('\\') && port.is_none_or(|p| p.is_empty() || (p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok()))
}

/// WEBSERVICE(url): the text a web service returns for `url`.
pub(crate) fn webservice(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let url = text(a, 0)?;
    if url.chars().take(MAX_URL + 1).count() > MAX_URL || !is_http_url(&url) {
        return Err(CellError::Value);
    }
    let body = c.web_get(&url).ok_or(CellError::Value)?;
    if body.chars().take(MAX_RESPONSE + 1).count() > MAX_RESPONSE {
        return Err(CellError::Value);
    }
    Ok(Value::from(body))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use gridcraft_core::{CellError, Value};

    use crate::util::testutil::{ev, t};
    use crate::{Arg, Ctx, call, lookup};

    #[test]
    fn accepts_only_plain_http_urls() {
        for bad in [
            "http://:80/x",
            "https://@/x",
            "http://user@:80",
            "http://a:port/",
            "http://a:65536",
            "http://a:-1",
            "http://[]/",
            "http://[::1",
            "http://[::1]x",
            "http://[a]/",
            "http://a]/",
            "http://a\\b/",
            "http://a:1:2/",
            "http://[::::]/",
            "http://[:]/",
            "http://[1:2]/",
            "http://[::1.2.3]/",
            "http://[12345::]/",
        ] {
            assert!(!super::is_http_url(bad), "{bad:?}");
        }
        for ok in [
            "http://user:pw@a.test:80/x",
            "http://a.test:/x",
            "http://[2001:db8::1]/a%2Fb",
            "http://a:65535?q=[1]",
            "http://a",
            "https://a.test/x?y=1#z",
            "HTTP://A.TEST",
            "https://[::1]:8080/",
            "https://a.test/a%20b",
        ] {
            assert!(super::is_http_url(ok), "{ok}");
        }
        for bad in [
            "",
            "a.test",
            "ftp://a.test",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "http://",
            "https://",
            "http:///x",
            "https:// a.test",
            "http://a\u{0}b",
            "http://a b",
            "httpx://a",
            "//a.test",
            " http://a.test",
            "http://a.test\n",
        ] {
            assert!(!super::is_http_url(bad), "{bad:?}");
        }
        // Slicing near the scheme must not split a multibyte character.
        assert!(!super::is_http_url("httpé://a"));
        assert!(!super::is_http_url("日本語日本語日本語"));
    }

    /// Records the URLs it is asked for and answers with a fixed body.
    struct Recording {
        urls: Mutex<Vec<String>>,
        body: String,
    }

    impl Ctx for Recording {
        fn date_system(&self) -> gridcraft_core::DateSystem {
            gridcraft_core::DateSystem::D1900
        }
        fn now_serial(&self) -> f64 {
            0.0
        }
        fn random(&mut self) -> f64 {
            0.0
        }
        fn web_get(&mut self, url: &str) -> Option<String> {
            self.urls.lock().ok()?.push(url.to_string());
            Some(self.body.clone())
        }
    }

    fn fetch(body: &str, url: &str) -> (Value, Vec<String>) {
        let mut c = Recording { urls: Mutex::new(vec![]), body: body.to_string() };
        let spec = lookup("WEBSERVICE").unwrap();
        let v = call(spec, &[Arg::val(url)], &mut c);
        let urls = c.urls.into_inner().unwrap();
        (v, urls)
    }

    #[test]
    fn webservice_asks_the_host_only_for_valid_urls() {
        let (v, urls) = fetch("body", "https://a.test/x");
        assert_eq!(v, Value::from("body"));
        assert_eq!(urls, ["https://a.test/x"]);

        for bad in ["ftp://a.test", "file:///etc/hosts", "", "not a url"] {
            let (v, urls) = fetch("body", bad);
            assert_eq!(v, Value::Error(CellError::Value), "{bad:?}");
            assert!(urls.is_empty(), "{bad:?} must not reach the host");
        }
        let long = format!("https://a.test/{}", "a".repeat(2034));
        assert_eq!(long.chars().count(), 2049);
        assert!(fetch("body", &long).1.is_empty());
        let max = format!("https://a.test/{}", "a".repeat(2033));
        assert_eq!(fetch("body", &max).1.len(), 1);
    }

    #[test]
    fn webservice_caps_the_response() {
        assert_eq!(fetch(&"x".repeat(32_767), "http://a.test").0, Value::from("x".repeat(32_767)));
        assert_eq!(fetch(&"x".repeat(32_768), "http://a.test").0, Value::Error(CellError::Value));
        // Characters, not bytes.
        assert_eq!(fetch(&"é".repeat(32_767), "http://a.test").0, Value::from("é".repeat(32_767)));
        assert_eq!(fetch("", "http://a.test").0, Value::from(""));
    }

    #[test]
    fn webservice_has_no_answer_without_a_host_fetcher() {
        assert_eq!(ev("WEBSERVICE", vec![t("https://a.test")]), Value::Error(CellError::Value));
    }

    #[test]
    fn webservice_propagates_an_error_argument() {
        assert_eq!(ev("WEBSERVICE", vec![crate::util::testutil::e(CellError::NA)]), Value::Error(CellError::NA));
        assert_eq!(ev("WEBSERVICE", vec![crate::util::testutil::n(1.0)]), Value::Error(CellError::Value));
    }
}
