# mn-tune

Hard-coded tricks for getting the most out of small local models (Qwen 3.5 2B/9B, Gemma 4, Llama 3.x, ...) served by llama.cpp's `llama-server`. Everything here is pure Rust: no model calls, no network, no async. The caller does the I/O. The only files it touches are the two small stores (`fewshot`, `scorecard`), at paths the caller passes in.

## grammar (+ gbnf)

`tool_call_gbnf(tools, style, allow_text)` builds a llama.cpp GBNF grammar. The output can be free text, or a tool call for exactly the tools offered, written in Hermes/Qwen `<tool_call>{…}</tool_call>` style, Mistral `[TOOL_CALLS][…]` style or as plain JSON. Each tool's arguments must follow its JSON schema: objects, required keys, enum/const, string, integer, number, boolean, null, arrays, anyOf/oneOf, nested to any depth. Keywords it does not handle fall back to a generic JSON value. Object keys come in alphabetical order, which is the same order the canonical tool JSON shows the model. `json_schema_gbnf` and `plan_outline_gbnf` cover structured extraction and short numbered plans. llama-server refuses a request that has both a custom `grammar` and native `tools`. So in grammar mode, describe the tools in the prompt (`layout::Parts::inline_tools`) and parse the reply with `parse_tool_calls`. That parser also handles code fences, single quotes, trailing commas, unquoted keys, Python literals, unclosed strings and braces, a missing closing tag, `parameters` in place of `arguments`, string-encoded arguments and the OpenAI `function` wrapper, and it reports every repair it made. `repair_args` brings parsed arguments in line with the schema: it turns numeric strings into numbers, wraps a lone value in an array, drops unknown keys, renames near-miss keys, matches enum values loosely and fills defaults. Anything it cannot fix is reported so it can go back to the model. `gbnf` is a small GBNF parser, checker and matcher. It checks that every rule is defined, that there is a root, that nothing is left-recursive and that escapes are valid. The tests use it to check that sample strings are accepted or rejected.

## profile

`profile_for(model_name, gguf_hint)` maps a GGUF file name, alias or architecture hint to a family profile. The profile holds a llama.cpp template name to fall back on, the vendor-recommended sampling settings, extra stop strings, how the model thinks (none, optional or always), its tool-call style, whether its own template handles native tools, and a cap on how many tools to offer. Covered: Qwen 2.5/3/3.5/3.6 and their coder variants, Gemma 3/4, Llama 3.x, Phi-3/4, Mistral/Nemo, DeepSeek-R1 distills, SmolLM, Granite and gpt-oss, plus a cautious default. `sampling_for(task)` keeps the vendor values for chat. It runs code cooler and runs tool use and extraction close to greedy, with no presence penalty. Any value that is a guess is marked as such in `notes`.

## layout

`build(parts)` puts the prompt together so the byte-stable prefix is as long as possible: system rules and guard rules, then tools (sorted, canonical JSON), then the project brief and pinned context, all in one system message. History comes next. Volatile context is folded into the final user message. The result includes a `prefix_hash` over the static parts and token estimates. `diff_prefix(prev, next)` tells you how many tokens llama-server can reuse from its KV cache, which part broke the prefix, and gives a warning when the break is in a static part. `volatile_warnings` flags timestamps, clock times and UUIDs that end up in the prefix. `llama_extra_body(profile, task, grammar, slot)` builds the extra request fields: `cache_prompt`, `id_slot`, `grammar`, sampling, `stop`, `n_predict` and `chat_template_kwargs.enable_thinking=false` when a grammar is sent to a model whose thinking is optional.

## edits

