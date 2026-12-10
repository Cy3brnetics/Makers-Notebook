use super::*;

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn read(html: &str, mode: ReadMode) -> ReadResult {
    read_page(html, "text/html", &url("https://example.com/a/b"), &ReadOptions { mode, max_chars: Some(100_000), ..Default::default() })
}

#[test]
fn reads_a_page() {
    let html = r#"<!doctype html><html><head><title>Test &amp; page</title><style>p{}</style><script>alert(1)</script></head>
<body><nav><a href="/menu">Menu</a></nav><main><h1>Hello&nbsp;world</h1>
<p>Some <b>bold</b> text with a <a href="/docs?x=1&amp;y=2">link</a> and   spaces.</p>
<ul><li>one</li><li>two <a href="magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10">magnet</a></li></ul>
<pre>  code
    indented</pre><img src="x.png" alt="wiring diagram"><form><input name=q></form>
<!-- hidden --><p>caf&#233; &#x2713;</p></main><footer>foot</footer></body></html>"#;
    let p = read(html, ReadMode::Min);
    assert_eq!(p.title, "Test & page");
    assert!(p.text.starts_with("# Hello world"), "{}", p.text);
    assert!(p.text.contains("Some bold text with a link[1] and spaces."), "{}", p.text);
    assert!(p.text.contains("- one\n- two magnet[2]"), "{}", p.text);
    assert!(p.text.contains("```\n  code\n    indented\n```"), "{}", p.text);
    assert!(p.text.contains("[img: wiring diagram]"), "{}", p.text);
    assert!(p.text.contains("café ✓"));
    assert!(!p.text.contains("alert") && !p.text.contains("Menu") && !p.text.contains("foot") && !p.text.contains("hidden"));
    assert_eq!(p.links[0].url, "https://example.com/docs?x=1&y=2");
    assert!(p.links[1].url.starts_with("magnet:?xt=urn:btih:08ada5"));
    let full = read(html, ReadMode::Full);
    assert!(full.text.contains("Menu") && full.text.contains("foot"), "{}", full.text);
}

fn min(html: &str) -> String {
    read(html, ReadMode::Min).text
}

#[test]
fn hidden_content_is_dropped() {
    let html = r#"<body><main><article>
<p>Visible paragraph that is long enough to be the article body, with commas, and more words.</p>
<p hidden>hidden attr</p><div aria-hidden="true">aria hidden</div>
<p style="display:none">display none</p><p style="visibility: hidden">visibility hidden</p><p style="font-size:0">font size zero</p>
<template><p>template text</p></template><span class="sr-only">screen reader only</span><div class="visually-hidden">visually hidden</div>
<p>Icon link: <a href="/gh"><svg></svg><span class="sr-only">GitHub</span></a> and <a href="/x" aria-label="Mastodon"><i class="icon"></i></a>.</p>
<dialog><p>closed dialog</p></dialog><noscript>Please enable JavaScript</noscript>
</article></main></body>"#;
    let t = min(html);
    assert!(t.contains("Visible paragraph"));
    for h in ["hidden attr", "aria hidden", "display none", "visibility hidden", "font size zero", "template text", "screen reader only", "visually hidden", "closed dialog", "enable JavaScript"] {
        assert!(!t.contains(h), "{h} leaked: {t}");
    }
    // sr-only text names an icon link, and only there.
    assert!(t.contains("Icon link: GitHub[1] and Mastodon[2]."), "{t}");
}

#[test]
fn noscript_content_is_read() {
    let body = "This page has a real fallback for readers without scripts, with enough text to count as content. ".repeat(3);
    let html = format!("<body><div id=app></div><noscript><article><h1>Fallback</h1><p>{body}</p></article></noscript></body>");
    assert!(min(&html).contains("real fallback"));
}

