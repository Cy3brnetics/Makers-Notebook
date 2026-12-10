# Wiki manager and offline wiki viewer

The Wiki column manages Markdown wikis **across projects** (each project's
wiki folder, shared notes folders, GitHub wikis) and opens **offline Kiwix ZIM
archives** (Wikipedia subsets, iFixit, Arch wiki, Stack Exchange dumps …) from
disk. The same sources feed the AI as a privacy-filtered, ranked context
source, and every AI capability has a human UI.

- Rust: `crates/mn-wiki` (no Tauri dependency; plain functions and one
  `WikiService` with a method per command).
- Frontend: `src/lib/wiki/` (typed API, graph layout, preview logic, palette
  commands) and `src/lib/components/wiki/` (the column and its panels).

## What it does

| Area | Features |
| :--- | :--- |
| Sources | Registry of project wikis (auto-discovered from known projects), standalone folders, ZIM files; enable/disable, privacy level, write permission, per-source health (pages, broken, orphans, duplicates, hidden, last indexed) |
| Pages | Tree grouped by source, filter, Home/`_Sidebar.md`/`_Footer.md`, backlinks and links, rendered with the editor's renderer (`src/lib/markdown.ts`) |
| Links | `[[Page]]`, `[[Page\|alias]]`, `[[Page#Heading]]`, `![[embed]]`, `[[source:Page]]`, `[text](Other-Page.md)`, `[text](Other-Page)` (GitHub), reference definitions; nothing inside fenced/indented code, inline code or HTML comments |
| Checks | Broken links (with "did you mean"), orphan pages, duplicate titles and names; fixes: create page from template, rename/move |
| Rename / move | Rewrites every link form in every source, keeps aliases/headings/embeds, relative paths and link style; dry run with a per-file, per-line diff grouped by project; applies only if nothing changed on disk since, and only in sources that allow writes |
| Promote | Move (links rewritten, stub left) or copy (original gets a "Shared copy" link) a page into a shared wiki; dry run first |
| Generated pages | A–Z, by tag, recently changed; table of contents (`## Contents`) insertion/refresh |
| Templates | Wiki templates (page, how-to, reference, stub) plus every note template from `mn-library` (project templates included) |
| Graph | Pages and links across sources, seeded force layout with grid-binned repulsion on a canvas, colour per source, filter by source/tag/folder, ghost nodes for missing pages, hover highlights neighbours, click opens, drag pins, wheel zoom, keyboard pan/zoom/find |
| Search | Titles and full text of every visible Markdown page, ZIM titles; grouped by project/source, keyboard navigable, live preview, Enter opens |
| Related | "Related across projects" for the open page: links/backlinks in other sources, then the same ranking the AI gets, with the reason for each item |
| AI context view | Which sources feed this project's AI and at what privacy level (editable), pinned pages, and a preview of exactly what the AI would receive for a question (tokens, why, local-only flags) |
| Export | Static HTML site folder: one page per file, nav from `_Sidebar.md` (or the tree), `_Footer.md`, relative links rewritten to `.html`, attachments copied (also `../images/…` outside the wiki), light/dark CSS, no JavaScript |
| GitHub wiki | Connect a new folder to `<repo>.wiki.git`, pull, commit & push, through `mn-vcs` (see below) |
| Offline viewer | Open `.zim` files, title search, main page, back/forward, internal links inside the archive, images inlined from the archive, external links copied (never opened), "Copy as Markdown", "Save to note" |

## Cross-project links

```
[[Page]]                 this wiki first, then same project, shared folders, other projects
[[beta:Sensors]]         page "Sensors" in source "beta" (source id, or source/project name)
[[beta:Sensors#I2C|bus]] with heading and alias
[[wikipedia:Ohm's law]]  an article in a ZIM source
```

`[[Page]]` resolves locally first, so plain links behave exactly as in
Obsidian. The qualified form degrades gracefully: Obsidian shows it as an
unresolved link named `beta:Sensors` (colons are not valid in Windows file
names, so it never collides with a real page). A qualifier that names no
source is treated as part of the page name.

GitHub wikis write the alias first (`[[Link text|Page-Name]]`). A source is
treated as GitHub style when its folder has `_Sidebar.md`, `_Footer.md`, or a
`Home.md` with no spaces in top-level file names (override per source with
`link_style`). Names match case-insensitively with spaces, `-` and `_`
equivalent, so `[[Page Name]]` finds `Page-Name.md`. Front-matter `aliases:`
also resolve.

