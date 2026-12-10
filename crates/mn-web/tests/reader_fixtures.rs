//! The reader on real pages (trimmed copies, fetched once; see tests/fixtures).
//! Offline: nothing here touches the network.

use mn_web::reader::{read_page, Document, ReadMode, ReadOptions, ReadResult};
use url::Url;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

struct Page {
    html: String,
    url: Url,
}

const PAGES: &[(&str, &str)] = &[
    ("wikipedia_esp32.html", "https://en.wikipedia.org/wiki/ESP32"),
    ("github_repo.html", "https://github.com/espressif/arduino-esp32"),
    ("espressif_gpio.html", "https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/peripherals/gpio.html"),
    ("adafruit_product.html", "https://www.adafruit.com/product/5323"),
    ("discourse_topic.html", "https://forum.arduino.cc/t/5v-power-supply-for-8-channel-relay-module/1468053"),
    ("stackexchange_question.html", "https://arduino.stackexchange.com/questions/91234/why-does-analogread-return-4095"),
];

fn page(name: &str) -> Page {
    let url = PAGES.iter().find(|(n, _)| *n == name).map(|(_, u)| Url::parse(u).unwrap()).unwrap();
    Page { html: fixture(name), url }
}

fn read(p: &Page, mode: ReadMode) -> ReadResult {
    read_page(&p.html, "text/html; charset=utf-8", &p.url, &ReadOptions { mode, max_chars: Some(1_000_000), ..Default::default() })
}

fn read_with(p: &Page, opts: ReadOptions) -> ReadResult {
    read_page(&p.html, "text/html", &p.url, &opts)
}

fn has(r: &ReadResult, s: &str) {
    assert!(r.text.contains(s), "missing {s:?} in {} ({:?}):\n{}", r.url, r.mode, r.text);
}

fn lacks(r: &ReadResult, s: &str) {
    assert!(!r.text.contains(s), "unexpected {s:?} in {} ({:?}):\n{}", r.url, r.mode, r.text);
}

#[test]
fn wikipedia_main_content_and_adapter() {
    let p = page("wikipedia_esp32.html");
    let r = read(&p, ReadMode::Min);
    assert_eq!(r.adapter, Some("wikipedia"));
    has(&r, "ESP32 is a family of low-cost, energy-efficient microcontrollers[");
    has(&r, "manufactured by TSMC");
    has(&r, "## Programming");
    has(&r, "Table: ESP32 family");
    has(&r, "| Feature | ESP32");
    has(&r, "references omitted)");
    // Navigation, edit links, the infobox, the footer.
    for junk in ["Main menu", "[edit]", "Jump to content", "Privacy policy", "This page was last edited", "Contents (Top)", "Create account"] {
        lacks(&r, junk);
    }
    // Citation markers do not collide with link numbers.
    assert!(!r.text.contains("[a]") && !r.text.contains("^["));
    // The infobox moves to data mode.
    let d = read(&p, ReadMode::Data);
    has(&d, "## Article");
    has(&d, "datePublished: 2016-09-03");
}

#[test]
fn github_readme() {
    let p = page("github_repo.html");
    let r = read(&p, ReadMode::Min);
    assert_eq!(r.adapter, Some("github"));
    assert!(r.text.starts_with("# Arduino core for the ESP32 family of SoCs"), "{}", r.text);
    has(&r, "| SoC | Stable | Development | Datasheet |");
    has(&r, "| ESP32-C3 | Yes | Yes | ESP32-C3[");
    has(&r, "We welcome contributions to the Arduino ESP32 project!");
    // Badges, the anchor-only table of contents, the file list, the sidebar and header.
    for junk in ["Build Status", "Release Version", "- Development Status\n- Development Planning", "Skip to content", "Sign up", ".shellcheckrc", "Footer navigation", "Permalink:"] {
        lacks(&r, junk);
    }
}

#[test]
fn sphinx_docs_keep_code_and_tables() {
    let p = page("espressif_gpio.html");
    let r = read(&p, ReadMode::Min);
    assert_eq!(r.adapter, Some("sphinx"));
    has(&r, "The ESP32 chip features 34 physical GPIO pins");
    has(&r, "| GPIO | Analog Function | RTC GPIO | Comments |\n|-|-|-|-|\n| GPIO0 | ADC2_CH1 | RTC_GPIO11 |  |");
    has(&r, "| GPIO39 | ADC1_CH3 | RTC_GPIO3 | GPI |");
    has(&r, "```\ngpio_dump_io_configuration(stdout, (1ULL << 4) | (1ULL << 18) | (1ULL << 26));\n```");
    has(&r, "`esp_err_t gpio_config(const gpio_config_t *pGPIOConfig)`");
    // Sidebar, breadcrumbs, the "was this helpful" box, footer, header links.
    for junk in ["Get Started", "Was this page helpful", "Copyright 2016", "Built with Sphinx", "Edit on GitHub", "»"] {
        lacks(&r, junk);
    }
    lacks(&r, "¶");
}

