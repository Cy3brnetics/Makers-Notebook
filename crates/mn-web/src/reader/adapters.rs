//! Site adapters: small, hard-coded knowledge of where the content is on
//! sites people read a lot, tried before the generic scoring.
//!
//! - Table-driven ([`Rule`]): hosts (or "any host" for docs generators matched
//!   by their markup), content-root selectors, and selectors to drop.
//! - Custom ([`StackExchange`], [`Forum`], [`Wikipedia`]): build the blocks
//!   themselves (question + answers with scores, posts with author/date,
//!   references reduced to a count).
//!
//! [`raw_source`] maps a GitHub page to its raw file (README, blob), which the
//! fetcher tries first over the same route.

use url::Url;

use super::dom::{Dom, NodeId, Selector};
use super::render::{Block, Renderer};

pub trait SiteAdapter: Sync {
    fn name(&self) -> &'static str;
    /// Does this adapter apply to this page?
    fn applies(&self, url: &Url, dom: &Dom) -> bool;
    /// Selectors for nodes to drop inside the content.
    fn drop(&self) -> &[&'static str] {
        &[]
    }
    /// The content roots, when the adapter knows them.
    fn roots(&self, _dom: &Dom) -> Option<Vec<NodeId>> {
        None
    }
    /// Build the blocks directly (renderer already set up with the drops).
    fn extract(&self, _dom: &Dom, _r: &mut Renderer) -> Option<Vec<Block>> {
        None
    }
}

fn host_matches(url: &Url, hosts: &[&str]) -> bool {
    let h = url.host_str().unwrap_or("").to_ascii_lowercase();
    hosts.iter().any(|s| h == *s || h.ends_with(&format!(".{s}")))
}

/// The outermost matches of the first selector that finds content.
fn first_roots(dom: &Dom, sels: &[&str], min_text: usize) -> Option<Vec<NodeId>> {
    for s in sels {
        let sel = Selector::parse(s);
        let all = dom.select(&sel);
        let top: Vec<NodeId> = all.iter().copied().filter(|&n| !all.iter().any(|&o| o != n && dom.is_ancestor(o, n))).collect();
        let text: usize = top.iter().map(|&n| dom.text_content(n).split_whitespace().count()).sum();
        if !top.is_empty() && text * 5 >= min_text {
            return Some(top);
        }
    }
    None
}

pub struct Rule {
    pub name: &'static str,
    /// Host suffixes; empty means any host (matched by `roots` alone).
    pub hosts: &'static [&'static str],
    pub roots: &'static [&'static str],
    pub drop: &'static [&'static str],
}

impl SiteAdapter for Rule {
    fn name(&self) -> &'static str {
        self.name
    }
    fn applies(&self, url: &Url, dom: &Dom) -> bool {
        if !self.hosts.is_empty() && !host_matches(url, self.hosts) {
            return false;
        }
        self.roots(dom).is_some()
    }
    fn drop(&self) -> &[&'static str] {
        self.drop
    }
    fn roots(&self, dom: &Dom) -> Option<Vec<NodeId>> {
        first_roots(dom, self.roots, 200)
    }
}

const DOCS_DROP: &[&str] = &[
    "a.headerlink", ".headerlink", ".md-source-file", ".theme-edit-this-page", ".pagination-nav", ".theme-doc-footer", ".theme-doc-toc-mobile", ".theme-doc-breadcrumbs", ".breadcrumbs", ".rst-footer-buttons", ".md-footer", ".copybutton", ".md-clipboard", ".edit-link", ".prev-next", ".td-page-meta", ".articleComments", ".wy-breadcrumbs", ".hash-link", ".anchor-link", ".clipboard", "div.related",
];

pub static GITHUB: Rule = Rule {
    name: "github",
    hosts: &["github.com"],
    roots: &["article.markdown-body", "div.markdown-body", ".js-comment-body", ".comment-body"],
    drop: &["a.anchor", ".octicon", "clipboard-copy", ".zeroclipboard-container"],
};

