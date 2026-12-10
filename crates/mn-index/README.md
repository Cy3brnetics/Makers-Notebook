# mn-index

Project symbol index and hybrid (keyword + embedding) search for Maker's Notebook.

The point is to let small local models answer "where is `setServo` defined" or "which pin is the
LED on" from a 20-token lookup instead of reading a 2,000-token file, and to find notes even when
the wording differs.

This is a pure library with no network code. Embeddings come through the `Embedder` trait, which the caller
implements, for example over llama-server `/v1/embeddings`.

## Usage

```rust
use mn_index::{default_index_path, Filter, Index, Policy, UpdateBudget};

let idx = Index::open(&default_index_path(root))?;            // <root>/.maker/cache/index.db (WAL)
let policy = Policy::from_ai_config(cfg.extra.get("ai"))?;     // mn-privacy
// background tick: bounded work per call, call again until `complete`
let s = idx.update(root, &policy, Some(&embedder), UpdateBudget::slice(200, 150, 64))?;
idx.update_file(root, "src/main.ino", &policy, Some(&embedder))?;   // on save

idx.definition("setServo")?;                  // Vec<Symbol>, definitions before prototypes
idx.symbols("servo", Some(SymKind::Pin), 5)?; // ranked name search
idx.references("setServo", 50)?;              // file:line + line text + enclosing function
idx.outline("src/main.ino")?;
idx.hybrid("motor gets hot", Some(&qvec), 8, Filter { exclude_local_only: true, ..Default::default() })?;
idx.answer_symbol_query("which pin is the LED on?");   // Some("LED_PIN = 2 (src/config.h:3: `#define LED_PIN 2`)")
```

## API

| Item | Notes |
|---|---|
| `Index::open(&Path)` | Creates the parent directory. The DB is a cache: if the schema version changes, the tables are dropped and rebuilt. |
| `update(root, &Policy, Option<&dyn Embedder>, UpdateBudget) -> UpdateStats` | Walks the tree, then re-reads files whose mtime or size changed and re-parses them only if the blake3 hash also changed. It removes deleted files and files the policy now denies. Last, it embeds chunks that have no vector yet. |
| `update_file(root, rel, &Policy, Option<&dyn Embedder>)` | Re-indexes one file. Removes the file instead if it is denied, missing, a symlink or inside a skipped directory. |
| `symbols(q, Option<SymKind>, limit)` | Match order: exact, then case-insensitive, then same identifier parts (`set_servo` = `setServo`), then case-sensitive prefix, then prefix, then part prefixes, then substring, then fuzzy (edit distance ≤ len/4, at most 3). |
| `definition(name)` | `Class::method` and `Class.method` narrow the match by container. Prototypes are returned only when no definition exists. |
| `references(name, limit)` | Word-boundary matches. Comments and strings are ignored in code. Definition and declaration lines are excluded. |
| `outline(rel)` | All symbols of a file in line order. |
| `semantic(&[f32], limit, Filter)` | Cosine similarity, brute force. Returns `Error::Dims` if the vector length is not the stored dims. |
| `keyword(q, limit, Filter)` | FTS5 BM25 over chunk title, text and identifier parts. *(addition)* |
| `hybrid(q, Option<&[f32]>, limit, Filter)` | Reciprocal rank fusion (k = 60) of keyword and semantic results. Keyword-only when there is no vector or no stored vectors. |
| `stats()` | Files, symbols, chunks, embedded chunks, model id, dims, DB and WAL bytes. |
| `clear_vectors()` | Call when the embedding model changes. `update` with a different `model_id` or dims returns `Error::ModelMismatch` and never mixes vectors. |
| `model()` | Stored `(model_id, dims)`. *(addition)* |
| `answer_symbol_query(q)` | Handles "where is X defined", "which/what pin is X (on)", "what calls X" / "where is X used", "what does X take" / "signature of X". |

Additions to the brief's structs:

- `Symbol` also has `value`, `decl_only` and `local_only`.
- `SymKind` also has `Tag` and `Part` (KiCad references).
- `Ref` is `{file, line, text, container, local_only}`.
- `UpdateBudget` also has `embed_batch` (texts per `embed` call, default 32).

If the embedder fails, `update` still returns `Ok`. The keyword index is updated, and the failure is reported in
`UpdateStats.embed_error`.

## Privacy

- **Denied paths:** `Policy::permits` is checked before any read. A denied path is never read or stored, and an
  existing entry is purged once the policy denies it.
- **Encrypted notes:** files tagged `#encrypted` (or armored) are recorded as skipped and never parsed.
- **Local-only files:** `Policy::is_local_only` is re-evaluated on every walk. Hits carry `local_only`, and
  `Filter.exclude_local_only` drops those files.
- **Symlinks:** symlinks are not followed.
- **Skipped directories:** these are the same as `mn-search` (`.git .jj .fossil .svn node_modules target build dist .cache .pio
  __pycache__`) plus `.maker/` at the project root.