## Registry (`<app data>/wiki/registry.json`)

```json
{
  "version": 1,
  "sources": [
    {
      "id": "robot",
      "name": "robot",
      "kind": "ProjectWiki",
      "path": "/home/me/robot/docs/wiki",
      "project_root": "/home/me/robot",
      "tags": [],
      "enabled": true,
      "privacy": "ProjectOnly",
      "allow_writes": false,
      "link_style": "Auto",
      "added": 1795100000
    },
    { "id": "shared-notes", "name": "Shared Notes", "kind": "Vault", "path": "/home/me/notes",
      "tags": [], "enabled": true, "privacy": "Shared", "allow_writes": true, "link_style": "Auto", "added": 0 },
    { "id": "knots", "name": "knots", "kind": "Zim", "path": "/home/me/zim/knots.zim",
      "tags": [], "enabled": true, "privacy": "Shared", "allow_writes": false, "link_style": "Auto", "added": 0 }
  ],
  "includes": [
    { "project_root": "/home/me/robot", "source": "shared-notes", "page": "Motors.md" }
  ]
}
```

- `kind`: `ProjectWiki` | `Vault` | `Zim`. `privacy`: `Shared` | `ProjectOnly` | `LocalOnly`.
- Discovery (`wiki_discover`) takes the app's known project roots (the
  frontend's `app.recent` plus the open project) and registers each project's
  wiki: `wiki/`, `docs/wiki/`, `Wiki/`, `notes/wiki/`, `doc/wiki/`, else the
  whole project as a notes vault. Discovered project wikis default to
  `ProjectOnly` and no link rewrites from other projects; added folders
  default to `Shared` with writes allowed.
- `includes` are pages pinned into a project's context ("Include in project").
- Saved atomically. A file with a newer `version`, or one that fails to parse,
  is reported and never overwritten.

## Privacy (hard rules)

| Who | Sees |
| :--- | :--- |
| Human, own project | Everything in its own wikis |
| Human, other project's pages | Everything except files that project's policy hides (deny/blacklist globs, hard denies, `local_only` globs, `#encrypted`): those show "hidden by that project's privacy policy" instead of content and are left out of search, graph, backlinks and checks |
| AI (`cross_context`, tools) | `ProjectOnly` sources only in their own project; pages refused by **their own project's** policy (loaded with `mn_privacy::Policy::from_ai_config` from that project's `.maker/config.json`; a config that fails to load denies everything) never appear; local-only pages and `LocalOnly` sources are flagged `local_only: true`, and dropped entirely when the caller says the model is a cloud model |

Pages are checked by their project-relative path (`docs/wiki/Page.md`), so
the project's globs apply as written. Notes tagged `#encrypted` (or stored as
encrypted armor) are never parsed or kept in memory.

## Ranking (`cross_context`)

Sections (split at headings ≤ level 3) are scored by term matches (title,
headings, tags, body), weighted by tier: current project 1.0, pinned pages
(+8), shared folders 0.8, other projects 0.6, ZIM articles 0.45 (best three
distinct articles by title, lead and matching paragraphs through the page
reader). The list is filled greedily up to `budget_tokens` (each snippet at
most a third of the budget). Every snippet says `why` it was picked.

## Rust API (crate `mn-wiki`)

```rust
use mn_wiki::service::WikiService;          // one method per Tauri command
let svc = WikiService::new(&app_data_dir);  // loads <app data>/wiki/registry.json

// Context engine:
svc.cross_context(query, Some(project_root), budget_tokens, &allow_source_ids, cloud) -> Vec<Snippet>
// Snippet { kind, source, source_name, project, page, title, heading, text, tokens, why, score, tier, local_only }

// Lower level, if preferred:
mn_wiki::search::cross_context(&hub, query, &View::ai(Some(root), cloud), budget, &allow)
mn_wiki::Hub::new(registry)  // all enabled sources, link graph; hub.refresh() re-reads changed files
```

Other modules: `links` (span-aware parser, `splice`), `page`, `source`,
`registry`, `hub` (resolution, access), `checks`, `rename` (plan/apply,
promote), `index` (index pages, TOC, templates, create), `graph`, `search`,
`export`, `mdhtml` (Markdown → HTML for export), `gitsync`, `reader`, `zim`
(reader, `zim::html` sanitizer, `zim::writer` fixture builder), `tools`.

