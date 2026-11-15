# ADR 0006: Phase 8 AI scope: local servers instead of an embedded runtime, and what is cut

- **Status:** Accepted (2026-11-09), working under the instruction to continue through the roadmap phase by phase.
- **Scope:** `roadmap-detailed.md` Phase 8, §3.13.1–§3.13.8, §3.7.5.

## Decisions

1. **Local models run in an existing local server, not inside the app.** `mn-ai` talks to any OpenAI-compatible endpoint (Ollama, LM Studio, the `llama.cpp` server, vLLM, LocalAI) and to the Anthropic Messages API. Embedding `llama.cpp` in the process (GPU backends, layer offload slider, KV pre-warm) is not built. A crash or OOM in a model must not take the notebook down, and the servers above already handle GGUF/SafeTensors, quantizations and GPU offload. Revisit if ghost-text latency through a loopback server is measured and found too slow.
2. **LAN endpoints count as Local.** `classify_url` treats loopback, RFC 1918, link-local, ULA, `.local` and `.lan` hosts as `DestinationClass::Local`. A provider can be forced to Cloud (`force_cloud`), never to Local. Users who do not trust their LAN should mark such a provider `force_cloud`.
3. **The privacy firewall decides the destination class before the pool runs.** A payload containing local-only or ineligible items is sent as `Local`, so the pool never picks a cloud candidate for it, including during failover. Failover never happens after the first streamed token.
4. **No autonomous or unattended AI sessions.** The "Token Dump" overnight sprints in §3.7.5 are not built. Budget caps, the usage ledger and the 90% wrap-up warning are. This follows the no-unattended-actuation invariant and avoids spend nobody is watching.
5. **Model routing is rule-based.** The sub-5 ms ONNX difficulty classifier is not built. Tiers T1–T3 and `registry:<alias>` references resolve through the registry, and the user picks the model.
6. **Key isolation modes:** Argon2id passphrase only. FIDO2/YubiKey and the microVM/enclave daemon are not built (the latter is already Phase 13).
7. **MCP:** read-only tools first. State-changing tools (`flash_firmware_binary`) need per-session approval in the running app, and actuating tools are refused in unattended sessions. Power and SCPI tools wait for their Phase 10 drivers.

## Consequences

- Phase 8 checklist items for the embedded runtime, speculative decoding, the VRAM offloader, the ONNX router, FIDO2 and autonomous sprints stay unchecked, with this ADR as the reason.
- Nothing outside the AI column depends on `mn-ai`. With no provider configured, the app works as before.