pub static SPHINX: Rule = Rule { name: "sphinx", hosts: &[], roots: &["[itemprop=articleBody]", "div.document [role=main]", "div.body[role=main]", "div.rst-content .document"], drop: DOCS_DROP };
pub static MKDOCS: Rule = Rule { name: "mkdocs", hosts: &[], roots: &["article.md-content__inner", "div.md-content article", "div.md-content", "div[role=main].col-md-9"], drop: DOCS_DROP };
pub static DOCUSAURUS: Rule = Rule { name: "docusaurus", hosts: &[], roots: &[".theme-doc-markdown", "article .markdown"], drop: DOCS_DROP };
pub static OTHER_DOCS: Rule = Rule {
    name: "docs",
    hosts: &[],
    roots: &[".vp-doc", ".td-content", ".content__default", ".markdown-section", "div.devsite-article-body", "#main-content .docblock", ".rustdoc #main-content", ".docs-content", ".documentation-content", ".doc-content"],
    drop: DOCS_DROP,
};

// ------------------------------------------------------------------ Wikipedia

pub struct Wikipedia;

const WIKI_DROP: &[&str] = &[
    ".mw-editsection", "sup.reference", ".reference", ".navbox", ".vertical-navbox", ".sidebar", ".hatnote", ".metadata", ".ambox", ".mw-empty-elt", "#toc", ".toc", ".infobox", ".noprint", ".mw-jump-link", ".shortdescription", ".catlinks", ".portalbox", ".sistersitebox", ".side-box", ".navigation-not-searchable", ".mw-cite-backlink", "ol.references", ".reflist", ".refbegin", ".mw-references-wrap", ".authority-control", ".mbox-small", ".ombox", ".tmbox", ".mw-indicators", ".plainlinks.hlist",
];

impl SiteAdapter for Wikipedia {
    fn name(&self) -> &'static str {
        "wikipedia"
    }
    fn applies(&self, url: &Url, dom: &Dom) -> bool {
        (host_matches(url, &["wikipedia.org", "wikibooks.org", "wikiversity.org", "wikivoyage.org", "wiktionary.org", "mediawiki.org", "wikimedia.org"]) || dom.select_first_in(0, &Selector::parse("div.mw-parser-output")).is_some()) && self.roots(dom).is_some()
    }
    fn drop(&self) -> &[&'static str] {
        WIKI_DROP
    }
    fn roots(&self, dom: &Dom) -> Option<Vec<NodeId>> {
        // The largest .mw-parser-output (there can be small ones in banners).
        let all = dom.select(&Selector::parse("div.mw-parser-output"));
        all.into_iter().max_by_key(|&n| dom.text_content(n).len()).map(|n| vec![n])
    }
    fn extract(&self, dom: &Dom, r: &mut Renderer) -> Option<Vec<Block>> {
        let roots = self.roots(dom)?;
        let refs = dom.select(&Selector::parse("ol.references li")).len();
        let mut blocks = r.render(&roots);
        // A references section left empty by the drops: say how many there were.
        if refs > 0 {
            let names = ["references", "notes", "citations", "footnotes", "sources", "notes and references"];
            let mut i = 0;
            let mut said = false;
            while i < blocks.len() {
                if let Block::Heading { text, .. } = &blocks[i] {
                    let empty = matches!(blocks.get(i + 1), None | Some(Block::Heading { .. }));
                    if empty && names.contains(&text.to_lowercase().as_str()) {
                        let note = if said { "(omitted)".to_string() } else { format!("({refs} references omitted)") };
                        said = true;
                        blocks.insert(i + 1, Block::Para(note));
                    }
                }
                i += 1;
            }
        }
        Some(blocks)
    }
}

// ------------------------------------------------------------------ StackExchange

pub struct StackExchange;

const SE_HOSTS: &[&str] = &["stackoverflow.com", "stackexchange.com", "superuser.com", "serverfault.com", "askubuntu.com", "mathoverflow.net", "stackapps.com"];

