# Roadmap and Prompt Audit (2026-11-05)

**Scope:** `prompt.md`, `roadmap.md`, `roadmap-detailed.md`, `speed-optimizations-roadmap.md`, `ui-ux-roadmap.md`, `README.md`, `CHANGELOG.md`.
**Method:** full read of every file; grep verification of each cross-document claim; web searches for the external facts the plan relies on; two independent reviews from other models (Gemini 4 Argon via Antigravity, Claude Opus 5.5). Both reviewers reached the same main conclusions as this audit.

---

## Verdict

- **The core architecture is coherent.** The layer model, the "hard logic first, AI as tool client" rule, the multi-VCS routing idea and the privacy firewall are sound design, and the risk register (§2.5) is the strongest part of the set.
- **The project as written is not feasible for a 1–2 person team.** The 208-feature catalog is at least eight products (IDE, CAD/EDA, seven-engine VCS client, ERP/WMS, hardware reverse-engineering bench, AI orchestrator, notebook/automation platform, deduplicating encrypted VHDX filesystem). Phase 1 alone has about 17 checklist items, several of them products in their own right.
- **A reduced v0.1 MVP is feasible** (desktop, column strip, CodeMirror 6, Arduino compile/upload, serial monitor). Both reviewers estimated roughly 3–6 months for an experienced developer. The MVP cut is now written into `roadmap-detailed.md` §5.0.
- **Several claims are not supportable as written.** The "empirical benchmarks" have no source and the project has no code to measure. Some arithmetic is wrong. Two AI-account and threat-model claims overreach. These are now labelled or corrected.

---

## Findings and status

