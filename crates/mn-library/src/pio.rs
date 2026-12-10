//! PlatformIO packages: registry search, and adding to `lib_deps` without
//! disturbing the rest of `platformio.ini`.

use serde::Serialize;

pub fn search_url(q: &str, page: u32) -> String {
    let mut u = url::Url::parse("https://api.registry.platformio.org/v3/search").expect("static url");
    u.query_pairs_mut().append_pair("query", q.trim()).append_pair("page", &page.max(1).to_string()).append_pair("limit", "20").append_pair("sort", "popularity");
    u.to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PioLib {
    pub owner: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub license: String,
    pub stars: u64,
    pub kind: String,
    /// `owner/name@^version`, ready for lib_deps.
    pub spec: String,
}

pub fn parse_search(body: &str) -> Result<Vec<PioLib>, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| format!("unexpected registry answer: {e}"))?;
    let s = |x: &serde_json::Value, k: &str| x.get(k).and_then(|y| y.as_str()).unwrap_or_default().to_string();
    Ok(v.get("items")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
        .filter(|it| s(it, "type") == "library")
        .map(|it| {
            let owner = it.pointer("/owner/username").and_then(|y| y.as_str()).unwrap_or_default().to_string();
            let name = s(it, "name");
            let version = it.pointer("/version/name").and_then(|y| y.as_str()).unwrap_or_default().to_string();
            let spec = if version.is_empty() { format!("{owner}/{name}") } else { format!("{owner}/{name}@^{version}") };
            PioLib { owner, name, version, description: s(it, "description"), license: s(it, "license"), stars: it.get("stars_count").and_then(|y| y.as_u64()).unwrap_or(0), kind: s(it, "type"), spec }
        })
        .collect())
}

fn header(line: &str) -> Option<&str> {
    let t = line.trim();
    (t.starts_with('[') && t.ends_with(']')).then(|| t[1..t.len() - 1].trim())
}

fn package_of(spec: &str) -> String {
    let s = spec.trim();
    let s = s.split('@').next().unwrap_or(s);
    s.rsplit('/').next().unwrap_or(s).trim().to_ascii_lowercase()
}

/// Add `spec` to `lib_deps` of `[env:<env>]` (or the first env, or `[env]`).
/// Returns the new text, or an error when the section is missing or the package is already there.
pub fn add_lib_dep(ini: &str, env: Option<&str>, spec: &str) -> Result<String, String> {
    let nl = if ini.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = ini.lines().map(str::to_string).collect();
    let want = env.map(|e| format!("env:{e}"));
    let start = lines
        .iter()
        .position(|l| header(l).is_some_and(|h| match &want {
            Some(w) => h == w,
            None => h.starts_with("env:"),
        }))
        .or_else(|| if want.is_none() { lines.iter().position(|l| header(l) == Some("env")) } else { None })
        .ok_or_else(|| match env {
            Some(e) => format!("platformio.ini has no [env:{e}] section"),
            None => "platformio.ini has no [env] section".to_string(),
        })?;
    let end = lines.iter().enumerate().skip(start + 1).find(|(_, l)| header(l).is_some()).map(|(i, _)| i).unwrap_or(lines.len());
    let key = (start + 1..end).find(|&i| {
        let t = lines[i].trim_start();
        !lines[i].starts_with([' ', '\t']) && t.split(['=', ' ', '\t']).next() == Some("lib_deps")
    });
    let pkg = package_of(spec);
    match key {
        Some(k) => {
            let mut last = k;
            let mut indent = "    ".to_string();
            let mut present = lines[k].split_once('=').map(|(_, v)| v.trim().to_string()).into_iter().collect::<Vec<_>>();
            for (i, l) in lines.iter().enumerate().take(end).skip(k + 1) {
                if l.trim().is_empty() || !l.starts_with([' ', '\t']) {
                    break;
                }
                indent = l[..l.len() - l.trim_start().len()].to_string();
                present.push(l.trim().to_string());
                last = i;
            }
            if present.iter().any(|p| !p.is_empty() && !p.starts_with(';') && package_of(p) == pkg) {
                return Err(format!("{pkg} is already in lib_deps"));
            }
            lines.insert(last + 1, format!("{indent}{}", spec.trim()));
        }
        None => {
            let mut at = end;
            while at > start + 1 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.insert(at, "lib_deps =".into());
            lines.insert(at + 1, format!("    {}", spec.trim()));
        }
    }
    let mut out = lines.join(nl);
    if ini.ends_with('\n') {
        out.push_str(nl);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "; PlatformIO\n[platformio]\ndefault_envs = esp32dev\n\n[env:esp32dev]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\nlib_deps =\n    bblanchon/ArduinoJson@^7\n\n[env:pico]\nplatform = raspberrypi\nboard = pico\n";

    #[test]
    fn adds_to_existing_and_new_lib_deps() {
        let a = add_lib_dep(INI, Some("esp32dev"), "knolleary/PubSubClient@^2.8").unwrap();
        assert!(a.contains("lib_deps =\n    bblanchon/ArduinoJson@^7\n    knolleary/PubSubClient@^2.8\n\n[env:pico]"), "{a}");
        let b = add_lib_dep(INI, Some("pico"), "adafruit/Adafruit NeoPixel@^1.15").unwrap();
        assert!(b.ends_with("board = pico\nlib_deps =\n    adafruit/Adafruit NeoPixel@^1.15\n"), "{b}");
        let c = add_lib_dep(INI, None, "x/y").unwrap();
        assert!(c.contains("ArduinoJson@^7\n    x/y\n"), "first env by default");
        assert!(add_lib_dep(INI, Some("esp32dev"), "bblanchon/ArduinoJson@^7.4").unwrap_err().contains("already"));
        assert!(add_lib_dep(INI, Some("nope"), "x/y").unwrap_err().contains("[env:nope]"));
        let inline = "[env:a]\nlib_deps = foo/bar\nboard = x\n";
        assert_eq!(add_lib_dep(inline, Some("a"), "baz/qux").unwrap(), "[env:a]\nlib_deps = foo/bar\n    baz/qux\nboard = x\n");
        assert!(add_lib_dep("[env:a]\r\nboard = x\r\n", Some("a"), "p/q").unwrap().contains("\r\nlib_deps =\r\n    p/q\r\n"));
    }

    #[test]
    fn parses_registry_results() {
        let body = r#"{"total":2,"items":[{"type":"library","owner":{"username":"bblanchon"},"name":"ArduinoJson","description":"JSON","license":"MIT","stars_count":7000,"version":{"name":"7.4.3"}},{"type":"tool","owner":{"username":"x"},"name":"t"}]}"#;
        let r = parse_search(body).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].spec, "bblanchon/ArduinoJson@^7.4.3");
        assert!(search_url("arduino json", 1).contains("query=arduino+json") && search_url("x", 0).contains("page=1"));
    }
}
