# ADR 0002: Config engine preserves later-phase sections

- **Status:** Accepted (2026-11-06)

## Decision

`.maker/config.json` is read into typed structs for the v0.1 fields only. Every other top-level key, and every unknown key inside `build` and `serial`, is kept in an `extra` map and written back on save. The `ai` section is validated for one rule only: `ai.pool.allow_subscription_rotation` must be `false` (`roadmap-detailed.md` §3.13.5).

## Why

A project file created with a later version must not lose its `ai` or `cad` sections when a v0.1 build saves a settings change. Silent deletion would break the "plain files are the source of truth" invariant (`prompt.md` §2.2).

## Alternatives

- **Reject unknown keys.** Rejected: it breaks forward compatibility.
- **Keep the whole file as raw JSON.** Rejected: validation and migrations need typed fields.