#[test]
fn product_page_data_mode() {
    let p = page("adafruit_product.html");
    let d = read(&p, ReadMode::Data);
    has(&d, "## Product");
    has(&d, "- name: Adafruit ESP32-S3 Feather with STEMMA QT / Qwiic");
    has(&d, "- offers.price: 17.5");
    has(&d, "- offers.priceCurrency: USD");
    has(&d, "- sku: 5323");
    has(&d, "- price: 17.50 USD");
    has(&d, "- availability: Out of stock");
    has(&d, "| Qty | Discount |\n|-|-|\n| 1-9 | $17.50 |");
    // One copy of a table repeated on the page, no HTML entities, no link markers.
    assert_eq!(d.text.matches("| Qty | Discount |").count(), 1, "{}", d.text);
    lacks(&d, "&#39;");
    assert!(d.links.is_empty(), "{:?}", d.links);
    let m = read(&p, ReadMode::Min);
    has(&m, "ESP32-S3 Dual Core 240MHz Tensilica processor");
    has(&m, "## Technical Details");
    for junk in ["Shop Categories", "view all", "Pimoroni", "Add to Cart", "Sign In"] {
        lacks(&m, junk);
    }
}

#[test]
fn forum_posts_with_author_and_date() {
    let p = page("discourse_topic.html");
    let r = read(&p, ReadMode::Min);
    assert_eq!(r.adapter, Some("forum"));
    assert!(r.text.starts_with("# 5V Power Supply for 8-Channel Relay Module\n\n### member1 · 2026-11-17"), "{}", r.text);
    has(&r, "### member2 · 2026-11-17");
    has(&r, "> Would switching to a dedicated 5V power supply be the best solution?");
    has(&r, "Remove the JD-VCC jumper.");
    lacks(&r, "Related topics");
    lacks(&r, "Powered by Discourse");
}

#[test]
fn stackexchange_question_and_answers() {
    let p = page("stackexchange_question.html");
    let r = read(&p, ReadMode::Min);
    assert_eq!(r.adapter, Some("stackexchange"));
    has(&r, "# Why does analogRead return 4095 on GPIO 36 when Wi-Fi is on?\n\n## Question (score 7) by maker-one");
    has(&r, "```cpp\n#include <WiFi.h>\n\nvoid setup() {");
    // Accepted first, then by score.
    let acc = r.text.find("## Answer, accepted (score 9) by helper-b").unwrap();
    let top = r.text.find("## Answer (score 12) by helper-a").unwrap();
    assert!(acc < top);
    has(&r, "See the ESP-IDF ADC limitations[1].");
    for junk in ["Which board exactly", "That was it, thanks", "Hot Network Questions", "Ask Question", "We use cookies", "Highest score", "The Overflow Blog", "Tour"] {
        lacks(&r, junk);
    }
}

#[test]
fn outline_tokens_sum_and_sections() {
    let p = page("espressif_gpio.html");
    let doc = Document::new(&p.html, "text/html", &p.url);
    let min = doc.read(&ReadOptions { max_chars: Some(1_000_000), ..Default::default() });
    let o = doc.read(&ReadOptions { mode: ReadMode::Outline, ..Default::default() });
    has(&o, "GPIO Summary");
    has(&o, "Check Current Configuration of IOs");
    let sum: usize = o.sections.iter().map(|s| s.tokens).sum();
    let body = mn_web::reader::tokens(&min.text);
    let diff = sum.abs_diff(body) as f64 / body as f64;
    assert!(diff < 0.05, "outline sums to {sum}, page is {body}");
    // By title (case-insensitive prefix) and by index give the same text.
    let by_name = doc.read(&ReadOptions { mode: ReadMode::Section, section: Some("check current".into()), ..Default::default() });
    let idx = o.sections.iter().find(|s| s.title.starts_with("Check Current")).unwrap().index;
    let by_idx = doc.read(&ReadOptions { mode: ReadMode::Section, section_index: Some(idx), ..Default::default() });
    assert_eq!(by_name.text, by_idx.text);
    assert!(by_name.text.starts_with("## Check Current Configuration of IOs"), "{}", by_name.text);
    assert!(by_name.text.contains("IO DUMP Start") && !by_name.text.contains("## Application Example"));
    // A section with subsections includes them.
    let api = doc.read(&ReadOptions { mode: ReadMode::Section, section: Some("API Reference".into()), ..Default::default() });
    assert!(api.text.contains("### Header File") && api.text.contains("### Functions"), "{}", api.text);
    // Unknown section: says so and lists the outline.
    let none = doc.read(&ReadOptions { mode: ReadMode::Section, section: Some("Pinout of the moon".into()), ..Default::default() });
    assert!(none.text.starts_with("No section matching") && none.text.contains("GPIO Summary"));
    assert!(none.next.is_some());
}