fn first_text(dom: &Dom, root: NodeId, sels: &[&str]) -> Option<String> {
    for s in sels {
        if let Some(n) = dom.select_first_in(root, &Selector::parse(s)) {
            let t = dom.text_content(n).split_whitespace().collect::<Vec<_>>().join(" ");
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

fn vote_count(dom: &Dom, post: NodeId) -> i64 {
    for s in [".js-vote-count", "[itemprop=upvoteCount]", ".vote-count-post"] {
        if let Some(n) = dom.select_first_in(post, &Selector::parse(s)) {
            if let Some(v) = dom.attr(n, "data-value").or_else(|| dom.attr(n, "content")).and_then(|v| v.trim().parse().ok()) {
                return v;
            }
            if let Ok(v) = dom.text_content(n).trim().parse() {
                return v;
            }
        }
    }
    0
}

fn post_author(dom: &Dom, post: NodeId) -> Option<String> {
    let owner = dom.select_in(post, &Selector::parse(".post-signature.owner .user-details a"));
    if let Some(&n) = owner.first() {
        return Some(dom.text_content(n).trim().to_string());
    }
    let all = dom.select_in(post, &Selector::parse(".user-details [itemprop=name]"));
    let all = if all.is_empty() { dom.select_in(post, &Selector::parse(".user-details a")) } else { all };
    all.last().map(|&n| dom.text_content(n).trim().to_string()).filter(|s| !s.is_empty())
}

impl SiteAdapter for StackExchange {
    fn name(&self) -> &'static str {
        "stackexchange"
    }
    fn applies(&self, url: &Url, dom: &Dom) -> bool {
        host_matches(url, SE_HOSTS) && dom.select_first_in(0, &Selector::parse("#question")).is_some()
    }
    fn extract(&self, dom: &Dom, r: &mut Renderer) -> Option<Vec<Block>> {
        let q = dom.select_first_in(0, &Selector::parse("#question"))?;
        let body_sels = [".js-post-body", ".s-prose", ".post-text"];
        let body_of = |post: NodeId| body_sels.iter().find_map(|s| dom.select_first_in(post, &Selector::parse(s)));
        let mut out = Vec::new();
        if let Some(t) = first_text(dom, 0, &["#question-header h1", "h1[itemprop=name]", "h1"]) {
            out.push(Block::Heading { level: 1, text: t });
        }
        let qs = vote_count(dom, q);
        let mut head = format!("Question (score {qs})");
        if let Some(a) = post_author(dom, q) {
            head.push_str(&format!(" by {a}"));
        }
        out.push(Block::Heading { level: 2, text: head });
        if let Some(b) = body_of(q) {
            out.extend(r.render(&[b]));
        }
        let mut answers: Vec<(bool, i64, NodeId)> = dom
            .select(&Selector::parse(".answer"))
            .into_iter()
            .filter(|&a| !dom.ancestors(a).any(|x| dom.has_class(x, "answer")))
            .map(|a| (dom.has_class(a, "accepted-answer") || dom.attr(a, "itemprop") == Some("acceptedAnswer"), vote_count(dom, a), a))
            .collect();
        let total = answers.len();
        // Accepted first, then by score; stable, so equal scores keep page order.
        answers.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)));
        for (accepted, score, a) in answers.into_iter().take(4) {
            let mut head = format!("Answer{} (score {score})", if accepted { ", accepted" } else { "" });
            if let Some(au) = post_author(dom, a) {
                head.push_str(&format!(" by {au}"));
            }
            out.push(Block::Heading { level: 2, text: head });
            if let Some(b) = body_of(a) {
                out.extend(r.render(&[b]));
            }
        }
        if total > 4 {
            out.push(Block::Para(format!("({} more answers not shown)", total - 4)));
        }
        Some(out)
    }
}

// ------------------------------------------------------------------ forums

pub struct Forum;

