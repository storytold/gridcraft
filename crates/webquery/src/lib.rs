//! Native HTTP fetcher for Data > From Web.
//!
//! Performs one bounded HTTPS GET with public-address validation on every hop, no proxy, no
//! cookies and no credentials. Not compiled for WebAssembly.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
mod addr;

use gridcraft_engine::web::WebResponse;

/// Fetches `url`: one bounded GET. The error is a short sentence part for the person, lower case, no trailing period,
/// and never holds a query string, path token or user name.
pub fn fetch(url: &str) -> Result<WebResponse, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = url;
        Err("web data cannot be fetched in this build".into())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        native::fetch_with(url, native::Policy::production())
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::{ErrorKind, Read};
    use std::time::{Duration, Instant};

    use craft_http_url::{Url, UrlError};
    use gridcraft_engine::web::{MAX_RESPONSE_BYTES, WebResponse};

    use crate::addr::{FixedResolver, ResolveError, all_allowed, now, resolve_bounded};

    const MAX_REDIRECTS: usize = 5;
    const TIMEOUT: Duration = Duration::from_secs(60);
    const ACCEPT: &str = "text/html,text/csv,application/json;q=0.9,*/*;q=0.5";
    const USER_AGENT: &str = concat!("GridCraft/", env!("CARGO_PKG_VERSION"));

    #[derive(Clone, Copy)]
    pub(crate) struct Policy {
        pub(crate) allow_http: bool,
        pub(crate) allow_loopback: bool,
        pub(crate) max_bytes: usize,
        pub(crate) timeout: Duration,
    }

    impl Policy {
        pub(crate) fn production() -> Self {
            Self { allow_http: false, allow_loopback: false, max_bytes: MAX_RESPONSE_BYTES, timeout: TIMEOUT }
        }
    }

    pub(crate) fn fetch_with(raw_url: &str, policy: Policy) -> Result<WebResponse, String> {
        let mut current = parse_initial(raw_url, policy)?;
        log::info!("webquery: fetching {}", origin(&current));

        let deadline = now() + policy.timeout;
        let mut visited = vec![current.clone()];

        for hop in 0..=MAX_REDIRECTS {
            let resp = send_hop(&current, policy, deadline)?;
            let status = resp.status().as_u16();
            if is_redirect(status) {
                if hop == MAX_REDIRECTS {
                    return Err("the site redirected too many times".into());
                }
                let next = next_redirect(&current, &resp, policy)?;
                if visited.contains(&next) {
                    return Err("the site redirected in a loop".into());
                }
                visited.push(next.clone());
                current = next;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(format!("the site answered {status}"));
            }
            if status == 206 {
                return Err("the site sent only a part of it".into());
            }
            if status == 204 {
                return Err("the site answered with nothing".into());
            }
            return read_response(resp, policy.max_bytes, &current.host);
        }

        Err("the site redirected too many times".into())
    }

    fn send_hop(url: &Url, policy: Policy, deadline: Instant) -> Result<ureq::http::Response<ureq::Body>, String> {
        let addrs = resolve_bounded(&url.host, url.port, deadline).map_err(|e| match e {
            ResolveError::TimedOut => "the request timed out".to_string(),
            ResolveError::NotFound => format!("couldn't resolve {}", url.host),
        })?;
        if !all_allowed(&addrs, policy.allow_loopback) {
            return Err(format!("{} is a local or private address and cannot be fetched", url.host));
        }

        let remaining = deadline.saturating_duration_since(now());
        if remaining.is_zero() {
            return Err("the request timed out".into());
        }

        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        // No proxy (a proxy resolves hostnames itself, bypassing FixedResolver) and no automatic
        // redirects so every hop is re-validated here.
        let config = ureq::config::Config::builder()
            .tls_config(tls)
            .proxy(None)
            .https_only(!policy.allow_http)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_global(Some(remaining))
            .user_agent(USER_AGENT)
            .accept(ACCEPT)
            .build();
        let agent = ureq::Agent::with_parts(config, ureq::unversioned::transport::DefaultConnector::default(), FixedResolver(addrs));
        agent.get(&request_uri(url)).call().map_err(|e| map_ureq_error(e, &url.host))
    }

    fn read_response(resp: ureq::http::Response<ureq::Body>, max_bytes: usize, host: &str) -> Result<WebResponse, String> {
        let content_type = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        // For uncompressed responses ureq reports Content-Length; reject oversized ones up front.
        // For gzip responses ureq reports None so the post-decompression cap below decides.
        if resp.body().content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err("the response is too large".into());
        }

        // Cap after transparent gzip decompression: reading max_bytes + 1 distinguishes an exact
        // fit from an oversized response without silently truncating.
        let mut reader = resp.into_body().into_reader().take((max_bytes as u64).saturating_add(1));
        let mut body = Vec::new();
        reader.read_to_end(&mut body).map_err(|e| map_ureq_error(ureq::Error::from(e), host))?;

        if body.len() > max_bytes {
            return Err("the response is too large".into());
        }
        if body.is_empty() {
            return Err("the site answered with nothing".into());
        }

        Ok(WebResponse { content_type, body })
    }

    fn parse_initial(raw: &str, policy: Policy) -> Result<Url, String> {
        let url = Url::parse(raw).map_err(map_initial_url_error)?;
        if !policy.allow_http && !url.tls {
            return Err("only https addresses can be fetched".into());
        }
        Ok(url)
    }

    pub(crate) fn resolve_redirect(current: &Url, location: &str, policy: Policy) -> Result<Url, String> {
        let next = current.join(location).map_err(map_redirect_url_error)?;
        if !policy.allow_http && !next.tls {
            return Err("the site redirected to plain http, which is not allowed".into());
        }
        Ok(next)
    }

    fn next_redirect(current: &Url, resp: &ureq::http::Response<ureq::Body>, policy: Policy) -> Result<Url, String> {
        let Some(raw) = resp.headers().get("location") else {
            return Err("the site sent a redirect without a destination".into());
        };
        let location = raw.to_str().map_err(|_| "the site sent an unreadable redirect".to_string())?;
        resolve_redirect(current, location, policy)
    }

    fn is_redirect(status: u16) -> bool {
        matches!(status, 301 | 302 | 303 | 307 | 308)
    }

    fn origin(url: &Url) -> String {
        let scheme = if url.tls { "https" } else { "http" };
        format!("{scheme}://{}", url.host_header())
    }

    fn request_uri(url: &Url) -> String {
        format!("{}{}", origin(url), url.path)
    }

    fn map_initial_url_error(err: UrlError) -> String {
        let msg = err.0.as_str();
        if msg.contains("16 KiB") {
            "the address is too long".into()
        } else if msg.contains("user names") {
            "the address has a user name or password".into()
        } else if msg.contains("only http://") {
            "only https addresses can be fetched".into()
        } else {
            "the address is not a valid web address".into()
        }
    }

    fn map_redirect_url_error(err: UrlError) -> String {
        let msg = err.0.as_str();
        if msg.contains("https to http") {
            "the site redirected to plain http, which is not allowed".into()
        } else if msg.contains("user names") {
            "the site redirected to an address with a user name or password".into()
        } else {
            "the site redirected to an invalid address".into()
        }
    }

    fn map_ureq_error(err: ureq::Error, host: &str) -> String {
        match err {
            ureq::Error::Timeout(_) => "the request timed out".into(),
            ureq::Error::HostNotFound => format!("couldn't resolve {host}"),
            ureq::Error::RequireHttpsOnly(_) => "only https addresses can be fetched".into(),
            ureq::Error::BadUri(_) => "the address is not a valid web address".into(),
            ureq::Error::Tls(_) | ureq::Error::Pem(_) | ureq::Error::Rustls(_) | ureq::Error::TlsRequired => {
                "couldn't verify a secure connection".into()
            }
            ureq::Error::Decompress(_, _) => "the compressed response couldn't be read".into(),
            ureq::Error::LargeResponseHeader(_, _) => "the site's response headers are too large".into(),
            ureq::Error::Protocol(_) => "the site sent an unreadable response".into(),
            ureq::Error::StatusCode(code) => format!("the site answered {code}"),
            ureq::Error::Io(io_err) => match io_err.kind() {
                ErrorKind::TimedOut => "the request timed out".into(),
                ErrorKind::ConnectionRefused => "the site refused the connection".into(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof => {
                    "the connection closed before the response finished".into()
                }
                _ => "couldn't connect to the site".into(),
            },
            _ => "couldn't fetch the address".into(),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use craft_http_url::Url;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    use crate::native::{Policy, fetch_with, resolve_redirect};

    struct TestServer {
        addr: String,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start<F>(expected_requests: usize, handler: F) -> Self
        where
            F: Fn(&str) -> Vec<u8> + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().expect("local addr").to_string();
            let handle = thread::spawn(move || {
                for _ in 0..expected_requests {
                    let Ok((mut stream, _)) = listener.accept() else { break };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut req = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                req.extend_from_slice(&chunk[..n]);
                                if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req_text = String::from_utf8_lossy(&req);
                    let resp = handler(&req_text);
                    let _ = stream.write_all(&resp);
                    let _ = stream.flush();
                }
            });
            Self { addr, handle: Some(handle) }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{path}", self.addr)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                // A test that failed early leaves the thread waiting for requests: these end it.
                while !handle.is_finished() {
                    let _ = std::net::TcpStream::connect(&self.addr);
                    thread::sleep(Duration::from_millis(1));
                }
                let _ = handle.join();
            }
        }
    }

    fn test_policy(max_bytes: usize) -> Policy {
        Policy { allow_http: true, allow_loopback: true, max_bytes, timeout: Duration::from_secs(5) }
    }

    fn request_path(req: &str) -> &str {
        req.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/")
    }

    fn http_response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n").into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn exact_limit_passes_and_one_byte_over_is_refused() {
        let limit = 64;
        let server = TestServer::start(3, move |req| match request_path(req) {
            "/exact" => {
                let body = vec![b'a'; limit];
                http_response("200 OK", &format!("Content-Type: text/csv\r\nContent-Length: {}\r\n", body.len()), &body)
            }
            "/over-cl" => {
                let body = vec![b'b'; limit + 1];
                http_response("200 OK", &format!("Content-Type: text/csv\r\nContent-Length: {}\r\n", body.len()), &body)
            }
            _ => {
                // Close-delimited (no Content-Length) one byte over the limit.
                let body = vec![b'c'; limit + 1];
                http_response("200 OK", "Content-Type: text/csv\r\n", &body)
            }
        });

        let ok = fetch_with(&server.url("/exact"), test_policy(limit)).expect("exact limit succeeds");
        assert_eq!(ok.content_type, "text/csv");
        assert_eq!(ok.body.len(), limit);

        let err_cl = fetch_with(&server.url("/over-cl"), test_policy(limit)).expect_err("over Content-Length refused");
        assert!(err_cl.contains("too large"), "unexpected error: {err_cl}");

        let err_stream = fetch_with(&server.url("/over-stream"), test_policy(limit)).expect_err("over streamed body refused");
        assert!(err_stream.contains("too large"), "unexpected error: {err_stream}");
    }

    #[test]
    fn gzip_inflating_past_limit_is_refused() {
        let limit = 128;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&vec![b'z'; limit + 1]).expect("compress");
        let compressed = encoder.finish().expect("finish gzip");
        assert!(compressed.len() < limit, "compressed payload must be smaller than the uncompressed limit");

        let server = TestServer::start(1, move |_| {
            http_response(
                "200 OK",
                &format!("Content-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n", compressed.len()),
                &compressed,
            )
        });

        let err = fetch_with(&server.url("/bomb"), test_policy(limit)).expect_err("gzip bomb refused");
        assert!(err.contains("too large"), "unexpected error: {err}");
    }

    #[test]
    fn short_body_is_refused() {
        let server = TestServer::start(1, |_| http_response("200 OK", "Content-Type: text/csv\r\nContent-Length: 100\r\n", b"only ten.."));

        let err = fetch_with(&server.url("/short"), test_policy(1024)).expect_err("truncated body refused");
        assert!(err.contains("closed"), "unexpected error: {err}");
    }

    #[test]
    fn status_503_and_empty_responses_are_refused() {
        let server = TestServer::start(3, |req| match request_path(req) {
            "/503" => http_response("503 Service Unavailable", "Content-Length: 4\r\n", b"busy"),
            "/204" => http_response("204 No Content", "", b""),
            _ => http_response("200 OK", "Content-Length: 0\r\n", b""),
        });

        let err_503 = fetch_with(&server.url("/503"), test_policy(1024)).expect_err("503 refused");
        assert_eq!(err_503, "the site answered 503");

        let err_204 = fetch_with(&server.url("/204"), test_policy(1024)).expect_err("204 refused");
        assert!(err_204.contains("nothing"), "unexpected error: {err_204}");

        let err_empty = fetch_with(&server.url("/empty"), test_policy(1024)).expect_err("empty 200 refused");
        assert!(err_empty.contains("nothing"), "unexpected error: {err_empty}");
    }

    #[test]
    fn redirects_follow_within_limit_and_refuse_loops_and_disallowed_targets() {
        let server = TestServer::start(11, |req| match request_path(req) {
            "/start" => {
                let lower = req.to_ascii_lowercase();
                assert!(lower.contains("user-agent: gridcraft/"), "missing User-Agent: {req}");
                assert!(lower.contains("accept: text/html,text/csv,application/json;q=0.9,*/*;q=0.5"), "missing Accept: {req}");
                assert!(!lower.contains("cookie:"), "must not send cookies: {req}");
                assert!(!lower.contains("referer:"), "must not send referer: {req}");
                http_response("302 Found", "Location: /final\r\n", b"")
            }
            "/final" => http_response("200 OK", "Content-Type: application/json\r\nContent-Length: 9\r\n", br#"[{"a":1}]"#),
            "/loop-a" => http_response("302 Found", "Location: /loop-b\r\n", b""),
            "/loop-b" => http_response("302 Found", "Location: /loop-a\r\n", b""),
            "/to-private" => http_response("302 Found", "Location: http://169.254.169.254/latest/meta-data\r\n", b""),
            p if p.starts_with("/hop-") => {
                let n: usize = p.trim_start_matches("/hop-").parse().unwrap_or(0);
                http_response("302 Found", &format!("Location: /hop-{}\r\n", n + 1), b"")
            }
            _ => http_response("404 Not Found", "", b""),
        });

        let ok = fetch_with(&server.url("/start"), test_policy(1024)).expect("redirect followed");
        assert_eq!(ok.content_type, "application/json");
        assert_eq!(ok.body, br#"[{"a":1}]"#);

        let err_loop = fetch_with(&server.url("/loop-a"), test_policy(1024)).expect_err("redirect loop refused");
        assert!(err_loop.contains("loop"), "unexpected error: {err_loop}");

        let err_ssrf = fetch_with(&server.url("/to-private"), test_policy(1024)).expect_err("redirect to private IP refused");
        assert!(err_ssrf.contains("169.254.169.254") && err_ssrf.contains("private"), "unexpected error: {err_ssrf}");

        let err_many = fetch_with(&server.url("/hop-0"), test_policy(1024)).expect_err("6th redirect refused");
        assert!(err_many.contains("too many"), "unexpected error: {err_many}");

        // Redirect from https to http is refused under production policy.
        let https = Url::parse("https://example.com/start").expect("parse https");
        let err_downgrade = resolve_redirect(&https, "http://example.com/plain", Policy::production()).expect_err("https->http refused");
        assert!(err_downgrade.contains("http"), "unexpected error: {err_downgrade}");
    }

    #[test]
    fn errors_never_leak_query_string_secret() {
        let secret = "top-secret-token-9f8e7d";
        let server = TestServer::start(3, |req| match request_path(req) {
            p if p.starts_with("/fail") => http_response("503 Service Unavailable", "Content-Length: 0\r\n", b""),
            p if p.starts_with("/redir-private") => http_response("302 Found", "Location: http://10.0.0.1/data?key=top-secret-token-9f8e7d\r\n", b""),
            _ => http_response("302 Found", "Location: ftp://example.com/x?key=top-secret-token-9f8e7d\r\n", b""),
        });

        let cases = [
            fetch_with(&server.url(&format!("/fail?token={secret}")), test_policy(1024)),
            fetch_with(&server.url(&format!("/redir-private?token={secret}")), test_policy(1024)),
            fetch_with(&server.url(&format!("/redir-bad?token={secret}")), test_policy(1024)),
            fetch_with(&format!("http://example.com/x?token={secret}"), Policy::production()),
            fetch_with(&format!("https://alice:pw@example.com/x?token={secret}"), Policy::production()),
            fetch_with(&format!("https://127.0.0.1/x?token={secret}"), Policy::production()),
        ];

        for result in cases {
            let err = result.expect_err("must fail");
            assert!(!err.contains(secret), "error leaked query secret: {err}");
            assert!(!err.contains("alice"), "error leaked user name: {err}");
            assert!(!err.ends_with('.'), "error must not end with a period: {err}");
            assert_eq!(err.chars().next(), err.chars().next().map(|c| c.to_ascii_lowercase()), "error must start lower case: {err}");
        }
    }
}
