//! SearXNG search over its JSON API, plus the settings for a local instance (ADR 0027 §4).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub engines: Vec<String>,
    pub category: String,
    pub magnet: Option<String>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub size: Option<String>,
    pub published: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct SearchPage {
    pub query: String,
    pub results: Vec<SearchResult>,
    pub suggestions: Vec<String>,
    pub answers: Vec<String>,
    pub unresponsive: Vec<String>,
}

/// The search URL for an instance.
/// `language` is a SearXNG language code ("en-US", "de", or "auto").
pub fn search_url(base: &str, q: &str, category: &str, page: u32, safesearch: u8, language: &str) -> Result<url::Url, String> {
    let mut u = url::Url::parse(base.trim()).map_err(|e| format!("SearXNG address: {e}"))?;
    let path = u.path().trim_end_matches('/').to_string();
    u.set_path(&format!("{path}/search"));
    u.query_pairs_mut()
        .append_pair("q", q)
        .append_pair("format", "json")
        .append_pair("categories", if category.is_empty() { "general" } else { category })
        .append_pair("pageno", &page.max(1).to_string())
        .append_pair("safesearch", &safesearch.min(2).to_string())
        .append_pair("language", if language.trim().is_empty() { "auto" } else { language.trim() });
    Ok(u)
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

pub fn parse(query: &str, body: &str) -> Result<SearchPage, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "the instance did not return JSON: turn on the json format in its settings.yml (search.formats)".to_string())?;
    let mut page = SearchPage { query: query.to_string(), ..Default::default() };
    for r in v.get("results").and_then(|x| x.as_array()).into_iter().flatten() {
        let engines = r.get("engines").and_then(|e| e.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_else(|| vec![s(r, "engine")]);
        let size = match r.get("filesize") {
            Some(Value::String(x)) => Some(x.clone()),
            Some(Value::Number(n)) => n.as_u64().map(human_bytes),
            _ => None,
        };
        page.results.push(SearchResult {
            title: s(r, "title"),
            url: s(r, "url"),
            snippet: s(r, "content"),
            engines,
            category: s(r, "category"),
            magnet: r.get("magnetlink").and_then(|m| m.as_str()).filter(|m| m.starts_with("magnet:")).map(str::to_string),
            seeders: r.get("seed").and_then(|x| x.as_u64()),
            leechers: r.get("leech").and_then(|x| x.as_u64()),
            size,
            published: r.get("publishedDate").and_then(|x| x.as_str()).map(str::to_string),
        });
    }
    page.suggestions = v.get("suggestions").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    page.answers = v.get("answers").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string).or_else(|| x.get("answer").and_then(|y| y.as_str()).map(str::to_string))).collect()).unwrap_or_default();
    page.unresponsive = v.get("unresponsive_engines").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|x| x.get(0).and_then(|y| y.as_str()).map(str::to_string)).collect()).unwrap_or_default();
    Ok(page)
}

pub fn human_bytes(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut f = n as f64;
    let mut i = 0;
    while f >= 1024.0 && i < units.len() - 1 {
        f /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{f:.1} {}", units[i])
    }
}