## Schema (SQLite, WAL)

```
meta(key, value)                 schema, gen (generation counter), model_id, dims
files(id, path UNIQUE, mtime_ns, size, hash, lang, local_only, content)   content NULL = skipped
symbols(id, file_id, name, name_lc, norm, kind, line, end_line, signature, doc, container, value, decl_only)
chunks(id, file_id, start_line, end_line, title, text, hash)               hash = blake3(title \0 text)
vectors(hash PRIMARY KEY, vec BLOB)                                        little-endian f32, L2-normalised
chunks_fts  FTS5(title, text, terms) contentless, unicode61 tokenchars '_' rowid = chunks.id
```

- **Vector reuse:** vectors are keyed by chunk hash. Unchanged chunks, renamed files and duplicate text are never
  re-embedded. Orphan vectors are removed once a pass has no pending files.
- **Vector cache:** semantic search loads all vectors into one in-memory matrix per `Index`. The `gen` counter in
  `meta` invalidates it, so it also stays correct across connections.
- **Size limit:** this works up to about **50k chunks**. 384 dims × 50k = 77 MB RAM, and each query is a linear scan.
- **Quantisation:** there is no int8 quantisation yet.

## Chunking

- **Markdown:** one chunk per heading section, titled with the heading path (`Rover > Wiring > Power`). A section
  longer than about 300 tokens (1,200 chars) is split on paragraphs. A short last paragraph is repeated as overlap.
- **Code:** one chunk per top-level symbol (doc comment, signature and body), titled `Container::name`. Long bodies
  are windowed with a 3-line overlap. The code between symbols is chunked by paragraph and titled with the file name.
- **Other text:** chunked by paragraph.

## Languages and known misses

| Language | Extracted | Known misses |
|---|---|---|
| C/C++/`.ino`/`.h` | functions, prototypes (`decl_only`), `static inline`, `Class::method`, inline methods and constructors, classes, structs, unions, `typedef struct {} X`, enums and their members, namespaces, `#define` (function-like `Macro`, numeric/string `Const`, include guards skipped), `const`/`constexpr`/global variables, `Servo s(9)` objects. **Pins:** `#define LED_PIN 2`, `const int SERVO_PIN = 9`, `int ledPin = 13`, members of `enum Pins`. | K&R definitions, functions generated by macros (except the `ISR(x) {}` shape), `#if` branches (both are indexed), plain class fields (only const/static are kept), multiple declarators after the first, `operator` overloads are rough. |
| Python/MicroPython | `def` (methods get a container), `class`, module-level constants/vars, `Pin(…)` assignments including `self.x = Pin(…)`. Doc is the preceding comment, or else the docstring. | Nested functions inside function bodies, assignments in `if __name__` blocks. |
| OpenSCAD | `module`, `function`, top-level parameters (Customizer trailing comment used as doc). | Anything inside module bodies. |
| Rust | `fn`, struct/enum/union/type, trait (methods get a container), `impl` blocks (methods get a container), `mod`, `const`/`static` (pin heuristic), `macro_rules!`. | Items on the **same line** as their container's `{` (`mod a { fn b() {} }`), items inside fn bodies. |
| JS/TS | functions, arrow-function consts, classes and their methods (when `{` is on the same line), interfaces/types, enums, top-level `const`/`let`. | Methods with `{` on the next line, object-literal methods, `module.exports = …`, regex literals containing quotes. |
| Markdown | headings with their path, `- [ ]`/`- [x]` tasks, front-matter keys, tags from front matter and inline `#tags`. | Setext headings. Hex colours such as `#ff0000` read as tags. |
| TOML/INI | section names (`[env:esp32dev]` is found by `esp32dev`), keys (pin heuristic). | |
| JSON | top-level keys of files ≤ 64 KB. | |
| KiCad `.kicad_sch` | placed part references with value and lib id (`R1 = 22k (Device:R)`). Power symbols are skipped. | Nets, pins, hierarchical sheets. |
| txt/rst/yaml/csv/README | chunks only. | |

Limits: files over 2 MB, binary files (containing NUL) and `#encrypted` notes are recorded but not indexed. Each chunk
sends at most 2,000 chars to the embedder.

## Timings (this machine)

| Operation | Debug | Release |
|---|---|---|
| Index 500 generated C++ files (4,000 functions) | 352 ms | 83 ms |
| No-op update over 500 files | 12 ms | 2 ms |
| Semantic search, 5k × 384, cold (load matrix) | 74 ms | 20 ms |
| Semantic search, 5k × 384, warm | 28 ms | 1.4 ms |
| This repository (871 files, 13.8k symbols, 16.9k chunks) | — | 0.84 s, 66 MB DB+WAL |

Smoke-test any tree:
`MN_INDEX_SMOKE=/path cargo test -p mn-index --release smoke -- --ignored --nocapture`.