#[test]
fn query_keeps_matches_with_heading_context() {
    let p = page("espressif_gpio.html");
    let r = read_with(&p, ReadOptions { mode: ReadMode::Query, query: Some("GPIO34 input only pullup".into()), ..Default::default() });
    has(&r, "Query: GPIO34 input only pullup");
    has(&r, "## GPIO & RTC GPIO > GPIO Summary");
    has(&r, "GPIO34-39 can only be set as input mode");
    // Matching table rows come with the header.
    has(&r, "| GPIO | Analog Function | RTC GPIO | Comments |\n|-|-|-|-|\n| GPIO34 | ADC1_CH6 | RTC_GPIO4 | GPI |");
    lacks(&r, "| GPIO0 |");
    lacks(&r, "Application Example");
    assert!(r.text.len() <= 4_000 + 200);
    // A code index in a matched code block is not a link reference.
    assert!(r.links.iter().all(|l| !l.url.contains("adc_continuous")), "{:?}", r.links);
    let none = read_with(&p, ReadOptions { mode: ReadMode::Query, query: Some("zigbee thread matter".into()), ..Default::default() });
    assert!(none.text.starts_with("No passages match"), "{}", none.text);
}

#[test]
fn pagination_and_hints() {
    let p = page("wikipedia_esp32.html");
    let doc = Document::new(&p.html, "text/html", &p.url);
    let first = doc.read(&ReadOptions { max_chars: Some(1500), ..Default::default() });
    assert!(first.truncated && first.pages > 1);
    assert!(first.text.chars().count() <= 1500);
    assert!(first.next.as_deref().unwrap().contains("page=2"));
    let mut joined = Vec::new();
    for page in 1..=first.pages {
        let r = doc.read(&ReadOptions { max_chars: Some(1500), page, ..Default::default() });
        assert_eq!(r.truncated, page < first.pages);
        // Each page lists only the links it uses.
        for l in &r.links {
            assert!(r.text.contains(&format!("[{}]", l.n)));
        }
        joined.push(r.text);
    }
    let all = doc.read(&ReadOptions { max_chars: Some(1_000_000), ..Default::default() });
    assert_eq!(joined.join("\n\n"), all.text);
}

#[test]
fn links_mode() {
    let p = page("github_repo.html");
    let main = read(&p, ReadMode::Links);
    assert!(main.text.lines().next().unwrap().starts_with("[1] Discord — https://discord.gg/"), "{}", main.text);
    let all = read_with(&p, ReadOptions { mode: ReadMode::Links, all: true, max_chars: Some(1_000_000), ..Default::default() });
    assert!(all.links.len() > main.links.len());
    // Same targets keep one number; no #anchors or javascript: links.
    let mut urls: Vec<&str> = main.links.iter().map(|l| l.url.as_str()).collect();
    urls.sort();
    urls.dedup();
    assert_eq!(urls.len(), main.links.len());
    assert!(all.links.iter().all(|l| l.url.starts_with("http")));
}

#[test]
fn reductions_and_determinism() {
    for (name, _) in PAGES {
        let p = page(name);
        let full = read(&p, ReadMode::Full);
        let min = read(&p, ReadMode::Min);
        let data = read(&p, ReadMode::Data);
        println!("{name}: original {} B; full {} B ~{} tok; min {} B ~{} tok ({}); data {} B ~{} tok ({})", min.original_bytes, full.output_bytes, full.tokens_estimate, min.output_bytes, min.tokens_estimate, min.reduction, data.output_bytes, data.tokens_estimate, data.reduction);
        assert!(min.output_bytes < full.output_bytes, "{name}: min is not smaller than full");
        // The fixtures are already trimmed (scripts, styles and most navigation gone), so this is a floor.
        assert!(min.output_bytes * 3 < min.original_bytes, "{name}: min is not under a third of the page");
        assert!(min.reduction.ends_with('%'));
        let again = read(&p, ReadMode::Min);
        assert_eq!(min, again, "{name}: not deterministic");
    }
}

/// Cut every fixture at many points (mid-tag, mid-entity, mid-character)
/// and read the pieces in every mode: nothing may panic.
#[test]
fn truncated_fixtures_do_not_panic() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let modes = [ReadMode::Min, ReadMode::Outline, ReadMode::Data, ReadMode::Links, ReadMode::Full];
    for (name, u) in PAGES {
        let html = fixture(name);
        let url = Url::parse(u).unwrap();
        for i in 0..12 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut cut = (seed as usize) % html.len();
            while !html.is_char_boundary(cut) {
                cut -= 1;
            }
            let start = if i % 3 == 0 { cut / 2 } else { 0 };
            let mut start = start;
            while !html.is_char_boundary(start) {
                start -= 1;
            }
            let piece = &html[start..cut];
            let mode = modes[i % modes.len()];
            let r = read_page(piece, "text/html", &url, &ReadOptions { mode, query: Some("esp32 gpio".into()), max_chars: Some(2000), ..Default::default() });
            assert!(r.text.chars().count() <= 2000);
            let q = read_page(piece, "text/html", &url, &ReadOptions { mode: ReadMode::Query, query: Some("esp32 gpio".into()), ..Default::default() });
            let _ = q.text_with_links();
        }
    }
}
