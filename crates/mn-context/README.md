# mn-context

Adaptive smart context for AI chat, aimed at small local models (2B–9B
parameters, 4k–16k windows); it works for large cloud models too. Pure Rust,
deterministic: no model calls, no network, no async.

- `Engine::plan(inputs, policy, budget) -> Pack` picks and sizes project
  information for one turn, within `budget.available()`.
- `compact_history(messages, budget_tokens)` fits the chat history.
- `select_tools(query, intent, tools, budget, core)` narrows the tool list.
- `squeeze` shrinks text without losing anything (or elides by reference).

## Size classes

| class  | window | squeeze level | tools | relevant files | tree |
|--------|--------|---------------|-------|----------------|------|
| Tiny   | ≤ 4k   | Aggressive    | 6     | 3 (+3)         | top level, with counts |
| Small  | ≤ 8k   | Balanced      | 10    | 5 (+5)         | 2 levels, 40 entries |
| Medium | ≤ 32k  | Light         | 20    | 10 (+10), outlines of the next 6 | 3 levels |
| Large  | > 32k  | Off           | all   | 16 (+16), outlines | 4 levels |

`Budget::for_window(n)` reserves space for the reply, the system prompt and
the tool schemas by class; `available()` is what is left for the pack.

## How `plan` scores

1. **Brief** (always): project name and type from `.maker/config.json`,
   toolchains (PlatformIO envs and boards, sketches, OpenSCAD, KiCad, CMake,
   Cargo, npm), README heading and first paragraph. At most 120 tokens on
   Tiny, 400 on Large.
2. **Selection**: verbatim, first.
3. **Focus**: the whole file if it fits in 40% of the budget (unsaved editor
   text wins over the disk). If not, a window around the cursor, snapped to
   the largest enclosing function, module or section that fits and grown by
   whole neighbours, plus an outline of the rest.
4. **Relevant files**: the query (plus the last three earlier queries, at
   lower weight; more weight when the new query is a short follow-up) is
   tokenised, stop-words dropped, identifiers split on camelCase/snake_case,
   lightly stemmed, and expanded with a maker synonym table (servo/pwm,
   i2c/wire/sda/scl, led/neopixel/ws2812, enclosure/box/case/lid, …). Files
   get a BM25 score over the body, with extra weight for terms in the path
   (+2.5) or in symbol names and headings (+1.2). Boosts: intent affinity
   (Cad→`.scad`, Code→`src/`, Notes→`.md`, Electronics→KiCad/BOM/wiring),
   open in the editor, linked from the focused file (`#include`,
   `include <…>`, `use`, `mod`, imports, `[[wiki links]]`, one hop), same
   folder or extension as the focus, edited recently, has open tasks (for
   "what's left to do"). Small files go whole; others as snippets (windows
   around the best-matching lines, snapped to the enclosing symbol, with line
   numbers); with no hits, an outline.
5. **Outlines** of the next files (Medium and up), **open tasks** (matching
   the query, or the top few for Notes/General questions), **today's daily
   note** (`notes/daily/YYYY-MM-DD.md`), **recent edits** by mtime (Medium and
   up, or Git questions; git itself is not read), and a **folder tree**.

The brief, selection and focus go in first. Everything else is added in
order of `score / (tokens + 80)`; an item that does not fit is rebuilt
smaller if it can be. Whatever is left out is listed in `Pack.dropped` with
the reason: `budget`, `privacy policy`, `local-only`, `binary`, `too large`,
`already sent`. The final render is checked with
`mn_privacy::estimate_tokens` and trimmed if needed.

Every path goes through `Policy::permits`. Local-only files go only when
`Inputs.local_destination` is set. `#encrypted` notes, binaries, files over
1 MB, dot-folders (`.git`, `.maker`, `.pio`), `node_modules`, `target` and
`build` are never read for the pack.

The scan is cached in the `Engine`. The tree is re-stated at most every two
seconds, and per-file terms and symbols are recomputed only when a file's
size or mtime changes. Call `invalidate(Some(path))` on save and
`invalidate(None)` after big changes. On 2,000 files (release build): cold
~70 ms, warm ~6 ms, warm with re-stat ~10 ms.

## Squeeze

- **Light**: trailing whitespace, runs of blank lines, run-length markers
  for repeated lines (`line ⟨×37⟩`), JSON minified, ANSI codes stripped,
  HTML turned into text (links and images kept), typographic quotes turned
  into ASCII in prose.
- **Balanced**: adds `§n` aliases for long strings repeated three times or
  more, with a legend on top, used only when they save tokens. Never used
  for code or JSON.
- **Aggressive**: the level to pair with a `max_tokens` cap. At any level, a
  cap the encodings cannot meet is met by elision by reference: a span is
  replaced by `⟦lines a–b of path elided · read_file_lines⟧`,
  or `⟦stash:ID lines a–b elided · read_stash⟧` when a `SpanStore` is given.
  Lines matching `keep_terms` (and, in logs, error/warning lines) are elided
  last.

`unsqueeze(squeeze(x).text) == normalise(x)` whenever nothing was elided.
`normalise` differs from the input only in whitespace that carries no
meaning; it never touches indentation, string literals or fenced code.
`reply_rules` teaches the model the same conventions, `expand_reply` expands
any aliases it reused, and `is_looping`/`trim_loop` catch runaway repetition.

Examples: `cargo run --release -p mn-context --example plan -- ROOT "query" 8192 path:line`
and `cargo run -p mn-context --example squeeze_report [FILES]`.