#[test]
fn boilerplate_is_removed() {
    let html = r#"<body>
<header class="site-header"><a href="/">Logo</a><nav><a href="/a">Home</a><a href="/b">Blog</a></nav></header>
<div class="cookie-consent">We use cookies to improve your experience. <button>Accept</button></div>
<div class="breadcrumbs"><a href="/">Home</a> › <a href="/docs">Docs</a></div>
<article class="post">
<h1>Driving a stepper</h1>
<p>Stepper motors move in discrete steps, which makes them good for positioning, printers, and CNC machines.</p>
<p>The A4988 driver takes a step and a direction pin, and limits the coil current with a small trimmer.</p>
<div class="share-bar"><a href="https://twitter.com/share">Tweet</a> <a href="https://facebook.com/share">Share</a></div>
<h2>Related posts</h2><ul><li><a href="/p1">Servo basics</a></li><li><a href="/p2">DC motors</a></li></ul>
</article>
<aside class="sidebar"><h3>Popular</h3><a href="/x">Something else</a></aside>
<div class="newsletter"><p>Subscribe to our newsletter: enter your email</p></div>
<footer><p>© 2026 Example</p></footer></body>"#;
    let t = min(html);
    assert!(t.starts_with("# Driving a stepper"), "{t}");
    assert!(t.contains("A4988 driver"));
    for junk in ["Logo", "Blog", "cookies", "Docs", "Tweet", "Related posts", "Servo basics", "Popular", "newsletter", "© 2026"] {
        assert!(!t.contains(junk), "{junk} leaked: {t}");
    }
}

#[test]
fn tables_are_compacted() {
    let html = r#"<body><main><p>Pin table for the board, with notes, and more, to make this the content block.</p><table>
<thead><tr><th rowspan="2">Pin</th><th colspan="2">Function</th><th>Empty</th></tr><tr><th>Main</th><th>Alt</th><th></th></tr></thead>
<tbody><tr><td>GPIO0</td><td>Boot</td><td>ADC2_1</td><td></td></tr><tr><td rowspan="2">GPIO2</td><td colspan="2">LED</td><td></td></tr><tr><td>Touch</td><td>ADC2_2</td><td></td></tr>
<tr><td>a|b</td><td></td><td></td><td></td></tr></tbody></table>
<table><tr><th>Voltage</th><td>3.3 V</td></tr><tr><th>Flash</th><td>4 MB</td></tr></table></main></body>"#;
    let t = min(html);
    // Header rows merged, empty column dropped, spans filled, pipes escaped.
    assert!(t.contains("| Pin | Function / Main | Function / Alt |\n|-|-|-|\n| GPIO0 | Boot | ADC2_1 |\n| GPIO2 | LED | LED |\n| GPIO2 | Touch | ADC2_2 |\n| a\\|b |  |  |"), "{t}");
    assert!(!t.contains("Empty"));
    // A two-column sheet becomes key: value lines.
    assert!(t.contains("- Voltage: 3.3 V\n- Flash: 4 MB"), "{t}");
}

#[test]
fn code_blocks_keep_language_and_shape() {
    let html = r#"<body><main><p>Some text before the code, long enough to matter, with commas, here.</p>
<div class="highlight highlight-source-rust"><pre>fn main() {
    println!("hi &lt;3");
}</pre></div>
<pre><code class="language-python">for i in range(3):
    print(i)</code></pre>
<div class="highlight-c notranslate"><div class="highlight"><pre><span></span><span class="kt">int</span> x = 1;</pre></div></div>
<table class="highlighttable"><tr><td class="linenos"><pre>1
2</pre></td><td class="code"><pre>a = 1
b = 2</pre></td></tr></table>
<p>Inline <code>gpio_set_level()</code> call.</p></main></body>"#;
    let t = min(html);
    assert!(t.contains("```rust\nfn main() {\n    println!(\"hi <3\");\n}\n```"), "{t}");
    assert!(t.contains("```python\nfor i in range(3):\n    print(i)\n```"), "{t}");
    assert!(t.contains("```c\nint x = 1;\n```"), "{t}");
    assert!(t.contains("```\na = 1\nb = 2\n```") && !t.contains("1\n2"), "{t}");
    assert!(t.contains("Inline `gpio_set_level()` call."));
}

#[test]
fn text_is_normalised_and_links_numbered() {
    let html = "<body><main><p>Co\u{AD}operative \u{201C}quotes\u{201D} and \u{2018}single\u{2019}\u{200B} with&nbsp;nbsp, a <a href='https://x.example/a'>link</a>, the <a href='https://x.example/a#part'>same link</a>, an <a href='#top'>anchor</a>, a <a href='javascript:void(0)'>script</a> and <a href='mailto:a@b.c'>mail</a>.</p><p><img src='a.png' alt='IMG_2041.png'><img src='b.png' alt='Wiring of the relay board'><img src='p.gif' width='1' height='1' alt='tracking pixel'></p></main></body>";
    let t = min(html);
    assert!(t.contains("Cooperative \"quotes\" and 'single' with nbsp, a link[1], the same link[1], an anchor, a script and mail."), "{t}");
    assert!(t.contains("[img: Wiring of the relay board]") && !t.contains("IMG_2041") && !t.contains("pixel"), "{t}");
    let r = read(html, ReadMode::Min);
    assert_eq!(r.links.len(), 1);
    assert!(r.text_with_links().ends_with("Links:\n[1] https://x.example/a"));
}

