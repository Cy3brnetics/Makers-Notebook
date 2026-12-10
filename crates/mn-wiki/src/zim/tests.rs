use super::writer::{build, Compression, Entry, Options};
use super::*;

fn fixture_entries() -> Vec<Entry> {
    vec![
        Entry::html("Bowline", "Bowline", "<html><head><title>Bowline</title></head><body><h1>Bowline</h1><p>A loop knot. See <a href=\"Reef_knot\">reef</a> and <a href=\"Square_knot\">square</a>.</p><img src=\"bowline.png\" alt=\"diagram\"></body></html>"),
        Entry::html("Reef_knot", "Reef knot", "<h1>Reef knot</h1><p>Binding knot.</p><h2>Uses</h2><p>Bandages.</p>"),
        Entry::html("Clove_hitch", "Clove hitch", "<p>A hitch.</p>"),
        Entry::html("Main_Page", "Knots", "<p>Welcome</p>"),
        Entry::redirect("Square_knot", "Square knot", "C/Reef_knot"),
        Entry::file('C', "bowline.png", "image/png", &[0x89, b'P', b'N', b'G', 1, 2, 3]),
        Entry::file('M', "Title", "text/plain", b"Knots test"),
        Entry::file('M', "Language", "text/plain", b"eng"),
        Entry::file('M', "Counter", "text/plain", b"text/html=4;image/png=1"),
        Entry::redirect("Loop", "Loop", "C/Loop"), // a redirect loop
    ]
}

fn open(o: &Options) -> Archive {
    let o = Options { main_page: Some("C/Main_Page".into()), ..o.clone() };
    Archive::from_bytes(build(fixture_entries(), &o)).expect("fixture opens")
}

fn check_archive(a: &Archive) {
    let it = a.get("C/Bowline").unwrap();
    assert_eq!(it.mime, "text/html");
    assert!(String::from_utf8_lossy(&it.data).contains("A loop knot"));
    // Redirect followed.
    let r = a.get("C/Square_knot").unwrap();
    assert_eq!(r.path, "C/Reef_knot");
    assert_eq!(r.redirected_from.as_deref(), Some("C/Square_knot"));
    assert_eq!(a.get("C/bowline.png").unwrap().data, [0x89, b'P', b'N', b'G', 1, 2, 3]);
    assert!(matches!(a.get("C/Loop"), Err(ZimError::Corrupt(_))), "redirect loops end");
    assert!(matches!(a.get("C/Nope"), Err(ZimError::NotFound(_))));
    assert_eq!(a.metadata("Title").as_deref(), Some("Knots test"));
    assert_eq!(a.main_page().unwrap().path(), "C/Main_Page");
    // Title search: case-insensitive exact, prefix, substring; redirects included.
    let t: Vec<String> = a.search_titles("reef", 10).into_iter().map(|h| h.title).collect();
    assert_eq!(t, ["Reef knot"]);
    let t: Vec<String> = a.search_titles("KNOT", 10).into_iter().map(|h| h.title).collect();
    assert_eq!(t, ["Knots", "Reef knot", "Square knot"]);
    assert_eq!(a.find_title("square knot").unwrap().path(), "C/Square_knot");
    assert_eq!(a.find_title("Clove hitch").unwrap().path(), "C/Clove_hitch");
    assert_eq!(a.resolve_href("C/Bowline", "Reef_knot#Uses").as_deref(), Some("C/Reef_knot"));
    assert_eq!(a.resolve_href("C/Bowline", "../C/Clove_hitch").as_deref(), Some("C/Clove_hitch"));
    assert!(a.resolve_href("C/Bowline", "https://x").is_none());
    assert_eq!(a.article_count(), 4);
}

#[test]
fn zstd_xz_and_plain_clusters() {
    for comp in [vec![Compression::Zstd], vec![Compression::Xz], vec![Compression::None], vec![Compression::Zstd, Compression::Xz, Compression::None]] {
        let a = open(&Options { compression: comp.clone(), ..Default::default() });
        check_archive(&a);
        let info = a.info();
        assert!(info.has_title_index);
        assert_eq!(info.title, "Knots test");
        assert!(!info.compression.is_empty());
    }
}

#[test]
fn extended_clusters_and_listing_title_order() {
    let a = open(&Options { extended: true, compression: vec![Compression::Xz, Compression::Zstd, Compression::None], ..Default::default() });
    check_archive(&a);
    assert!(a.info().compression.iter().any(|c| c.contains("extended")));
    // No header title list: titles come from X/listing/titleOrdered/v1 (or v0).
    for (v0, v1) in [(true, false), (false, true), (true, true)] {
        let a = open(&Options { header_title_list: false, listing_v0: v0, listing_v1: v1, ..Default::default() });
        check_archive(&a);
    }
    let none = open(&Options { header_title_list: false, ..Default::default() });
    assert!(!none.info().has_title_index);
    assert!(none.search_titles("reef", 5).is_empty());
    assert!(none.get("C/Reef_knot").is_ok(), "URL lookups still work");
}

#[test]
fn large_archive_variant_search() {
    // Over the in-memory table limit the binary search over capitalisations is used.
    let a = open(&Options::default());
    let hits = {
        let ns = a.article_namespace();
        let lb = a.lower_bound(ns, "Reef").unwrap();
        a.dirent(a.title_entry(lb).unwrap()).unwrap().title().to_string()
    };
    assert_eq!(hits, "Reef knot");
}

