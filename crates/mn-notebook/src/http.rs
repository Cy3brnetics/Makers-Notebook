//! `http` cells: an HTTP request written as text.
//!
//! ````text
//! ```http {run}
//! POST http://bench-esp.local/api/led
//! Content-Type: application/json
//!
//! {"on": true}
//! ```
//! ````
//!
//! The first line is `METHOD URL` (or just a URL for GET), then headers until
//! a blank line, then the body. The output is the status line, the response
//! headers worth seeing, and the body (JSON pretty-printed, capped).
//! Needs the `net` capability; nothing else (no files, no cookies kept).

use std::time::{Duration, Instant};

pub const MAX_BODY: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

pub fn parse(src: &str) -> Result<Request, String> {
    let mut lines = src.lines().skip_while(|l| l.trim().is_empty() || l.trim_start().starts_with('#'));
    let first = lines.next().ok_or("an http cell needs a request line, e.g. `GET https://example.com`")?.trim();
    let (method, url) = match first.split_once(char::is_whitespace) {
        Some((m, u)) if METHODS.contains(&m.to_ascii_uppercase().as_str()) => (m.to_ascii_uppercase(), u.trim()),
        _ => ("GET".to_string(), first),
    };
    // `HTTP/1.1` at the end of the request line is allowed and ignored.
    let url = url.strip_suffix("HTTP/1.1").or_else(|| url.strip_suffix("HTTP/2")).unwrap_or(url).trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("only http:// and https:// URLs: `{url}`"));
    }
    let mut headers = Vec::new();
    let mut body = Vec::new();
    let mut in_body = false;
    for l in lines {
        if in_body {
            body.push(l);
        } else if l.trim().is_empty() {
            in_body = true;
        } else {
            let (k, v) = l.split_once(':').ok_or_else(|| format!("not a header line: `{l}` (a blank line starts the body)"))?;
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(Request { method, url, headers, body: body.join("\n").trim_end().to_string() })
}

/// Run a request. `(ok, text)`: ok is a 2xx status.
pub fn run(src: &str, limit: Duration) -> (bool, String) {
    let req = match parse(src) {
        Ok(r) => r,
        Err(e) => return (false, e),
    };
    send(req, limit)
}

/// A whole-body placeholder copies one declared output, encoded as JSON.
/// Parse the request first so dependency contents cannot introduce headers.
pub fn with_inputs(src: &str, inputs: &serde_json::Map<String, serde_json::Value>) -> Result<Request, String> {
    let mut req = parse(src)?;
    let id = req.body.trim().strip_prefix("{{inputs.").and_then(|s| s.strip_suffix("}}"))
        .ok_or("Use {{inputs.cell_id}} as the HTTP request body")?;
    let value = inputs.get(id).ok_or_else(|| format!("Undeclared HTTP payload dependency {id}"))?;
    req.body = value.to_string();
    if !req.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
        req.headers.push(("Content-Type".into(), "application/json".into()));
    }
    Ok(req)
}

pub fn send(req: Request, limit: Duration) -> (bool, String) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(limit))
        .http_status_as_error(false)
        .max_redirects(5)
        .user_agent("makers-notebook")
        .build()
        .into();
    let t = Instant::now();
    let mut b = ureq::http::Request::builder().method(req.method.as_str()).uri(&req.url);
    for (k, v) in &req.headers {
        b = b.header(k, v);
    }
    let r = match b.body(req.body.clone()) {
        Ok(r) => r,
        Err(e) => return (false, format!("bad request: {e}")),
    };
    let mut resp = match agent.run(r) {
        Ok(r) => r,
        Err(e) => return (false, format!("{e}")),
    };
    let ms = t.elapsed().as_millis();
    let status = resp.status();
    let mut out = format!("{} {} ({ms} ms)\n", status.as_u16(), status.canonical_reason().unwrap_or(""));
    for (k, v) in resp.headers() {
        let k = k.as_str();
        if matches!(k, "content-type" | "content-length" | "location" | "retry-after" | "www-authenticate") {
            out.push_str(&format!("{k}: {}\n", v.to_str().unwrap_or("?")));
        }
    }
    let json = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|c| c.contains("json"));
    let body = match resp.body_mut().with_config().limit(MAX_BODY).read_to_vec() {
        Ok(b) => b,
        Err(e) => return (false, format!("{out}\nreading the body failed: {e}")),
    };
    if !body.is_empty() {
        out.push('\n');
        let text = String::from_utf8_lossy(&body);
        let pretty = json.then(|| serde_json::from_slice::<serde_json::Value>(&body).ok().and_then(|v| serde_json::to_string_pretty(&v).ok())).flatten();
        out.push_str(pretty.as_deref().unwrap_or(&text));
        out.push('\n');
    }
    (status.is_success(), out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn parses_requests() {
        let r = parse("POST http://x/api HTTP/1.1\nContent-Type: application/json\n\n{\"a\": 1}\n").unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str(), r.body.as_str()), ("POST", "http://x/api", "{\"a\": 1}"));
        assert_eq!(r.headers, [("Content-Type".to_string(), "application/json".to_string())]);
        assert_eq!(parse("# comment\nhttps://example.com\n").unwrap().method, "GET");
        assert!(parse("file:///etc/passwd").is_err());
        assert!(parse("GET http://x\nnot a header\n").is_err());
    }

    #[test]
    fn pipes_only_declared_values_into_the_body() {
        let inputs = serde_json::Map::from_iter([("sample".into(), serde_json::json!({"value":"a\nb"}))]);
        let src = "POST http://localhost/data\n\n{{inputs.sample}}";
        let req = with_inputs(src, &inputs).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&req.body).unwrap(), inputs["sample"]);
        assert_eq!(req.headers.len(), 1);
        assert!(with_inputs(&src.replace("sample", "missing"), &inputs).is_err());
        assert!(with_inputs(&src.replace("}}", "}"), &inputs).is_err());
    }

    #[test]
    fn runs_against_a_local_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            // Headers and body may arrive in separate reads.
            s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.ends_with(b"on") {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let req = String::from_utf8_lossy(&req).to_string();
            let body = "{\"echo\":true,\"n\":[1,2]}";
            write!(s, "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Secret: hide\r\n\r\n{body}", body.len()).unwrap();
            req
        });
        let (ok, out) = run(&format!("POST http://127.0.0.1:{port}/led\nX-Test: 1\n\non"), Duration::from_secs(5));
        let req = srv.join().unwrap();
        assert!(req.starts_with("POST /led HTTP/1.1") && req.contains("x-test: 1") && req.ends_with("on"), "{req}");
        assert!(ok, "{out}");
        assert!(out.starts_with("201 Created ("), "{out}");
        assert!(out.contains("content-type: application/json") && !out.contains("x-secret"), "{out}");
        assert!(out.contains("\"echo\": true"), "pretty JSON: {out}");
    }
}