/// (post, author, date, body) selectors for one forum engine.
type ForumSelectors = (&'static str, &'static [&'static str], &'static [&'static str], &'static [&'static str]);

const FORUMS: &[ForumSelectors] = &[
    // Discourse (its no-JS "crawler" view)
    ("div.crawler-post", &[".creator [itemprop=name]", ".creator a"], &["time.post-time", "[itemprop=datePublished]"], &["div.post[itemprop=text]", ".post"]),
    // XenForo
    ("article.message", &[".message-name", ".username"], &["time"], &[".bbWrapper", ".message-body"]),
    // phpBB
    ("div.post", &[".author .username", ".author strong", ".username"], &[".author time", "time"], &["div.content"]),
    // vBulletin 5
    ("li.b-post", &[".author a", ".b-post__author"], &["time"], &[".js-post__content-text", ".b-post__content"]),
    // Simple Machines
    ("div.post_wrapper", &[".poster h4", ".poster a"], &[".smalltext", "time"], &[".inner", ".post"]),
];

impl SiteAdapter for Forum {
    fn name(&self) -> &'static str {
        "forum"
    }
    fn applies(&self, _url: &Url, dom: &Dom) -> bool {
        FORUMS.iter().any(|(p, _, _, b)| {
            let posts = dom.select(&Selector::parse(p));
            posts.len() >= 2 && posts.iter().filter(|&&n| b.iter().any(|s| dom.select_first_in(n, &Selector::parse(s)).is_some())).count() >= 2
        })
    }
    fn extract(&self, dom: &Dom, r: &mut Renderer) -> Option<Vec<Block>> {
        let (p, au, da, bo) = FORUMS.iter().find(|(p, _, _, _)| dom.select(&Selector::parse(p)).len() >= 2)?;
        let mut out = Vec::new();
        if let Some(t) = first_text(dom, 0, &["#topic-title h1", "h1"]) {
            out.push(Block::Heading { level: 1, text: t });
        }
        let posts = dom.select(&Selector::parse(p));
        let n = posts.len();
        for post in posts.into_iter().take(40) {
            let Some(body) = bo.iter().find_map(|s| dom.select_first_in(post, &Selector::parse(s))) else { continue };
            let author = first_text(dom, post, au).unwrap_or_else(|| "?".into());
            let date = da
                .iter()
                .find_map(|s| dom.select_first_in(post, &Selector::parse(s)))
                .map(|t| dom.attr(t, "datetime").or_else(|| dom.attr(t, "content")).map(|d| d.chars().take(10).collect()).unwrap_or_else(|| dom.text_content(t).split_whitespace().collect::<Vec<_>>().join(" ")))
                .unwrap_or_default();
            let head = if date.is_empty() { author } else { format!("{author} · {date}") };
            out.push(Block::Heading { level: 3, text: head });
            out.extend(r.render(&[body]));
        }
        if n > 40 {
            out.push(Block::Para(format!("({} more posts not shown)", n - 40)));
        }
        Some(out)
    }
}

/// Every adapter, most specific first.
pub fn all() -> [&'static dyn SiteAdapter; 8] {
    [&StackExchange, &Wikipedia, &GITHUB, &Forum, &DOCUSAURUS, &MKDOCS, &SPHINX, &OTHER_DOCS]
}

pub fn pick(url: &Url, dom: &Dom) -> Option<&'static dyn SiteAdapter> {
    all().into_iter().find(|a| a.applies(url, dom))
}

/// The raw file behind a GitHub page: a repo's README or a file in a blob view.
/// The fetcher tries it first and falls back to the page.
pub fn raw_source(url: &Url) -> Option<Url> {
    if url.host_str()? != "github.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        [owner, repo] if !matches!(*owner, "orgs" | "settings" | "topics" | "search" | "marketplace" | "explore" | "features" | "sponsors" | "login" | "about" | "pricing") => Url::parse(&format!("https://raw.githubusercontent.com/{owner}/{repo}/HEAD/README.md")).ok(),
        [owner, repo, "blob", rest @ ..] if !rest.is_empty() => Url::parse(&format!("https://raw.githubusercontent.com/{owner}/{repo}/{}", rest.join("/"))).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_urls() {
        let u = |s: &str| raw_source(&Url::parse(s).unwrap()).map(|u| u.to_string());
        assert_eq!(u("https://github.com/espressif/arduino-esp32").as_deref(), Some("https://raw.githubusercontent.com/espressif/arduino-esp32/HEAD/README.md"));
        assert_eq!(u("https://github.com/a/b/blob/main/src/x.rs").as_deref(), Some("https://raw.githubusercontent.com/a/b/main/src/x.rs"));
        assert_eq!(u("https://github.com/a/b/issues/3"), None);
        assert_eq!(u("https://github.com/topics/esp32"), None);
        assert_eq!(u("https://gitlab.com/a/b"), None);
    }
}
