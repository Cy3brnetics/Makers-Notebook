//! A small ZIM writer for test fixtures and demos (not a libzim replacement):
//! content and redirect entries, no/zstd/xz clusters, normal or extended
//! offsets, header title list and/or `X/listing/titleOrdered/v0|v1`.

use super::xz;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Zstd,
    Xz,
}

#[derive(Debug, Clone)]
pub enum Body {
    Data(Vec<u8>),
    Redirect(String),
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub ns: char,
    pub url: String,
    pub title: String,
    pub mime: String,
    pub body: Body,
}

impl Entry {
    pub fn html(url: &str, title: &str, html: &str) -> Entry {
        Entry { ns: 'C', url: url.into(), title: title.into(), mime: "text/html".into(), body: Body::Data(html.as_bytes().to_vec()) }
    }
    pub fn file(ns: char, url: &str, mime: &str, data: &[u8]) -> Entry {
        Entry { ns, url: url.into(), title: String::new(), mime: mime.into(), body: Body::Data(data.to_vec()) }
    }
    pub fn redirect(url: &str, title: &str, to: &str) -> Entry {
        Entry { ns: 'C', url: url.into(), title: title.into(), mime: String::new(), body: Body::Redirect(to.into()) }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Compression per cluster, cycled (so one archive can mix them).
    pub compression: Vec<Compression>,
    pub extended: bool,
    pub blobs_per_cluster: usize,
    pub header_title_list: bool,
    pub listing_v0: bool,
    pub listing_v1: bool,
    pub main_page: Option<String>,
    pub minor: u16,
}

impl Default for Options {
    fn default() -> Self {
        Options { compression: vec![Compression::Zstd], extended: false, blobs_per_cluster: 3, header_title_list: true, listing_v0: false, listing_v1: false, main_page: None, minor: 1 }
    }
}

fn key(e: &Entry) -> (u32, Vec<u8>) {
    (e.ns as u32, e.url.as_bytes().to_vec())
}

/// Build a ZIM archive in memory.
pub fn build(mut entries: Vec<Entry>, o: &Options) -> Vec<u8> {
    if o.listing_v0 {
        entries.push(Entry::file('X', "listing/titleOrdered/v0", "application/octet-stream+zimlisting", &[]));
    }
    if o.listing_v1 {
        entries.push(Entry::file('X', "listing/titleOrdered/v1", "application/octet-stream+zimlisting", &[]));
    }
    entries.sort_by_key(key);
    let n = entries.len();
    // Title order: by namespace, then title (or URL when untitled).
    let title_of = |e: &Entry| if e.title.is_empty() { e.url.clone() } else { e.title.clone() };
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_by_key(|&i| (entries[i as usize].ns as u32, title_of(&entries[i as usize]).into_bytes()));
    let front: Vec<u32> = order.iter().copied().filter(|&i| {
        let e = &entries[i as usize];
        e.ns == 'C' && (e.mime.starts_with("text/html") || matches!(e.body, Body::Redirect(_)))
    }).collect();
    let as_bytes = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    for e in entries.iter_mut() {
        if e.ns == 'X' && e.url == "listing/titleOrdered/v0" {
            e.body = Body::Data(as_bytes(&order));
        } else if e.ns == 'X' && e.url == "listing/titleOrdered/v1" {
            e.body = Body::Data(as_bytes(&front));
        }
    }
    let index_of = |path: &str| -> Option<u32> {
        let (ns, url) = path.split_once('/')?;
        entries.iter().position(|e| e.ns.to_string() == ns && e.url == url).map(|i| i as u32)
    };
    // MIME list.
    let mut mimes: Vec<String> = Vec::new();
    for e in &entries {
        if matches!(e.body, Body::Data(_)) && !mimes.contains(&e.mime) {
            mimes.push(e.mime.clone());
        }
    }
    // Clusters.
    let mut clusters: Vec<Vec<Vec<u8>>> = vec![];
    let mut place: Vec<Option<(u32, u32)>> = vec![None; n];
    for (i, e) in entries.iter().enumerate() {
        if let Body::Data(d) = &e.body {
            if clusters.last().is_none_or(|c| c.len() >= o.blobs_per_cluster.max(1)) {
                clusters.push(vec![]);
            }
            let c = clusters.len() - 1;
            place[i] = Some((c as u32, clusters[c].len() as u32));
            clusters[c].push(d.clone());
        }
    }
    let cluster_bytes: Vec<Vec<u8>> = clusters
        .iter()
        .enumerate()
        .map(|(ci, blobs)| {
            let w = if o.extended { 8 } else { 4 };
            let mut body = Vec::new();
            let mut off = (blobs.len() + 1) * w;
            let mut offs = vec![off];
            for b in blobs {
                off += b.len();
                offs.push(off);
            }
            for x in offs {
                if o.extended {
                    body.extend_from_slice(&(x as u64).to_le_bytes());
                } else {
                    body.extend_from_slice(&(x as u32).to_le_bytes());
                }
            }
            for b in blobs {
                body.extend_from_slice(b);
            }
            let comp = o.compression.get(ci % o.compression.len().max(1)).copied().unwrap_or(Compression::None);
            let (code, data) = match comp {
                Compression::None => (1u8, body),
                Compression::Zstd => (5u8, ruzstd::encoding::compress_to_vec(body.as_slice(), ruzstd::encoding::CompressionLevel::Fastest)),
                Compression::Xz => (4u8, xz::encode(&body)),
            };
            let mut out = vec![code | if o.extended { 0x10 } else { 0 }];
            out.extend_from_slice(&data);
            out
        })
        .collect();
    // Directory entries.
    let dirents: Vec<Vec<u8>> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut d = Vec::new();
            match &e.body {
                Body::Data(_) => {
                    let m = mimes.iter().position(|x| x == &e.mime).unwrap_or(0) as u16;
                    d.extend_from_slice(&m.to_le_bytes());
                    d.push(0);
                    d.push(e.ns as u8);
                    d.extend_from_slice(&0u32.to_le_bytes());
                    let (c, b) = place[i].unwrap_or((0, 0));
                    d.extend_from_slice(&c.to_le_bytes());
                    d.extend_from_slice(&b.to_le_bytes());
                }
                Body::Redirect(to) => {
                    d.extend_from_slice(&0xFFFFu16.to_le_bytes());
                    d.push(0);
                    d.push(e.ns as u8);
                    d.extend_from_slice(&0u32.to_le_bytes());
                    d.extend_from_slice(&index_of(to).unwrap_or(0).to_le_bytes());
                }
            }
            d.extend_from_slice(e.url.as_bytes());
            d.push(0);
            if e.title != e.url {
                d.extend_from_slice(e.title.as_bytes());
            }
            d.push(0);
            d
        })
        .collect();
    // Layout.
    let mut mime_list = Vec::new();
    for m in &mimes {
        mime_list.extend_from_slice(m.as_bytes());
        mime_list.push(0);
    }
    mime_list.push(0);
    let mime_pos = 80u64;
    let url_pos = mime_pos + mime_list.len() as u64;
    let title_pos = url_pos + 8 * n as u64;
    let dir_pos = title_pos + if o.header_title_list { 4 * n as u64 } else { 0 };
    let mut dpos = Vec::with_capacity(n);
    let mut p = dir_pos;
    for d in &dirents {
        dpos.push(p);
        p += d.len() as u64;
    }
    let cptr_pos = p;
    let mut cpos = Vec::new();
    let mut p = cptr_pos + 8 * cluster_bytes.len() as u64;
    for c in &cluster_bytes {
        cpos.push(p);
        p += c.len() as u64;
    }
    let checksum_pos = p;
    let main = o.main_page.as_deref().and_then(index_of).unwrap_or(u32::MAX);
    let mut out = Vec::new();
    out.extend_from_slice(&super::MAGIC.to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes());
    out.extend_from_slice(&o.minor.to_le_bytes());
    out.extend_from_slice(&[7u8; 16]);
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(cluster_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&url_pos.to_le_bytes());
    out.extend_from_slice(&(if o.header_title_list { title_pos } else { u64::MAX }).to_le_bytes());
    out.extend_from_slice(&cptr_pos.to_le_bytes());
    out.extend_from_slice(&mime_pos.to_le_bytes());
    out.extend_from_slice(&main.to_le_bytes());
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(&checksum_pos.to_le_bytes());
    out.extend_from_slice(&mime_list);
    for x in &dpos {
        out.extend_from_slice(&x.to_le_bytes());
    }
    if o.header_title_list {
        for x in &order {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    for d in &dirents {
        out.extend_from_slice(d);
    }
    for x in &cpos {
        out.extend_from_slice(&x.to_le_bytes());
    }
    for c in &cluster_bytes {
        out.extend_from_slice(c);
    }
    out.extend_from_slice(&[0u8; 16]);
    out
}
