# AI (optional)

AI is **off until you configure it**, and nothing else in the app depends on it. Calculations, builds, parsing, inventory and geometry are all ordinary code.

## Providers

**Settings → AI** adds providers:
- **Local:** any OpenAI-compatible server (Ollama, LM Studio, the llama.cpp server, vLLM, LocalAI). Addresses on your LAN count as local.
- **Cloud:** with **your own API keys** (Anthropic, OpenAI-compatible services). Keys go in the OS keychain, never the project.

Several keys can be pooled with automatic failover when one hits a rate limit. Consumer subscription logins are never pooled. Budgets and a usage ledger cap spending.

## Privacy firewall

Before anything leaves your computer, the firewall checks each item. Encrypted notes, secret files and paths you mark local-only are never sent to a cloud model. A payload that contains them goes to a local model or not at all. The **payload inspector** shows exactly what would be sent.

## What it can do

- **Chat** (`Ctrl+K A`): attach files or selections (**Ask AI** in the editor) and switch models mid-conversation.
- **Ghost text:** inline completions from the model you pick. **Standby** (`Ctrl+K I`) stops all background AI: no timers, no requests.
- **Summaries and tags** for files, kept in `.maker/ai/meta/`.
- **Proposed edits** go to a **sandbox** and appear as a diff you merge or reject. Files are never changed behind your back.
- **Simple questions** (Ohm's law, unit conversions, resistor colours…) are answered by built-in calculators without calling a model.

## Tools for AI agents (MCP)

The app has an MCP gateway, so agents can read the project, search, query inventory, read meters or take a SCPI measurement:
- **read-only tools** can be pre-approved;
- **state-changing tools** need your approval in the running app;
- **tools that move hardware** (a power supply's output, for example) also need a declared safety profile with limits, and are **refused** in unattended sessions.

See [Safety](Safety.md). Background: [ADR 0006](../adr/0006-phase-8-ai-scope.md) and [ADR 0007](../adr/0007-phase-8f-assist.md).