Feature `web-reader` (default) sends article HTML through
`mn_web::reader::read_page` (full text; mn-wiki shapes min/outline/section
itself so pages and articles behave the same). Without it a small built-in
HTML-to-text pass is used (`default-features = false`).

## Registering it (for the lead)

### Tauri commands (`src-tauri`)

`app.manage(mn_wiki::service::WikiService::new(&app_data_dir))`, then one
command per row, each a thin wrapper (run inside `spawn_blocking`; map
`mn_wiki::Error` with `to_string()`). Argument names are the Rust names;
Tauri maps them to the camelCase keys the frontend sends (`dry_run` ↔
`dryRun`, `out_dir` ↔ `outDir`).

| Command | Arguments | Returns | Service method |
| :--- | :--- | :--- | :--- |
| `wiki_sources` | `project: Option<String>` | `Vec<SourceHealth>` | `sources` |
| `wiki_discover` | `projects: Vec<String>` | `Result<Vec<Source>>` | `discover` |
| `wiki_add_source` | `source: NewSource` | `Result<Source>` | `add_source` |
| `wiki_remove_source` | `id: String` | `Result<Source>` | `remove_source` |
| `wiki_update_source` | `id: String, patch: SourcePatch` | `Result<Source>` | `update_source` |
| `wiki_refresh` | `source: Option<String>` | `Vec<SourceHealth>` | `refresh` |
| `wiki_include` | `project, source, page: String` | `Result<()>` | `include` |
| `wiki_exclude` | `project, source, page: String` | `Result<()>` | `exclude` |
| `wiki_includes` | `project: String` | `Vec<Include>` | `includes` |
| `wiki_tree` | `project: Option<String>` | `Vec<Tree>` | `tree` |
| `wiki_page` | `source, path: String, project: Option<String>` | `Result<PageView>` | `page` |
| `wiki_resolve_link` | `source, path, target: String, wiki: bool, project: Option<String>` | `Result<Resolved>` | `resolve_link` |
| `wiki_search` | `query: String, scope: Scope, project: Option<String>, limit: usize` | `Vec<Hit>` | `search` |
| `wiki_related` | `page: Option<PageRef>, title, text: String, project: Option<String>, budget: usize` | `Vec<Snippet>` | `related` |
| `wiki_context_preview` | `query: String, project: Option<String>, budget: usize, allow: Vec<String>, cloud: bool` | `Vec<Snippet>` | `cross_context` |
| `wiki_checks` | `source, project: Option<String>` | `Checks` | `checks` |
| `wiki_graph` | `filter: GraphFilter, project: Option<String>` | `Graph` | `graph` |
| `wiki_templates` | `project: Option<String>` | `Vec<TemplateInfo>` | `templates` |
| `wiki_create_page` | `source, title: String, template, folder: Option<String>, dry_run: bool` | `Result<Created>` | `create_page` |
| `wiki_rename_preview` | `req: RenameRequest` | `Result<Plan>` | `rename_preview` |
| `wiki_rename_apply` | `req: RenameRequest, fingerprint: String` | `Result<Applied>` | `rename_apply` |
| `wiki_promote_preview` | `req: PromoteRequest` | `Result<Plan>` | `promote_preview` |
| `wiki_promote_apply` | `req: PromoteRequest, fingerprint: String` | `Result<Applied>` | `promote_apply` |
| `wiki_index_page` | `source: String, kind: IndexKind, path: Option<String>, write: bool` | `Result<Generated>` | `index_page` |
| `wiki_insert_toc` | `source, path: String, write: bool` | `Result<Generated>` | `insert_toc` |
| `wiki_export_site` | `source, out_dir: String, project: Option<String>` | `Result<ExportReport>` | `export_site` |
| `wiki_git_status` | `source: String` | `Result<GitWikiStatus>` | `git_status` |
| `wiki_git_connect` | `dir, url: String, name: Option<String>` | `Result<Source>` | `git_connect(dir, url, name, ssh_key: None)` |
| `wiki_git_pull` | `source: String` | `Result<String>` | `git_pull(source, None)` |
| `wiki_git_push` | `source, message: String` | `Result<String>` | `git_push(source, message, None)` |
| `zim_info` | `source: String` | `Result<Info>` | `zim_info` |
| `zim_search` | `source, query: String, limit: usize` | `Result<Vec<TitleHit>>` | `zim_search` |
| `zim_article` | `source, path: String` (empty path = main page; a title works too) | `Result<ZimArticle>` | `zim_article` |
| `zim_markdown` | `source, path: String` | `Result<Generated>` | `zim_markdown` |