#[test]
fn json_ld_and_meta_in_data_mode() {
    let html = r#"<html><head><title>Widget</title>
<meta property="og:description" content="A small widget">
<meta property="article:published_time" content="2025-01-02">
<meta name="author" content="A. Maker">
<script type="application/ld+json">{"@context":"https://schema.org","@graph":[
 {"@type":"WebSite","name":"Shop","potentialAction":{"@type":"SearchAction"}},
 {"@type":"Product","name":"Widget","sku":"W-1","brand":{"@type":"Brand","name":"Acme"},"image":"https://x/y.png",
  "offers":{"@type":"Offer","price":"9.99","priceCurrency":"EUR","availability":"https://schema.org/InStock"}},
 {"@type":"FAQPage","mainEntity":[{"@type":"Question","name":"Is it 5 V tolerant?","acceptedAnswer":{"@type":"Answer","text":"<p>No, 3.3 V only.</p>"}}]},
 {"@type":"BreadcrumbList","itemListElement":[{"@type":"ListItem","position":1,"name":"Parts"},{"@type":"ListItem","position":2,"name":"Widgets"}]}
]}</script></head>
<body><main><p>Body text of the product page with enough words, commas, and so on to be content.</p>
<p>Voltage: 3.3 V</p><ul><li>Current: 20 mA</li><li>This is a sentence: not a fact because it is long and has words that go on and on and on and on and on and on and on and on and on and on.</li></ul>
<dl><dt>Package</dt><dd>QFN-32</dd></dl></main></body></html>"#;
    let d = read(html, ReadMode::Data).text;
    for want in ["- description: A small widget", "- published: 2025-01-02", "- author: A. Maker", "## Product", "- name: Widget", "- sku: W-1", "- brand: Acme", "- offers.price: 9.99", "- offers.priceCurrency: EUR", "- offers.availability: InStock", "## FAQPage", "- Q: Is it 5 V tolerant?: No, 3.3 V only.", "- path: Parts > Widgets", "- Voltage: 3.3 V", "- Current: 20 mA", "- Package: QFN-32"] {
        assert!(d.contains(want), "missing {want}: {d}");
    }
    assert!(!d.contains("WebSite") && !d.contains("y.png") && !d.contains("SearchAction") && !d.contains("This is a sentence"), "{d}");
}

