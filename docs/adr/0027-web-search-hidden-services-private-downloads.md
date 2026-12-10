# ADR 0027: Web search, hidden services and private downloads

- **Status:** Accepted (2026-11-18).
- **Goal:**
  - search the web from the app (SearXNG);
  - read pages, including `.onion` and `.i2p` when the user turns them on;
  - download files and magnet links into the project.
- **Privacy:** each kind of traffic can go through Tor, a VPN interface or a SOCKS proxy the user picks. A route that is not up never falls back to the direct connection.

## Decisions

### 1. Routes, and a separate choice for each purpose
- **The routes:**

  | Route | What it is |
  |---|---|
  | `direct` | The normal connection. |
  | `tor` | Tor's SOCKS5 port, used with `socks5h` so DNS is resolved by Tor. |
  | `socks` | A SOCKS5 proxy the user names, such as a VPN provider's (`socks5h://10.64.0.1:1080`) or an SSH `-D` tunnel. |
  | `interface` | Bind every socket to a network device (`wg0`, `tun0`, `tailscale0`; `SO_BINDTODEVICE`). If the VPN drops, the device is gone and connections fail, which makes it a kill switch. |

- **Purposes, each with its own route** (default `direct`): `search`, `browse` (the reader), `download` (HTTP files) and `torrent`.
- **Hidden services are opt-in and separate from the routes.**
  - `.onion` always goes through Tor, and only when "Allow .onion" is on.
  - `.i2p` always goes through the I2P HTTP proxy (`127.0.0.1:4444` by default), and only when "Allow .i2p" is on.
  - Otherwise both are refused. They never go out directly.
- **Fail closed:** before a non-direct route is used, the app checks that the proxy accepts connections or that the interface is up with an address. If not, it shows an error and never falls back to `direct`.

### 2. Leak check
- **The check:** the app asks for the exit IP through the route. For `tor` it uses `https://check.torproject.org/api/ip`, which must report `IsTor: true`. For `socks` and `interface` it asks an IP echo service (default `https://api.ipify.org?format=json`, configurable) through the route and again directly, and fails if the two IPs are the same.
- **Full-tunnel VPNs:** with the `interface` route, the same IP is not a leak when the kernel already sends ordinary traffic through that device (a wg-quick full tunnel uses policy routing, so the app asks the kernel with a connected UDP socket rather than reading the main routing table). The check passes and says so.
- **When it runs:** it is required before downloads and torrents on a non-direct route; it can be turned off. The result is cached for 10 minutes and shown on the download.

### 3. Tor without root
- **Providers**, first available wins:
  1. **The app's own Tor.** The Tor Expert Bundle is downloaded from `dist.torproject.org` (pinned 16.0.1, checked against the release's `sha256sums-signed-build.txt` value) into `<data>/web/tor/`. It runs as a child process with its own `torrc`:
     - `SocksPort 127.0.0.1:19050`;
     - `DataDirectory <data>/web/tor/data`;
     - no control port, `ClientOnly 1`, `AvoidDiskWrites 1`.

     It is ready when the log reports "Bootstrapped 100%". It stops with the app.
  2. **System `tor`** on 9050.
  3. **Tor Browser** on 9150.
  4. **An address the user enters.**
- **I2P:** the user's own router (i2pd or Java I2P) and its HTTP proxy. I2P takes minutes to integrate and is not managed by the app.