| # | Severity | Finding | Where | Status |
|---|---|---|---|---|
| 1 | Critical | Scope exceeds any small team; v0.1 included Phase 1 items that are products (SQLCipher cache, backup manager, encrypted notes, CI benchmark harness). | roadmap §4, detailed §5.0 | **Fixed:** MVP cut written into §5.0; encrypted cache and note encryption moved to Phases 7/8. Feature catalog itself not trimmed (see open decisions). |
| 2 | Critical | "Real Empirical Benchmarks" presented as verified, with no sources and no code to measure them. | speed §3, §8, CHANGELOG | **Fixed:** section retitled as unmeasured targets with a banner; §8 retitled. Not yet replaced with measured data. |
| 3 | Critical | Consumer-subscription account pooling with round-robin and mid-stream failover. Conflicts with provider terms (see external facts). | prompt §4.10, roadmap #121, detailed §3.13.5, §4.2.2 | **Fixed:** API keys and local endpoints only; subscription rotation and OAuth reuse removed. |
| 4 | Critical | Phase dependency violations: Phase 2 calendar triggers ran compile (Phase 5), SCPI (Phase 10), VCS (Phase 6) and AI budget (Phase 8) actions. v0.1 promised "Git status" but Git arrives in Phase 6. | detailed §5.0, Phase 2; roadmap §4 | **Fixed:** triggers enabled per target as it ships; read-only git status added to Phase 1. |
| 5 | High | Layer numbering contradicted itself across files (prompt: L0 = hard logic; detailed §2.6: L0 = OS; changelog: "three-layer"); "Level" also used for model tiers. | prompt, detailed §2.6, CHANGELOG | **Fixed:** detailed §2.6 layers adopted; model tiers renamed T0–T3 in the directive and noted in §2.6.1. Older "Level" text remains in places and reads as tiers. |
| 6 | High | Editor: Monaco and CodeMirror 6 both chosen in different files, and the ADR left open. | roadmap, detailed, UI, speed, prompt | **Fixed:** CodeMirror 6 decided everywhere. Monaco rejected for touch support. |
| 7 | High | UI framework: Svelte 5 vs React vs Solid, with a Svelte scaffold in the blueprint. | roadmap §5, prompt | **Fixed:** Svelte 5 decided. |
| 8 | High | Latency budget "keystroke to screen <8 ms" is below one 60 Hz frame (16.7 ms), so it cannot be measured as display output. | detailed §2.3, §7.1 | **Fixed:** redefined as input event to DOM commit. |
| 9 | High | Hard-coded cloud model names (Claude 3.7, GPT-4o, o3-mini, Gemini 2.0, DeepSeek R1) remain in many places, despite the R11 rule that forbids them. | roadmap, detailed, UI, README | **Fixed:** replaced with tier wording. R11 row keeps the names as examples. Local model examples (Qwen) remain. |
| 10 | High | Security overreach: "impenetrable" response vault and "anti-scraping" framing. Same-user malware can read decrypted memory. AES-256-XTS is unauthenticated. | detailed §3.13.3, roadmap #113 | **Fixed:** threat model scoped to at-rest and locked-state protection; XTS replaced by GCM (AEAD only). |
| 11 | High | Safety: software clamps presented as the guarantee for PSU/SCPI, unattended overnight sweeps and OBD-II DTC clearing while driving. | detailed §3.13.2, §3.7.4, §3.14.7 | **Fixed:** "no unattended actuation" rule added, hardware OVP/OCP required, Mode 04 blocked while moving. |
| 12 | High | Hotkey conflicts and overloads (see Open decisions). Three different panic-switch keys. | roadmap, detailed, UI | **Partly fixed:** vault panic unified to `Ctrl+Alt+Shift+Z`, plugin kill stays `Ctrl+Alt+Shift+K`. Other conflicts remain open. |
| 13 | Medium | Duplicate feature number 42, so the catalog had 209 entries while labelled 1–208. | roadmap §3.5–3.6 | **Fixed:** renumbered from 43 onward; catalog is 1–209 and every count updated. |
| 14 | Medium | Wrong cross-references: §3.13.7 cited for pooling (it is §3.13.5); §3.21.8 cited for the registry (it is §3.21.7). | prompt, changelog, speed, roadmap | **Fixed** in the live docs. |
| 15 | Medium | Write amplification given as 2.5–4× in some files and 2.8–3.8× in others. | prompt, roadmap, detailed, speed, changelog | **Open:** neither figure is sourced. Recommend deleting the numbers and stating the qualitative risk. |
| 16 | Medium | Arithmetic errors in the speed doc: "15–17× write throughput" (table gives about 700–1,700× vs default); "~1,200× search" (table gives about 800–1,800×); "under 9% AES penalty" (table gives 6.7–11.7%); "3.5–8× startup" (table gives 3.3–19×). | speed §3 | **Fixed:** recomputed and labelled. |
| 17 | Medium | Unverified crate claims: `oxrok-decode` (not an established crate) and `packetry` (a USB analyser, not an I2C/SPI/CAN decoder). | detailed §3.14.3 | **Fixed:** removed; decoders stated as in-house, with verification required. |
| 18 | Medium | Speed doc schedule uses "Phase 1–5 (Weeks 1–20)" with different content from the detailed phases. | speed §7 | **Fixed:** renamed to indicative workstreams S1–S5 with no commitments. |
| 19 | Medium | Vault (§3.4.6) assumes pure-Rust ext4/exFAT parsing inside a dynamic VHDX with custom dedup blocks. Reviewers judged it a product in itself and not a standard format. | detailed §3.4.6, §4.2.14–15 | **Open:** kept as Post-1.0 (Phase 13) and labelled. Recommend a chunked archive (restic/borg-style) or `.tar.zst` + SQLite index instead. |
| 20 | Medium | Subscription products listed as API providers ("Claude Code", "Codex", "Antigravity") in the chat hub. | detailed §3.13.4, roadmap #118 | **Fixed:** cloud APIs only. |
| 21 | Low | Broken or absolute links: `file:///home/...` (35 in the directive, 4 in README, 1 in UI doc pointing outside the repo). | prompt, README, UI doc | **Fixed:** all relative; external design file reference removed. |
| 22 | Low | Misspelled filename `speed-opimazations-roadmap.md`. | repo-wide | **Fixed:** renamed to `speed-optimizations-roadmap.md` and all links updated. |
| 23 | Low | Misplaced bullets in the roadmap §2 ASCII diagram (AI templating and bench items sit in the notebook row). | roadmap §2 | **Open:** cosmetic; not re-laid out. |
| 24 | Low | Tagging `v0.1.0-alpha.0` for a spec-only repo. | CHANGELOG, prompt §7.2 | **Fixed:** entry relabelled "Spec baseline, not tagged"; prompt forbids tags until a runnable build exists. |
| 25 | Low | Unsourced figures: "~22,000 LOC saved", "saves ~40MB", "<80MB idle" vs "<60MB" vs "48MB", "<25 ms" search vs "3 ms P50". | speed §2, detailed §2.3, prompt §5 | **Open:** the speed banner covers them; reconcile when the CI harness produces numbers. |

---

## External facts checked (web search, 2026-11-05)

