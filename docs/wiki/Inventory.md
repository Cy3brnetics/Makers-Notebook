# Inventory

**Inventory** (`Ctrl+K Y`) is your stockroom for components, fasteners, raw stock and filament spools. There is **one stockroom per user**, shared by every project, because the same drawers serve all of them.

## Parts and stock

- **Parts:** SKU, manufacturer part number, category, parameters, datasheet, location (bin).
- **Lots:** stock lives in lots. Every change goes through an append-only **ledger** in the same transaction, so the totals always add up, and consumption is first-in, first-out.
- **Moisture-sensitive parts:** exposure timers (MSL) pause when a bag is resealed and reset on a logged bake.
- **Alternatives:** suggested without guessing pinouts. Passives match on value, package and ratings; ICs and modules only within groups you declare.

## BOMs and builds

A project's BOM can be a CSV (`sku`/`mpn`, `qty`, `ref`, `variant`) or Markdown with `@part-sku(SKU) x4` and `@bom(path)` for sub-assemblies.

- **"Can I build N?"** shows shortages per line.
- **Builds:** moving a build from planned to prototype **reserves** the parts; marking it built **consumes** all of them or none.

## Receiving and sourcing

- **Barcodes:** DigiKey/Mouser DataMatrix and LCSC QR, from a USB scanner, a photo or the webcam (decoded on this computer).
- **Prices:** Mouser and Octopart (Nexar), using your own API keys.
- **Integrations:** Spoolman spool import and filament deduction after prints, InvenTree pull/push, and PartKeepr CSV import.
- **On the bench:** WLED **pick-to-light** lights the bins holding a part; counting scales read over serial; NFC tags.
- **Local API:** REST/WebSocket with signed webhooks, for your own scripts.

In **Connections → InvenTree**, select **New site** and enter its address and API token. **Pull parts** imports that site's inventory. Repeating a pull reports count differences and preserves local lots. **Push counts** sends local quantities to the selected site for linked parts with one remote stock item. Sites can reuse both part numbers and remote record IDs. After upgrading a single-site stockroom, pull from its original site once to reconnect existing links.