### 4. Search: SearXNG
- **The instance:** a URL the user enters, using the JSON API (`/search?q=…&format=json&categories=…&pageno=…`). Most public instances turn the JSON format off; that 403 or 429 gets a message saying so.
- **"Run local SearXNG":** available when Docker exists.
  - It runs `searxng/searxng` as container `mn-searxng` (`--rm`, so it is gone once stopped, and it never restarts on boot by itself), listening on `127.0.0.1:8888` only.
  - `FORCE_OWNERSHIP=false` keeps the image's entrypoint from handing the config directory to the container's user, and the config is mounted read-only.
  - It generates `settings.yml`: JSON format on, limiter off, and a random secret.
  - When the search route is `tor` or `socks`, the instance's outgoing requests go through that proxy too (`outgoing.proxies`, plus `using_tor_proxy` for Tor).
    - A proxy on the host's loopback (the app's Tor on 127.0.0.1:19050, an SSH `-D`) cannot be reached from a bridged container, so the container then uses the host network and binds itself to 127.0.0.1 (`GRANIAN_HOST`, `GRANIAN_PORT`).
    - Any other proxy is reached from the default bridge, with the port published on 127.0.0.1 only.
    - The `interface` route cannot be applied to a container and is refused for the local instance.
  - **Fail closed for search:** the app records which route the running instance was started with. A search whose route differs from it, or a non-direct search to a loopback instance the app did not start, is refused with nothing sent.
- **Results:** title, URL, snippet, engine and category. Results from the `files` category may carry magnet links.

### 5. The reader
- **Fetching:** a page comes through the `browse` route, or Tor or I2P for hidden services. The limits are 5 MB and 30 s, with at most 5 redirects; each redirect is re-checked against the route and hidden-service rules.
- **Display:** a page is reduced to the smallest faithful text of its useful content (see "Reader modes" below). Nothing is executed or rendered as HTML.
- **Using a page:** it can be attached to the AI chat as a context item, copied as Markdown, or saved to the project as Markdown.

#### Reader modes
- **Why:** small local models have small context windows, and people want the data, not the page. The reader is deterministic, hard-coded logic: no JavaScript, no headless browser.
- **Parsing:** html5ever (the WHATWG algorithm: implied end tags, raw-text elements, the full entity table) into a small arena. It was already compiled into the app through Tauri, so it adds no crates. `<noscript>` is parsed as markup, as a browser without JavaScript shows it. Input deeper than 1000 levels stops being parsed, because the tree builder's cost grows with depth.
- **Hidden content is dropped in every mode:** `hidden`, `aria-hidden="true"`, inline `display:none` / `visibility:hidden` / `font-size:0` / `opacity:0`, `<template>`, closed `<dialog>`, and off-screen classes (`sr-only`, `visually-hidden`…). Screen-reader-only text is used only to name a link that has no visible text (an icon link). Injection handling stays in `mn-guard`, which wraps the output as untrusted.
- **Main content:** a site adapter, or readability-style scoring: text length, commas, link density, `<main>`/`<article>`, and positive or negative class/id hints. Siblings that score close to the best block are merged. Navigation, cookie and consent banners, share bars, newsletter boxes, "related posts" sections, anchor-only tables of contents and repeated blocks are removed. Code, tables, lists, headings, captions and definition lists are kept.
- **Modes** (`ReadMode`, shared by `web_fetch` and the Web column):

  | Mode | What comes back |
  |---|---|
  | `min` (default) | Main content as compact Markdown. Links are written `text[n]`, with a numbered list of only the main content's links (deduplicated; no `#anchors` or `javascript:`). Images appear as `[img: alt]` only when the alt says something. Tables become pipe tables, with empty columns dropped, header rows merged and spans filled; two-column sheets become `key: value` lines. |
  | `outline` | Title and heading tree, with approximate tokens per section. They sum to the page. |
  | `section` | One section by heading text or 1-based index, with its subsections. |
  | `data` | Facts only: JSON-LD flattened to `key: value`, OpenGraph/meta (description, author, dates, price, availability), microdata, every data table, definition lists and `Label: value` lines. |
  | `query` | Only the paragraphs, list items, table rows and code blocks that match the terms (IDF-weighted). Each comes with its heading path. The best matches that fit in `max_chars` are printed in page order. |
  | `links` | The numbered links of the main content, or of the whole page with `all`. |
  | `full` | Every visible element as text, for comparison. |