- **Tauri COOP/COEP:** set via `app.security.headers` in `tauri.conf.json` (Tauri 2.1+). The headers apply to built output, so the Vite dev server also needs them. The spec now says so.
- **WebGPU on Linux (WebKitGTK):** search could not confirm WebKitGTK WebGPU support in 2026. Chrome's Linux status is also reported inconsistently. R1 stays "unverified". The WebGL2 baseline decision does not depend on this.
- **Anthropic account terms:** secondary reports say an employee stated multiple Max accounts are not against the terms. Other reports say OAuth tokens from consumer plans used in third-party tools are not permitted. Anthropic's own terms page was not retrieved. Decision: the conservative rule (no consumer-subscription pooling or OAuth reuse) applies until the terms are read directly.
- **Octopart:** the API is now the Nexar Legacy API (Altium notice). APIv3 was disabled in 2022. Phase 9's "Octopart/FindChips" feed must target Nexar or a current distributor API. Verify before building.
- **OpenSCAD:** Manifold is the default backend in development snapshots (announced Aug 2025). No 2026 stable release was found, and threaded WASM support is still unverified (R5).

---

## Open decisions

These need your call. I did not make them, because each changes scope, policy or the user's experience.

1. **Team size and timeline.** The MVP cut assumes one or two developers. Confirm, or tell me the real capacity so I can size v0.2 and v1.0.
2. **Feature catalog.** Keep all 209 features as the long-range catalog (current state), or move everything after v1.0 into a separate "parking lot" file so the active spec is smaller?
3. **Keymap conflicts** (not yet resolved):
   - `Super+N` is used for the scratchpad, and `Super+1..9` for desktops, which is fine, but Super-key bindings are often taken by the desktop environment or compositor.
   - `Ctrl+B` is the branch switcher, and in Markdown it means bold.
   - `Ctrl+Shift+T`, `Ctrl+Shift+B`, `Ctrl+Shift+C`, `Ctrl+Shift+P`, `Ctrl+Shift+F` and `Ctrl+T` clash with browser shortcuts in the PWA.
   - `Ctrl+,` opens three studios (config, AI, model manager).
   - Proposal: a leader-key scheme for the less common panes, and fully remappable bindings.
4. **Cache encryption policy.** Proposed: the search index stays plaintext until the vault ships in Phase 8, and `#encrypted` notes are never indexed. Confirm, or name the threat you want the index protected against earlier.
5. **Consumer subscriptions.** Decided: not supported as credentials. Confirm, or ask me to re-check the current Anthropic and OpenAI terms and reopen it as opt-in.
6. **Licensing.** Decide the app's license and the sigrok approach (sidecar vs native decoders only). Both affect Phase 10. Counsel review is required.
7. **Vault architecture (§3.4.6).** Keep the custom VHDX design (Post-1.0), or replace it with a standard chunked archive plus SQLite index?
8. **Commit.** The changes are uncommitted in the working tree. Say whether to commit them, and under which message.

---

## What changed in this pass

- `prompt.md`: rewritten. Scope-first, one layer naming, decided stack, API-key-only AI rules, relative links, no tagging before a runnable build.
- `roadmap-detailed.md`: revision 2.2 notice; v0.1 MVP cut; Phase 1 and 8 moves; Phase 2 trigger gating; benchmark-latency redefinition; R10 and R14 rewritten; threat model and panic key; no-unattended-actuation rule; OBD-II Mode 04 gating; decoder claims removed; subscription schema field set to `const: false`; model names neutralised; dependency table row added; §3.4.6 marked Post-1.0.
- `roadmap.md`: CodeMirror 6 and Svelte 5 decisions; feature 42 duplicate fixed (catalog 1–209); feature 31 marked Post-1.0; account-pool feature rewritten (API keys only); Phase 1, 2, 7 and 8 items aligned; §5 and §6 tables updated; next steps rewritten.
- `speed-optimizations-roadmap.md` (renamed): §3 retitled and bannered as unmeasured; arithmetic corrected; §7 workstreams made indicative; `Super+N` corrected.
- `ui-ux-roadmap.md`: external file link removed; editor and model-name fixes; account-pool wording; selective note encryption moved to v0.3.
- `README.md`: status banner; model names neutralised; account-pool wording; relative links.
- `CHANGELOG.md`: release tag entry relabelled; audit entry added; benchmark wording corrected.
- `AUDIT.md`: this file.

Nothing in the feature catalog was deleted. Items 15, 19, 23 and 25 are open, as listed above.