Example wrapper:

```rust
#[tauri::command]
pub async fn wiki_page(source: String, path: String, project: Option<String>, svc: State<'_, Arc<WikiService>>) -> CmdResult<PageView> {
    let svc = svc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || svc.page(&source, &path, project.as_deref()).map_err(|e| e.to_string())).await.map_err(err)?
}
```

The `ssh_key` parameters of the git methods accept a key from the app's key
vault if the lead wants to pass one; the commands above pass `None` (the
user's SSH agent and credential helpers still apply).

### Column (`state.svelte.ts`, `ColumnView.svelte`, `Launcher.svelte`)

```ts
// Column union
| { id: number; kind: "wiki"; tab?: string; source?: string; page?: string; action?: string; zim?: string; zimPath?: string }
```

```svelte
<!-- ColumnView.svelte -->
import WikiColumn from "./wiki/WikiColumn.svelte";
{:else if col.kind === "wiki"}
  <WikiColumn column={col} index={i} />
```

- Props: `column` (seeds the first view: `tab` one of `pages | search |
  graph | health | sources | offline | context`; `source` + `page` to open a
  page; `zim` + `zimPath` to open an article; `action` one of `rename |
  promote | new-page | toc | related`) and `index`.
- Add `"wiki"` to `openSingleton`'s kinds and `columnLabel` ("Wiki"), and a
  Launcher entry ("Wiki", "Project wikis, shared notes and offline archives").
- On mount the column calls `wiki_discover` with the open project and
  `app.recent`, so project wikis appear without setup.

### Command palette (`src/lib/wiki/commands.ts`, `WIKI_COMMANDS`)

Every `Ctrl+K` letter is taken, so these use free `Ctrl+Alt` chords.

| id | Title | Suggested key | Opens |
| :--- | :--- | :--- | :--- |
| `wiki.open` | Wiki: open | `Ctrl+Alt+W` | tab `pages` |
| `wiki.search` | Wiki: search across projects | `Ctrl+Shift+F` | tab `search` |
| `wiki.graph` | Wiki: graph view | `Ctrl+Alt+G` | tab `graph` |
| `wiki.health` | Wiki: health checks | `Ctrl+Alt+H` | tab `health` |
| `wiki.sources` | Wiki: sources | `Ctrl+Alt+S` | tab `sources` |
| `wiki.offline` | Wiki: offline archives (ZIM) | `Ctrl+Alt+O` | tab `offline` |
| `wiki.context` | Wiki: AI context sources for this project | `Ctrl+Alt+C` | tab `context` |
| `wiki.related` | Wiki: related across projects | `Ctrl+Alt+R` | `pages` + `action: "related"` |
| `wiki.new` | Wiki: new page from template | `Ctrl+Alt+N` | `action: "new-page"` |
| `wiki.rename` | Wiki: rename page and update links | `Shift+F2` | `action: "rename"` |
| `wiki.promote` | Wiki: promote page to a shared wiki | `Ctrl+Alt+P` | `action: "promote"` |
| `wiki.toc` | Wiki: insert table of contents | `Ctrl+Alt+I` | `action: "toc"` |

Inside the column: ←/→ switch tabs, ↑/↓/PageUp/PageDown move in lists and
search results, Enter opens, Shift+F2 renames the open page, Ctrl+Enter
applies a previewed rename, Esc closes dialogs; graph: Find + Enter, arrows
pan, +/- zoom, F fits, Enter opens the found page.

### AI tools (`mn_wiki::tools`)

`tools::specs()` returns name, description, safety (`read_only` /
`state_changing`) and JSON schema; `svc.tool(name, &args, project, cloud)`
runs one (or `tools::call(&mut hub, &ToolCtx, name, &args)`).

| Tool | Safety | Arguments |
| :--- | :--- | :--- |
| `wiki_sources` | ReadOnly | — |
| `wiki_search` | ReadOnly | `query`, `scope` (`"project"` \| `"all"` \| `[source ids]`), `limit` |
| `wiki_page` | ReadOnly | `title`, `source?`, `mode` (`min` \| `outline` \| `section` \| `full`), `section?`, `max_tokens?` |
| `wiki_backlinks` | ReadOnly | `page`, `source?` |
| `wiki_broken_links` | ReadOnly | `source?` (default: the project's own wikis) |
| `zim_search` | ReadOnly | `archive`, `query`, `limit?` (title search only) |
| `zim_article` | ReadOnly | `archive`, `title`, `mode`, `section?`, `max_tokens?` |
| `wiki_create_page` | StateChanging | `title`, `source?`, `template?`, `folder?`, `dry_run` (default true) |
| `wiki_rename_page` | StateChanging | `from`, `to`, `source?`, `to_source?`, `dry_run` (default true), `fingerprint` (required to apply; from the dry run) |

The AI may write only to its own project's wikis and sources with
`allow_writes`; edits elsewhere are listed as blocked in the dry run.

## GitHub wiki sync

`mn-vcs` has no clone, so "Connect GitHub wiki" does `init` + `add_remote
origin` + fast-forward pull of `master` (then `main`) through `mn-vcs`, and
renames the local branch to match so pushes land where GitHub reads them.
Pull is `mn_vcs::remote::sync(Pull)`; push commits all changes
(`CommitScope::All`) and runs `sync(Push)`. Tested against a local bare
repository.

## ZIM support

Pure-Rust reader (`mn_wiki::zim`): header, MIME list, URL pointer list, title
order from the header list **or** `X/listing/titleOrdered/v1|v0` (newer
libzim files set the header title pointer to `u64::MAX`), directory entries,
redirects (loop-safe), main page (header or `W/mainPage`), metadata
(`M/Title` …), clusters: uncompressed (read in place), **zstd** (`ruzstd`,
pure Rust) and **xz** (own XZ container reader over `lzma-rust`'s LZMA2
decoder, pure Rust), normal and **extended** (64-bit offset) clusters.
zlib/bzip2 clusters (very old files) are reported as unsupported.

Safety: positional reads only, every offset and size bounds-checked, caps
(64 MB decompressed cluster, 48 MB blob, 16 KB strings, 64 MB XZ dictionary
cap tied to the output cap), an LRU of 8 decompressed clusters (≤ 160 MB),
decoders under `catch_unwind`. Tests mutate and truncate fixtures thousands of
times without a panic escaping. (`lzma-rust` itself panics on some corrupt
streams; those are caught, but the default panic hook still prints a line to
stderr.)

Search: titles only, case-insensitive (exact, prefix, substring) from an
in-memory lowercase table built on first search for archives up to 300,000
titles, otherwise a binary search over a few capitalisations. Xapian
full-text indexes are detected and reported ("title search only"), not read.
The MD5 checksum is not verified.

Display: articles go through a strict allowlist sanitizer (no scripts,
styles, event handlers, forms, frames, SVG, remote URLs; `id`s prefixed;
internal links become `data-zim` paths, external links `data-ext` and are
only copied; images inlined as `data:` URIs from the archive, ≤ 2 MB each,
≤ 12 MB per page). JavaScript-driven pages render static. For AI use the HTML
goes through mn-web's page reader.

Verified against `wikipedia_en_knots_maxi_2026-10.zim` (14 MB, libzim 6.3,
5,399 entries, zstd + uncompressed clusters, no header title list, Xapian
index present): opens, main page `C/index`, title search ~76 µs after a 2 ms
table build (release), "Reef knot" outline/min text through the tools,
cross-context snippets. Run with
`MN_WIKI_ZIM=/path/file.zim cargo test -p mn-wiki -- --nocapture`.

## Limits

- Inline code spans spanning several lines, and links spanning lines, are not
  recognised (both are rare in wikis).
- Reference-style links cannot point into another wiki; a cross-wiki move
  leaves them with a warning. Markdown links that would cross wikis become
  qualified wiki links.
- Rename/move keeps a page's relative links working when its folder changes;
  attachments stay where they are (a cross-wiki move warns about them).
- Images in pages of other projects are not shown (the file API is scoped to
  the open project).
- The export renderer covers common Markdown (headings, lists, tasks, tables,
  quotes/callouts, code, emphasis, links, images, wiki links); app-specific
  rich fences render as code.