/// What an HTTP status from an instance means for the user.
pub fn status_message(code: u16) -> String {
    match code {
        403 => "the instance refused the JSON API (403). Public instances usually turn it off: run the local SearXNG from the Web settings, or use your own instance".into(),
        429 => "the instance is rate-limiting this address (429). The local SearXNG has no limiter".into(),
        c => format!("the instance answered HTTP {c}"),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalInstance {
    pub port: u16,
    /// The proxy the instance sends its searches through (None: direct).
    pub outgoing_proxy: Option<String>,
    /// Route label at start, shown in the UI ("direct", "Tor", "SOCKS 10.64.0.1:1080").
    pub route: String,
}

/// `settings.yml` for the local container: JSON on, no limiter, random secret, optional outgoing proxy.
pub fn local_settings_yaml(secret: &str, outgoing_proxy: Option<&str>, tor: bool) -> String {
    let mut y = format!(
        "use_default_settings: true\nserver:\n  secret_key: \"{secret}\"\n  limiter: false\n  public_instance: false\n  image_proxy: false\n  method: \"GET\"\nsearch:\n  safe_search: 0\n  formats:\n    - html\n    - json\nui:\n  query_in_title: false\n"
    );
    if let Some(p) = outgoing_proxy {
        y.push_str(&format!("outgoing:\n  request_timeout: {}\n  proxies:\n    all://:\n      - {p}\n", if tor { "10.0" } else { "6.0" }));
        if tor {
            y.push_str("  using_tor_proxy: true\n  extra_proxy_timeout: 10\n");
        }
    }
    y
}

/// Is this proxy URL on the loopback interface (then the container needs the host's network)?
pub fn proxy_is_loopback(proxy: &str) -> bool {
    let rest = proxy.split("://").nth(1).unwrap_or(proxy);
    let host = rest.rsplit_once('@').map(|(_, h)| h).unwrap_or(rest);
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host).trim_matches(['[', ']']);
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `docker run` arguments for the local instance, which only ever listens on 127.0.0.1.
///
/// With a proxy on the host's loopback (the app's Tor, an SSH `-D`), the container
/// shares the host network so it can reach it, and binds to 127.0.0.1 itself.
/// Otherwise it is bridged and published on 127.0.0.1 only. `FORCE_OWNERSHIP=false`
/// keeps the entrypoint from chowning the config directory away from the user.
pub fn docker_run_args(config_dir: &str, port: u16, host_network: bool) -> Vec<String> {
    let mut a: Vec<String> = ["run", "-d", "--rm", "--name", LOCAL_CONTAINER, "-e", "FORCE_OWNERSHIP=false"].map(String::from).to_vec();
    if host_network {
        a.extend(["--network".into(), "host".into(), "-e".into(), "GRANIAN_HOST=127.0.0.1".into(), "-e".into(), format!("GRANIAN_PORT={port}")]);
    } else {
        a.extend(["-p".into(), format!("127.0.0.1:{port}:8080"), "--add-host=host.docker.internal:host-gateway".into()]);
    }
    a.extend(["-v".into(), format!("{config_dir}:/etc/searxng:ro"), LOCAL_IMAGE.into()]);
    a
}

pub const LOCAL_CONTAINER: &str = "mn-searxng";
pub const LOCAL_IMAGE: &str = "docker.io/searxng/searxng:latest";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_urls_and_parses_results() {
        let u = search_url("http://127.0.0.1:8888/", "esp32 i2s dac", "files", 2, 0, "en-US").unwrap();
        assert_eq!(u.as_str(), "http://127.0.0.1:8888/search?q=esp32+i2s+dac&format=json&categories=files&pageno=2&safesearch=0&language=en-US");
        let body = r#"{"query":"x","results":[
          {"title":"UDA1334A","url":"https://learn.adafruit.com/x","content":"I2S DAC","engines":["duckduckgo","brave"],"category":"general"},
          {"title":"Sintel","url":"https://t/x","content":"","engine":"solidtorrents","category":"files","magnetlink":"magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10","seed":12,"leech":3,"filesize":135266304}
        ],"suggestions":["esp32 dac"],"answers":[],"unresponsive_engines":[["google","timeout"]]}"#;
        let p = parse("x", body).unwrap();
        assert_eq!(p.results.len(), 2);
        assert_eq!(p.results[0].engines, vec!["duckduckgo", "brave"]);
        assert_eq!(p.results[1].magnet.as_deref().map(|m| &m[..20]), Some("magnet:?xt=urn:btih:"));
        assert_eq!(p.results[1].size.as_deref(), Some("129.0 MB"));
        assert_eq!(p.unresponsive, vec!["google"]);
        assert!(parse("x", "<html>").unwrap_err().contains("json format"));
        assert!(status_message(403).contains("local SearXNG"));
    }

    #[test]
    fn local_settings() {
        let y = local_settings_yaml("abc", Some("socks5h://127.0.0.1:19050"), true);
        assert!(y.contains("- json") && y.contains("limiter: false") && y.contains("using_tor_proxy: true"));
        assert!(!local_settings_yaml("abc", None, false).contains("outgoing"));
        assert!(!local_settings_yaml("abc", Some("socks5h://10.64.0.1:1080"), false).contains("using_tor_proxy"));
        let bridged = docker_run_args("/x", 8888, false);
        assert!(bridged.contains(&"127.0.0.1:8888:8080".to_string()) && !bridged.contains(&"host".to_string()));
        let host = docker_run_args("/x", 8888, true);
        assert!(host.contains(&"GRANIAN_HOST=127.0.0.1".to_string()) && host.contains(&"GRANIAN_PORT=8888".to_string()));
        assert!(host.contains(&"FORCE_OWNERSHIP=false".to_string()) && host.last().unwrap().contains("searxng"));
        assert!(proxy_is_loopback("socks5h://127.0.0.1:19050") && proxy_is_loopback("socks5h://u:p@localhost:1080") && proxy_is_loopback("socks5h://[::1]:9050"));
        assert!(!proxy_is_loopback("socks5h://10.64.0.1:1080"));
    }
}