#[test]
fn passthrough_kinds() {
    let u = url("https://raw.githubusercontent.com/o/r/HEAD/README.md");
    let md = "# Title\n\n[![CI](https://github.com/o/r/actions/workflows/ci.yml/badge.svg)](https://github.com/o/r/actions)\n\nSome **bold** text with a [link](docs/x.md) and ![diagram](d.png \"t\").\n\n## Install\n\n```sh\ncargo install x\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- one\n  - nested\n\n<p align=\"center\"><img src=\"logo.png\" alt=\"Project logo banner\"></p>\n\n[ref]: https://example.com/ref\nSee [the ref][ref].\n";
    let r = read_page(md, "text/plain; charset=utf-8", &u, &ReadOptions::default());
    assert_eq!(r.kind, Kind::Markdown);
    assert_eq!(r.title, "Title");
    assert!(r.text.contains("Some bold text with a link[1] and [img: diagram]."), "{}", r.text);
    assert!(!r.text.contains("CI"), "{}", r.text);
    assert!(r.text.contains("```sh\ncargo install x\n```") && r.text.contains("| a | b |\n|-|-|\n| 1 | 2 |") && r.text.contains("- one\n  - nested"), "{}", r.text);
    assert!(r.text.contains("[img: Project logo banner]") && r.text.contains("See the ref[2]."), "{}", r.text);
    assert_eq!(r.links[0].url, "https://raw.githubusercontent.com/o/r/HEAD/docs/x.md");
    let o = read_page(md, "text/markdown", &u, &ReadOptions { mode: ReadMode::Outline, ..Default::default() });
    assert_eq!(o.sections.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Title", "Install"]);

    let j = read_page(r#"{"a":1,"b":null,"c":"","d":[],"e":{"f":null,"g":[1,2]},"name":"x"}"#, "application/json", &url("https://api.example/x"), &ReadOptions::default());
    assert_eq!(j.kind, Kind::Json);
    assert_eq!(j.text, r#"{"a":1,"e":{"g":[1,2]},"name":"x"}"#);
    let jd = read_page(r#"{"a":1,"e":{"g":[1,2]}}"#, "application/json", &url("https://api.example/x"), &ReadOptions { mode: ReadMode::Data, ..Default::default() });
    assert_eq!(jd.text, "a: 1\ne.g: 1, 2");

    let csv = "name,pins,price\n\"ESP32, WROOM\",38,4.5\nRP2040,30,1\n".to_string() + &"x,1,1\n".repeat(80);
    let c = read_page(&csv, "text/csv", &url("https://data.example/parts.csv"), &ReadOptions::default());
    assert_eq!(c.kind, Kind::Csv);
    assert!(c.text.starts_with("| name | pins | price |\n|-|-|-|\n| ESP32, WROOM | 38 | 4.5 |"), "{}", c.text);
    assert!(c.text.contains("82 rows × 3 columns; first 50 shown"), "{}", c.text);
    let cq = read_page(&csv, "text/csv", &url("https://data.example/parts.csv"), &ReadOptions { mode: ReadMode::Query, query: Some("rp2040".into()), ..Default::default() });
    assert!(cq.text.contains("| RP2040 | 30 | 1 |") && !cq.text.contains("| x |"), "{}", cq.text);

    let feed = r#"<?xml version="1.0"?><rss><channel><title>Blog</title><item><title>Post &amp; one</title><link>https://b.example/1</link><pubDate>Mon, 01 Jan 2024</pubDate><description><![CDATA[<p>Hello <b>world</b></p>]]></description></item></channel></rss>"#;
    let f = read_page(feed, "application/rss+xml", &url("https://b.example/feed"), &ReadOptions::default());
    assert_eq!(f.kind, Kind::Feed);
    assert_eq!(f.title, "Blog");
    assert!(f.text.contains("## Post & one[1]\n\nMon, 01 Jan 2024. Hello world"), "{}", f.text);
}

#[test]
fn plain_text_passthrough() {
    let r = read_page("First para\nwraps here.\n\n    indented code\n    more\n\nLast.", "text/plain", &url("https://x.example/notes.txt"), &ReadOptions::default());
    assert_eq!(r.kind, Kind::Text);
    assert_eq!(r.text, "First para wraps here.\n\n```\n    indented code\n    more\n```\n\nLast.");
}

#[test]
fn modes_parse() {
    assert_eq!(ReadMode::parse("Reader"), Some(ReadMode::Min));
    assert_eq!(ReadMode::parse("outline"), Some(ReadMode::Outline));
    assert_eq!(ReadMode::parse("nope"), None);
    assert_eq!(paginate("a\n\nb\n\nc", 4), vec!["a\n\nb", "c"]);
    assert_eq!(paginate(&"x".repeat(10), 4), vec!["xxxx", "xxxx", "xx"]);
    assert_eq!(reduction(1000, 30), "97%");
    assert_eq!(reduction(1000, 990), "1.0%");
}

#[test]
fn malformed_html_does_not_panic() {
    for html in ["<", "<a href", "<table><td><td><tr><th>", "&#xFFFFFFFF; &bogus; &#0;", "<p><b><i></b></i></p><div></span>", "<pre><code class=", "<svg><foreignObject><p>x", "<math><mi>x</mi>", "</body></html><p>after", "\u{0}\u{FFFD}<a>\u{0}</a>", "<ul><li><ul><li><ul><li>deep</ul>"] {
        for mode in [ReadMode::Min, ReadMode::Outline, ReadMode::Data, ReadMode::Query, ReadMode::Links, ReadMode::Full] {
            let r = read_page(html, "text/html", &url("https://x.example/"), &ReadOptions { mode, query: Some("x".into()), ..Default::default() });
            let _ = r.text_with_links();
        }
    }
}