#[test]
fn rejects_corrupt_headers() {
    let good = build(fixture_entries(), &Options::default());
    assert!(matches!(Archive::from_bytes(vec![0; 10]), Err(ZimError::NotZim)));
    let mut bad = good.clone();
    bad[0] = 0;
    assert!(matches!(Archive::from_bytes(bad), Err(ZimError::NotZim)));
    let mut bad = good.clone();
    bad[4] = 9; // major version
    assert!(matches!(Archive::from_bytes(bad), Err(ZimError::Unsupported(_))));
    let mut bad = good.clone();
    bad[24..28].copy_from_slice(&u32::MAX.to_le_bytes()); // entry count past the file
    assert!(matches!(Archive::from_bytes(bad), Err(ZimError::Corrupt(_))));
    let mut bad = good.clone();
    bad[32..40].copy_from_slice(&(u64::MAX - 3).to_le_bytes()); // URL list position overflows
    assert!(matches!(Archive::from_bytes(bad), Err(ZimError::Corrupt(_))));
    let mut bad = good.clone();
    bad[56..64].copy_from_slice(&5u64.to_le_bytes()); // MIME list inside the header
    assert!(Archive::from_bytes(bad).is_err());
}

#[test]
fn rejects_oversized_entries() {
    // A cluster whose blob offsets claim more than the cluster holds.
    let mut data = build(vec![Entry::html("A", "A", "x")], &Options { compression: vec![Compression::None], ..Default::default() });
    let a = Archive::from_bytes(data.clone()).unwrap();
    let (s, _) = a.cluster_bounds(0).unwrap();
    let off = (s + 1 + 4) as usize; // second offset (end of blob 0)
    data[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let a = Archive::from_bytes(data).unwrap();
    assert!(matches!(a.get("C/A"), Err(ZimError::Corrupt(_))));
    // A zstd bomb beyond the cluster cap is refused, not allocated.
    let big = vec![0u8; (2 << 20) + 10];
    let z = ruzstd::encoding::compress_to_vec(big.as_slice(), ruzstd::encoding::CompressionLevel::Fastest);
    assert!(matches!(zstd_decode(&z, 2 << 20), Err(ZimError::Unsupported(_))));
    assert_eq!(zstd_decode(&z, 4 << 20).unwrap().len(), big.len());
    let x = xz::encode(&big);
    assert!(matches!(xz::decode(&x, 2 << 20), Err(ZimError::Unsupported(_))));
    assert!(decompress(2, b"x").is_err());
}

/// Tiny deterministic PRNG for the mutation test.
fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn exercise(a: &Archive) {
    let _ = a.info();
    let _ = a.search_titles("knot", 5);
    let _ = a.search_titles("b", 5);
    for i in 0..a.len().min(64) {
        if let Ok(d) = a.dirent(i) {
            let _ = a.item(d);
        }
    }
    let _ = a.get("C/Bowline");
    let _ = a.main_page();
}

#[test]
fn no_panics_on_truncation_or_mutation() {
    for comp in [Compression::Zstd, Compression::Xz, Compression::None] {
        for ext in [false, true] {
            let good = build(fixture_entries(), &Options { compression: vec![comp], extended: ext, listing_v0: true, ..Default::default() });
            // Every truncation length at a stride, plus the last bytes.
            let mut lens: Vec<usize> = (0..good.len()).step_by(7).collect();
            lens.extend(good.len().saturating_sub(40)..good.len());
            for n in lens {
                if let Ok(a) = Archive::from_bytes(good[..n].to_vec()) {
                    exercise(&a);
                }
            }
            let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ (comp as u64) << 3 ^ ext as u64;
            for _ in 0..300 {
                let mut m = good.clone();
                for _ in 0..1 + rng(&mut seed) % 6 {
                    let at = (rng(&mut seed) % m.len() as u64) as usize;
                    m[at] = rng(&mut seed) as u8;
                }
                if let Ok(a) = Archive::from_bytes(m) {
                    exercise(&a);
                }
            }
        }
    }
}

#[test]
fn real_file_if_present() {
    // MN_WIKI_ZIM=/path/to/file.zim cargo test -p mn-wiki real_file -- --nocapture
    let Ok(p) = std::env::var("MN_WIKI_ZIM") else { return };
    let a = Archive::open(Path::new(&p)).expect("opens");
    let info = a.info();
    println!("{info:#?}");
    let main = a.main_page().expect("main page");
    let it = a.item(main).expect("main page content");
    assert!(it.mime.starts_with("text/html"));
    let t0 = std::time::Instant::now();
    let _ = a.search_titles("k", 20); // builds the table
    println!("first search (table build): {:?}", t0.elapsed());
    let t0 = std::time::Instant::now();
    let hits = a.search_titles("bowline", 20);
    let el = t0.elapsed();
    println!("search 'bowline': {el:?} {hits:?}");
    assert!(el.as_millis() < 50, "title search took {el:?}");
    assert!(!hits.is_empty());
    let art = a.get(&hits[0].path).expect("article");
    let html = String::from_utf8_lossy(&art.data);
    let s = html::sanitize(&html, &mut |h| match a.resolve_href(&art.path, h) {
        Some(p) => html::LinkOut::Internal(p),
        None => html::LinkOut::Drop,
    }, &mut |_| None);
    println!("{} internal links, {} images, {} bytes", s.internal_links, s.images, s.html.len());
    assert!(s.internal_links > 0);
    assert!(!s.html.contains("<script"));
}