- **Each result:** `url, title, mode, text, tokens_estimate, original_bytes, reduction, sections, links, truncated, page/pages, next`. Long text is paged at block boundaries (`page: N`), and `next` says how to get more. Link numbers are the same across `min`, `section`, `query` and `links`.
- **Site adapters** (table-driven, behind a trait):
  - GitHub: the raw README or blob is fetched first over the same route, and `article.markdown-body` is the fallback.
  - Wikipedia: edit links, infobox and navboxes are dropped (the infobox shows in `data`); references are reduced to a count.
  - Stack Exchange: the question, then the accepted answer and the top answers with scores and authors. Comments and sidebars are dropped.
  - Forums (Discourse, XenForo, phpBB, vBulletin, SMF): posts with author and date.
  - Docs generators, matched by their markup on any host (Sphinx, as on Espressif and PlatformIO; MkDocs, Docusaurus, VitePress and others): the document body only.
- **Not HTML:** JSON is minified with nulls and empties pruned (`data` gives `path: value` lines). CSV shows the first 50 rows and the row count. Markdown and plain text become blocks directly, so outline, section and query still work. RSS and Atom become a list of entries.
- **Cache:** fetched bodies are kept for 10 minutes, at most 6, separately for agents and the user, and cleared when the settings change. Switching modes, or outline then section, does not fetch again.

### 6. Downloads into the project
- **Where files go:** the default folder is `<project>/downloads/`; the user can pick another folder inside the project.
- **HTTP(S):** downloads go through the `download` route, resume with `Range`, show progress, and can be cancelled. When the server provides a size, the app warns if the disk lacks space.
- **Torrents use rqbit,** a single static binary managed like the model runtime: the pinned release is downloaded from GitHub and checked against the release asset's SHA-256.
  - **Leech-only by default:** `--exit-on-finish --disable-tcp-listen --disable-upnp-port-forward`. "Keep seeding until I stop it" is an option.
  - **Route `direct`:** DHT on, for speed.
  - **Route `interface`:** `--bind-device <dev>`. DHT, peers, trackers and LSD all stay on the VPN device.
  - **Routes `tor` and `socks`:** `--socks-url socks5h://…` with `--disable-dht`, and every `udp://` tracker is removed from the magnet. UDP cannot be proxied over SOCKS5, so nothing leaves outside the proxy. Peers come from HTTP(S) trackers and peer exchange.
  - **The Tor notice:** the UI says that Tor is slow for torrents and that the Tor Project asks people not to torrent over it, and that a VPN interface is faster and just as leak-proof.
  - **Progress:** read from rqbit's HTTP API on a loopback port.
  - **I2P torrents are not supported:** that network needs I2P-aware clients.
- **"Open in torrent client":** hands the magnet to the system handler (`xdg-open`), for people who want to seed properly.

### 7. Agents
- **Tools:** the MCP tools `web_search` and `web_fetch` exist only when the user turns on "Let agents search the web" (off by default).
  - **`web_fetch`:** `url`, plus `mode` (default `min`), `section`, `section_index`, `query`, `page`, `max_chars` (default 6000, or 20000 for `full`) and `all`. The description tells models to use `mode=outline` first on long pages, then `section`.
  - **`web_search`:** returns title, URL and a one-line snippet of up to 160 characters per result, plus magnet fields for files.
  - **Routes:** they use the same routes and rules.
  - **Hidden services:** `.onion` and `.i2p` are available to agents only with their own switch.
- **Downloads:** agents never start downloads.

### 8. Code layout
- **`crates/mn-web`:**
  - `route.rs`: routes and selection, fail-closed checks, the HTTP client per route;
  - `leak.rs`;
  - `searx.rs`, with the local-instance settings;
  - `reader/`: `dom` (html5ever arena, selectors), `clean` (hidden, boilerplate, text), `extract` (scoring), `render` (blocks → Markdown, links), `data`, `adapters`, `passthrough`, and the modes in `mod.rs`;
  - `magnet.rs`;
  - `tor.rs`: install, `torrc` and supervise;
  - `torrent.rs`: rqbit install, arguments, progress;
  - `download.rs`.
- **`src-tauri/src/web.rs`:** state, commands and the MCP tools.
- **Frontend:** the Web column (`Ctrl+K [`, "Web" in the tool rail). `magnet:` links anywhere in the app open its magnet dialog.