The model writes `path` + `<<<<<<< SEARCH` / `=======` / `>>>>>>> REPLACE` blocks instead of reprinting whole files. Put `EDIT_RULES` in the prompt. `parse_blocks` copes with code fences, CRLF, 5–9 marker characters, a missing REPLACE marker, and a missing path (it reuses the last one). `apply` tries matches from strictest to loosest: exact, then whitespace-insensitive, then indentation-shifted (it re-indents the replacement to match), then a bounded fuzzy line match (at least 0.9 similar and unique). It reports which one matched. An empty SEARCH creates the file or appends to it. When the text is missing or matches more than once, the error carries the candidate line numbers and the closest region, and `EditError::feedback` turns that into retry text. `unified_summary` produces a compact diff for the UI.

## router

`route(query, has_focus, tools)` sorts a query into Chat, Code, ToolUse, Extract or Plan, and rates it Easy, Medium or Hard. It uses keyword tables, length, the number of sub-asks (questions, joins, numbered lists, lists after a colon) and verb strength. From that it decides whether a plan is needed and which tier to suggest (Tiny, Small or Large; never Cloud). Some queries can run without a model, when a matching tool is offered: arithmetic (a small calculator that knows SI prefixes and V/A/Ω/W/F/H/Hz units, e.g. `3.3V / 220 ohm` → `0.015 A (15 mA)`), `open <path>` and `search <terms>`. `escalate(route, failure, allow_cloud)` moves one tier up. It never escalates on a timeout, and never goes to Cloud unless `allow_cloud` is set.

## retry

`Loop` is a pure state machine for edit → check → retry. `on_edit_applied` returns `RunCheck(name)`. `on_check_result(output, ok)` returns the next check, `Done`, `Retry { feedback, escalate }` or `GiveUp { summary }`. Feedback contains only the error lines, each with one line of context, deduplicated and capped by tokens. When the same errors come back twice, it sets the escalate hint. After three times, or once `max_attempts` is reached, it gives up. `extract_errors` reads gcc, clang, arduino-cli, PlatformIO and ld output, plus rustc (two-line `-->` locations), OpenSCAD `ERROR/WARNING ... in file X, line N`, and Python tracebacks, falling back to lines that look like errors.

## cache

`ResultCache` holds results of read-only tools, keyed by tool name and canonical arguments. Entries expire after a TTL. Size is bounded in bytes, with LRU eviction. A call to any tool that is not read-only clears the cache. `invalidate_paths` drops entries that read a changed file, or anything under a changed directory. Entries recorded without paths are always dropped, because they could depend on anything. `stats()` reports hits, misses, evictions and invalidations.

## fewshot

`ExampleStore` keeps past tool-use turns in a JSONL file. `pick(query, tools_offered, k, budget_tokens)` returns successful examples whose tools are all still offered, ranked by word-overlap similarity plus a small recency bonus, with duplicate queries and duplicate call patterns removed, within a token budget. `render` writes them in the model's call style. When the file goes over its size cap it rotates to `<path>.1` and keeps the newest successful examples. **Pass queries that have already been redacted.** The store writes plain text. As a last line of defence, it refuses anything that looks like a credential.

## scorecard

`Scorecard` keeps per-model, per-tool outcome counts (Ok, InvalidArgs, UnknownTool, Refused, Repaired, Loop) in a JSON file. The counts decay over time with a 7-day half-life. `advice(model)` lists tools to hide (more than half failing over at least 6 tries), tools whose schemas should be simplified, whether to force a grammar, whether to lower the temperature, and summary lines for the UI. Tools the model invented are reported but never hidden.

## spec

`draft_pair(main, candidates, vram_free_mb)` picks a draft model for speculative decoding. The draft must share the main model's tokenizer family, have at most a third of its parameters, and both models plus headroom must fit in free VRAM. Among the drafts that qualify, it prefers one about a tenth the size of the main model. It returns the llama-server flags (`--spec-type draft-simple --spec-draft-model … --spec-draft-n-max 16 --spec-draft-n-min 1 --spec-draft-p-min 0.75 --spec-draft-ngl all`). `draft_pair_explain` returns the reason when no draft qualifies. These flag names were checked against the bundled b12503 `llama-server --help`. In that build, the older `--draft-max/--draft-min` flags have been removed.
