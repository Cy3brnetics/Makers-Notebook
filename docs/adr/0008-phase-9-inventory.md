# ADR 0008: Phase 9 inventory: one stockroom per user, ledger-backed stock, what is cut

- **Status:** Accepted (2026-11-12).
- **Scope:** `roadmap-detailed.md` Phase 9, §3.15, §4.2.5–§4.2.6.

## Decisions

1. **One stockroom per user, not per project.** The database is `<app data>/inventory/inventory.db`, because the same drawers serve every project and a per-project copy would double-count stock. A project can opt into its own database with `"inventory": {"database": "project"}` (`.maker/inventory.db`), for example a shared lab repo. The spec's `.maker/inventory.db` default is kept as that option.
2. **Stock lives in lots; every change goes through an append-only ledger in the same transaction**, so `sum(ledger) == sum(lots)` per part (`Inventory::verify_ledger`). Consumption is FIFO by receipt date; cost is the quantity-weighted average of on-hand lots that carry a cost, else the part's list cost. Unknown costs are reported, never assumed to be zero.
3. **Builds are records, not a project status field.** `planned -> prototype` reserves (reservations keyed per build, so two builds of the same BOM can coexist); `-> built` consumes all lines or none. Short stock is refused unless the user confirms a forced build, which drives stock negative visibly.
4. **BOM syntax:** `@part-sku(SKU)` with `x4`, `×4`, `*4` or `@part-sku(SKU, 4)`; `@bom(path)` for sub-assemblies; `[variant:name]` on a line. CSV BOMs use `sku`/`mpn`, `qty`, `variant`, `ref`. Every reference in a BOM note counts.
5. **Alternatives never guess pinouts.** Passives match on value, package and no-worse ratings; fasteners on thread and length; ICs and modules only within a `pin_group` the user declares.
6. **Barcodes are parsed as text.** ISO/IEC 15434 DataMatrix (DigiKey, Mouser) and the LCSC QR payload, from a keyboard-wedge USB/Bluetooth scanner. Camera image decoding is not built.
7. **Webhook secrets are stored in the inventory database** (app data dir, not the project), shown redacted. The inventory database is not encrypted; it holds no credentials other than these HMAC secrets.
8. **MSL:** exposure accumulates while a bag is open, pauses when resealed, resets on a logged bake. The J-STD-033 short-exposure reset rules are not modelled.

## Not built (Phase 9 items left open)

Live sourcing feeds (Octopart/Nexar: needs API keys and terms review), the inbound webhook listener and REST/WebSocket API, Pick-to-Light LED bridge (WLED), the USB counting-scale serial bridge (the counting maths is built), Spoolman sync, NFC reader drivers (tag UIDs can be entered or typed by a reader), AMS slot sync from the printer, `gflabel` 3D labels (SVG labels are built), camera scanning, InvenTree sync and the PartKeepr importer.
