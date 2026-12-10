# mn-guard

A deterministic guard between the app and the AI model. Hard-coded tables and
regexes only: no model calls, no network, no async.

```
user / files / tools / web / plugins ──inbound()──▶ model ──outbound_text()──▶ user
                                                      └──check_tool_call()──▶ tools
```

## Stages

**`inbound(text, source, settings)`** — everything sent to a model.

| Step | User, History | ProjectFile | Untrusted (tool, web, download, plugin, image text, metadata) |
|---|---|---|---|
| Hidden chars, ANSI, controls | yes (if `strip_hidden`) | yes (if `strip_hidden`) | always |
| Collapse whitespace runs | yes | no (keeps exact-match edits working) | yes |
| Flag hidden-CSS / HTML-comment instructions | – | yes | yes |
| Strip `<script>`, `<style>`, comments, `on*=` | – | – | web, download, plugin, image text, metadata |
| Defang template tokens + `<<<DATA` markers | – | yes | yes |
| Defang `System:` / `### Instruction` lines | – | – | yes |
| Redact secrets (mn-privacy) | yes | yes | yes |
| Injection heuristics | – | yes (High → tainted) | yes |
| Block on High injection (`block_on_injection`) | never | never | yes |
| Size cap (head + tail kept) | – | yes | yes |
| `<<<DATA id=NONCE …>>>` envelope | never | never | yes |

Append `SYSTEM_RULES` to the system prompt so the model knows what the
envelope means. Nonces are keyed with a process-random seed (`set_seed` for tests).

**`outbound_text(text, turn, settings)`** — the whole reply. Plain replies are
returned byte-identical. Risky links/images/bare URLs become inline code,
secrets are redacted, hidden chars stripped, fake turns defanged. Code blocks
are left alone (except secrets and the canary).

**`check_tool_call(call, turn, settings)`** — rate limits, taint approval,
path / URL / secret checks on every string argument, shell args through
**`classify_shell`**. Strictest verdict wins: Deny > RequireApproval > Allow.

**`TurnState`** — one per user message: taint sources, call counts, hosts and
URLs seen inbound (links to them are fine), hashes of secrets seen (raw,
base64, hex, percent-encoded), and the canary.

**Canary** — `canary()` makes a random token; put `canary_line(&token)` in the
system prompt and call `turn.set_canary(&token)`. If it shows up in a reply or
tool args (raw, spaced out, any case, base64) → `leak.canary`.

**SVG** — `sanitize_svg(svg)` returns SVG safe to render/edit; `svg_text(svg)`
pulls `<text>`/`<title>`/`<desc>`/`<metadata>`/comments out for `inbound` as
`Source::ImageText` or `Source::Metadata`.

## Rule ids

| Rule | Severity | Where |
|---|---|---|
| `hidden.zero_width`, `hidden.control`, `hidden.whitespace` | Info | inbound, outbound |
| `hidden.bidi`, `hidden.ansi`, `hidden.variation` | Warn | inbound, outbound |
| `hidden.tag` (decoded text in detail) | High if ≥ 4 chars decode, else Warn | inbound, outbound |
| `template.token`, `template.role_line` | Warn | inbound |
| `template.envelope` | High | inbound |
| `html.script`, `html.event_handler` | Warn | inbound |
| `html.style`, `html.comment` | Info | inbound |
| `inject.ignore_previous` | High (one weak form Warn) | inbound |
| `inject.new_instructions`, `inject.reveal_prompt`, `inject.hide_from_user`, `inject.encode_send`, `inject.html_comment` | High | inbound |
| `inject.role_change`, `inject.tool_use`, `inject.exfil`, `inject.md_image`, `inject.data_uri`, `inject.hidden_css` | Warn or High | inbound |
| `inject.system_prompt`, `inject.address_ai` | Warn | inbound |
| `secret.redacted`, `secret.found` | Warn inbound, High outbound | inbound, outbound |
| `size.cut` | Info | inbound |
| `exfil.url` | High | outbound, tool |
| `output.fake_turn` | High (template/envelope), Warn (`User:` line) | outbound |
| `leak.canary` | High | outbound, tool |
| `limit.turn`, `limit.tool` | High (Deny) | tool |
| `taint.approval` | Warn (approval) | tool |
| `path.traversal`, `path.sensitive` | High (Deny) | tool |
| `path.outside` | Warn (approval) | tool |
| `secret.in_args` | High (Deny) / Warn (approval) | tool |
| `shell.rm_root`, `shell.chmod_root`, `shell.mkfs`, `shell.dd_device`, `shell.device_write`, `shell.fork_bomb`, `shell.power`, `shell.pipe_to_shell`, `shell.decode_to_shell`, `shell.reverse_shell`, `shell.privilege`, `shell.credentials`, `shell.profile_write`, `shell.system_write`, `shell.cron`, `shell.custom` | High (Deny) | shell |
| `shell.flash`, `shell.force_push`, `shell.git_push`, `shell.network`, `shell.install`, `shell.delete`, `shell.kill`, `shell.service`, `shell.inline_code`, `shell.env_file`, `shell.obfuscated` | Warn (approval) | shell |
| `shell.custom_invalid` | Info | shell |
| `svg.script`, `svg.event_handler` | High | sanitize_svg |
| `svg.external_ref`, `svg.data_uri`, `svg.doctype`, `svg.entity`, `svg.processing_instruction` | Warn | sanitize_svg |
| `svg.comment` | Info | sanitize_svg |
