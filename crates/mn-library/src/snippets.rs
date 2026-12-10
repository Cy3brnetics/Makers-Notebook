//! Maker code snippets, offline. Every C++ snippet compiles for ESP32
//! (Arduino core 3.x); the OpenSCAD ones render and the Python ones parse.

use crate::{blocks, score};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snippet {
    pub id: String,
    /// cpp | python | openscad
    pub lang: String,
    pub title: String,
    pub tags: Vec<String>,
    pub about: String,
    /// A library to install first, if any.
    pub needs: String,
    pub code: String,
}

pub fn all() -> Vec<Snippet> {
    blocks(include_str!("../data/snippets.txt"))
        .into_iter()
        .map(|b| Snippet { lang: b.get("lang"), title: b.get("title"), tags: b.list("tags"), about: b.get("about"), needs: b.get("needs"), code: b.body.clone(), id: b.id })
        .collect()
}

pub fn search<'a>(all: &'a [Snippet], q: &str, lang: Option<&str>) -> Vec<&'a Snippet> {
    let mut v: Vec<(u32, &Snippet)> = all
        .iter()
        .filter(|s| lang.is_none_or(|l| l.is_empty() || s.lang == l))
        .filter_map(|s| {
            let sc = score(q, &s.title, &format!("{} {} {}", s.tags.join(" "), s.about, s.needs));
            (sc > 0).then_some((sc, s))
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter().map(|(_, s)| s).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn snippets_are_complete_and_searchable() {
        let all = super::all();
        assert!(all.len() >= 18);
        assert!(all.iter().all(|s| ["cpp", "python", "openscad"].contains(&s.lang.as_str()) && !s.title.is_empty() && s.code.lines().count() >= 3));
        let mut ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "duplicate snippet ids");
        assert_eq!(super::search(&all, "deep sleep", None)[0].id, "esp32-deep-sleep");
        assert!(super::search(&all, "wifi", Some("python")).iter().all(|s| s.lang == "python"));
        assert!(all.iter().find(|s| s.id == "mqtt-publish").unwrap().needs.contains("PubSubClient"));
    }
}
