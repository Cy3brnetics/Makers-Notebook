//! Hard-coded starter designs, built with the same ops the editor and the AI use.

use crate::design::Design;
use crate::ops::{apply_all, parse_ops};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize)]
pub struct Starter {
    pub id: String,
    /// website | webapp | app | device
    pub domain: String,
    pub title: String,
    pub about: String,
    pub design: Design,
}

fn build(name: &str, target: &str, ops: Value) -> Design {
    let mut d = Design::new(name);
    d.target = target.into();
    let ops = parse_ops(ops).unwrap_or_default();
    apply_all(d, ops).design
}

fn starter(id: &str, title: &str, about: &str, target: &str, ops: Value) -> Starter {
    let domain = match target {
        "website-static" => "website",
        "tauri-app" => "app",
        "esp32-arduino" | "micropython" | "lvgl" => "device",
        _ => "webapp",
    };
    Starter { id: id.into(), domain: domain.into(), title: title.into(), about: about.into(), design: build(title, target, ops) }
}

fn with_domain(mut s: Starter, domain: &str) -> Starter {
    s.domain = domain.into();
    s
}

pub fn starters() -> Vec<Starter> {
    let mut all = app_starters();
    all.extend(device_starters());
    all
}

fn app_starters() -> Vec<Starter> {
    vec![
        starter(
            "landing",
            "Landing page",
            "A marketing site: hero with a call to action, features, pricing, a testimonial, an about page, navbar and footer.",
            "website-static",
            json!([
                {"op": "set_theme", "preset": "brand", "hue": 250, "mode": "auto"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "set_shell", "slot": "footer", "enabled": true},
                {"op": "set_page", "id": "main", "title": "Home", "description": "The one-line pitch for your product."},
                {"op": "add_page", "id": "about", "title": "About"},
                {"op": "set_page", "id": "about", "path": "/about", "description": "Who we are and why we build this."},
                {"op": "add_node", "parent": "shell_header", "type": "navbar", "id": "nav", "props": {"brand": "Sparkplug"}},
                {"op": "add_node", "parent": "shell_footer", "type": "footer", "id": "foot", "props": {"text": "© Sparkplug Labs", "pages": ["main", "about"]}},
                {"op": "add_node", "parent": "page_1", "type": "hero", "id": "hero", "props": {"title": "Ship hardware projects faster", "subtitle": "Parts, firmware and docs in one place, from first sketch to the shelf.", "cta_label": "See pricing", "cta_page": "about"}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "features", "props": {"title": "Why makers like it", "subtitle": "Three things it does well."}},
                {"op": "add_node", "parent": "features", "type": "feature_grid", "id": "feature_tiles", "props": {"items": "bolt | Fast | Opens in a second, even big projects.\nwifi | Connected | Talks to your boards over USB and Wi-Fi.\ncheck | Reliable | Every change is versioned."}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "plans", "props": {"title": "Pricing"}},
                {"op": "add_node", "parent": "plans", "type": "pricing_table", "id": "pricing", "props": {"plans": "Hobby | Free | 3 projects; Community forum\nMaker | $6/mo | Unlimited projects; Sync; Email help\nTeam | $18/mo | Everything in Maker; Shared projects", "highlight": "Maker"}},
                {"op": "add_node", "parent": "page_1", "type": "testimonial", "id": "quote", "props": {"quote": "We went from breadboard to 50 units in a month.", "author": "Priya S.", "role": "Hardware lead"}},
                {"op": "add_node", "parent": "about_root_1", "type": "heading", "props": {"text": "About us", "level": "1"}},
                {"op": "add_node", "parent": "about_root_1", "type": "markdown", "id": "about_text", "props": {"text": "We are a small team of **makers**.\n\n- Founded in a garage\n- Open formats, no lock-in\n\nWrite to [hello@example.com](https://example.com)."}},
                {"op": "add_node", "parent": "about_root_1", "type": "map_placeholder", "props": {"label": "The workshop"}},
                {"op": "set_responsive", "id": "feature_tiles", "bp": "sm", "key": "columns", "value": "1"}
            ]),
        ),
        starter(
            "docs",
            "Docs site",
            "Documentation with a sidebar of pages, breadcrumbs, Markdown content, a notice and a reference table.",
            "website-static",
            json!([
                {"op": "set_theme", "preset": "neutral", "mode": "auto"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "set_shell", "slot": "sidebar", "enabled": true},
                {"op": "set_page", "id": "main", "title": "Introduction"},
                {"op": "add_page", "id": "install", "title": "Install"},
                {"op": "set_page", "id": "install", "path": "/install"},
                {"op": "add_page", "id": "reference", "title": "Reference"},
                {"op": "set_page", "id": "reference", "path": "/reference"},
                {"op": "add_node", "parent": "shell_header", "type": "heading", "props": {"text": "Widget docs", "level": "3"}},
                {"op": "add_node", "parent": "shell_header", "type": "breadcrumb", "id": "crumbs"},
                {"op": "add_node", "parent": "shell_sidebar", "type": "sidebar_nav", "id": "toc", "props": {"title": "Guide"}},
                {"op": "add_node", "parent": "page_1", "type": "markdown", "props": {"text": "# Introduction\n\nThe **Widget** reads sensors and reports over Wi-Fi.\n\n1. Install the firmware\n2. Join its network\n3. Open the dashboard"}},
                {"op": "add_node", "parent": "install_root_1", "type": "markdown", "props": {"text": "# Install\n\nFlash it with `arduino-cli upload`."}},
                {"op": "add_node", "parent": "install_root_1", "type": "alert", "props": {"title": "Before you start", "text": "Unplug the board's battery while flashing.", "tone": "warn"}},
                {"op": "add_node", "parent": "reference_root_1", "type": "heading", "props": {"text": "Settings", "level": "1"}},
                {"op": "add_node", "parent": "reference_root_1", "type": "table", "props": {"columns": ["Setting", "Default", "Meaning"], "value": "interval,60,Seconds between readings\nunits,metric,metric or imperial"}}
            ]),
        ),
        starter(
            "portfolio",
            "Portfolio",
            "A personal site: introduction with avatar, project cards from a collection, and a contact section.",
            "website-static",
            json!([
                {"op": "set_theme", "preset": "warm", "mode": "light", "font": "rounded"},
                {"op": "add_collection", "name": "projects", "fields": [{"name": "title", "type": "text", "required": true, "max": 80}, {"name": "summary", "type": "longtext"}, {"name": "image", "type": "url"}, {"name": "year", "type": "int", "min": 1990, "max": 2100}]},
                {"op": "set_seed", "collection": "projects", "records": [
                    {"title": "Weather station", "summary": "Solar ESP32 with e-paper display.", "year": 2025},
                    {"title": "CNC pen plotter", "summary": "Laser-cut frame and a GRBL board.", "year": 2024},
                    {"title": "Smart greenhouse", "summary": "Soil sensors, fans and a dashboard.", "year": 2023}
                ]},
                {"op": "add_node", "parent": "page_1", "type": "stack", "id": "intro", "props": {"direction": "row"}},
                {"op": "add_node", "parent": "intro", "type": "avatar", "props": {"name": "Ada Maker", "size": "lg"}},
                {"op": "add_node", "parent": "intro", "type": "stack", "id": "intro_text"},
                {"op": "add_node", "parent": "intro_text", "type": "heading", "props": {"text": "Ada Maker", "level": "1"}},
                {"op": "add_node", "parent": "intro_text", "type": "text", "props": {"text": "I build small machines and the software that runs them.", "muted": true}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "work", "props": {"title": "Projects"}},
                {"op": "add_node", "parent": "work", "type": "card_grid", "id": "cards", "props": {"collection": "projects", "title_field": "title", "text_field": "summary", "columns": 3}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "contact", "props": {"title": "Contact"}},
                {"op": "add_node", "parent": "contact", "type": "link", "props": {"text": "Email me", "url": "mailto:ada@example.com"}},
                {"op": "set_responsive", "id": "cards", "bp": "md", "key": "columns", "value": "2"}
            ]),
        ),
        starter(
            "saas",
            "SaaS dashboard",
            "A web app with a sidebar: KPI tiles, bar and pie charts, a customers table, and a settings page.",
            "react",
            json!([
                {"op": "set_theme", "preset": "neutral", "mode": "auto"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "set_shell", "slot": "sidebar", "enabled": true},
                {"op": "add_collection", "name": "customers", "fields": [{"name": "name", "type": "text", "required": true}, {"name": "email", "type": "email", "required": true}, {"name": "plan", "type": "enum", "options": ["Free", "Pro", "Team"]}, {"name": "mrr", "type": "number", "min": 0}]},
                {"op": "set_seed", "collection": "customers", "records": [
                    {"name": "Acme Robotics", "email": "ops@acme.example", "plan": "Team", "mrr": 180},
                    {"name": "Bolt & Nut", "email": "hi@boltnut.example", "plan": "Pro", "mrr": 29},
                    {"name": "Circuit Café", "email": "owner@cafe.example", "plan": "Free", "mrr": 0}
                ]},
                {"op": "set_page", "id": "main", "title": "Overview"},
                {"op": "add_page", "id": "customers_page", "title": "Customers"},
                {"op": "set_page", "id": "customers_page", "path": "/customers"},
                {"op": "add_page", "id": "settings_page", "title": "Settings"},
                {"op": "set_page", "id": "settings_page", "path": "/settings"},
                {"op": "add_node", "parent": "shell_header", "type": "heading", "props": {"text": "Northwind", "level": "3"}},
                {"op": "add_node", "parent": "shell_header", "type": "spacer", "props": {"size": "fill"}},
                {"op": "add_node", "parent": "shell_header", "type": "menu", "props": {"label": "Ada", "items": ["Profile", "Sign out"]}},
                {"op": "add_node", "parent": "shell_sidebar", "type": "sidebar_nav", "id": "side"},
                {"op": "add_node", "parent": "page_1", "type": "grid", "id": "kpis", "props": {"columns": 4}},
                {"op": "add_node", "parent": "kpis", "type": "stat_tile", "props": {"label": "MRR", "value": "$4,120", "delta": "+8%", "trend": "up"}},
                {"op": "add_node", "parent": "kpis", "type": "stat_tile", "props": {"label": "Customers", "value": "312", "delta": "+14", "trend": "up"}},
                {"op": "add_node", "parent": "kpis", "type": "stat_tile", "props": {"label": "Churn", "value": "2.1%", "delta": "-0.3%", "trend": "down"}},
                {"op": "add_node", "parent": "kpis", "type": "stat_tile", "props": {"label": "Tickets", "value": "9", "delta": "0", "trend": "flat"}},
                {"op": "add_node", "parent": "page_1", "type": "grid", "id": "charts", "props": {"columns": 2}},
                {"op": "add_node", "parent": "charts", "type": "bar_chart", "props": {"label": "Signups this week", "data": "Mon,12\nTue,18\nWed,9\nThu,22\nFri,17"}},
                {"op": "add_node", "parent": "charts", "type": "pie_chart", "props": {"label": "Plans", "data": "Free,60\nPro,30\nTeam,10"}},
                {"op": "add_node", "parent": "customers_page_root_1", "type": "heading", "props": {"text": "Customers", "level": "1"}},
                {"op": "add_node", "parent": "customers_page_root_1", "type": "data_table", "id": "customer_table", "props": {"collection": "customers", "columns": ["name", "email", "plan", "mrr"]}},
                {"op": "add_node", "parent": "settings_page_root_1", "type": "heading", "props": {"text": "Settings", "level": "1"}},
                {"op": "add_node", "parent": "settings_page_root_1", "type": "toggle", "props": {"label": "Weekly email report", "value": true}},
                {"op": "add_node", "parent": "settings_page_root_1", "type": "select", "props": {"label": "Currency", "options": ["USD", "EUR", "GBP"], "value": "USD"}},
                {"op": "set_responsive", "id": "kpis", "bp": "sm", "key": "columns", "value": "2"},
                {"op": "set_responsive", "id": "charts", "bp": "sm", "key": "columns", "value": "1"}
            ]),
        ),
        starter(
            "admin",
            "Admin CRUD app",
            "A products collection with a list (sort, filter, pages), a create form, and an edit page by id; pairs with the Express backend.",
            "react",
            json!([
                {"op": "set_backend", "backend": "node-express"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "add_collection", "name": "products", "label": "Products", "fields": [
                    {"name": "name", "type": "text", "required": true, "min": 2, "max": 80},
                    {"name": "price", "type": "number", "required": true, "min": 0},
                    {"name": "stock", "type": "int", "min": 0},
                    {"name": "category", "type": "enum", "options": ["Kits", "Parts", "Tools"]},
                    {"name": "active", "type": "bool"}
                ]},
                {"op": "set_seed", "collection": "products", "records": [
                    {"name": "Soldering kit", "price": 24.5, "stock": 12, "category": "Kits", "active": true},
                    {"name": "M3 screws (100)", "price": 4, "stock": 300, "category": "Parts", "active": true},
                    {"name": "Side cutters", "price": 9.9, "stock": 0, "category": "Tools", "active": false}
                ]},
                {"op": "set_page", "id": "main", "title": "Products"},
                {"op": "add_page", "id": "new_product", "title": "New product"},
                {"op": "set_page", "id": "new_product", "path": "/products/new", "hidden": true},
                {"op": "add_page", "id": "edit_product", "title": "Edit product"},
                {"op": "set_page", "id": "edit_product", "path": "/products/:id", "hidden": true},
                {"op": "add_node", "parent": "shell_header", "type": "navbar", "props": {"brand": "Shop admin"}},
                {"op": "add_handler", "id": "to_new", "kind": "navigate", "params": {"page": "new_product"}},
                {"op": "add_node", "parent": "page_1", "type": "stack", "id": "bar", "props": {"direction": "row"}},
                {"op": "add_node", "parent": "bar", "type": "heading", "props": {"text": "Products", "level": "1"}},
                {"op": "add_node", "parent": "bar", "type": "spacer", "props": {"size": "fill"}},
                {"op": "add_node", "parent": "bar", "type": "button", "id": "new_button", "props": {"label": "New product"}},
                {"op": "connect", "id": "new_button", "event": "click", "handler": "to_new"},
                {"op": "add_node", "parent": "page_1", "type": "data_table", "id": "product_table", "props": {"collection": "products", "columns": ["name", "price", "stock", "category", "active"], "link_to": "edit_product"}},
                {"op": "add_node", "parent": "new_product_root_1", "type": "heading", "props": {"text": "New product", "level": "1"}},
                {"op": "add_node", "parent": "new_product_root_1", "type": "collection_form", "id": "create_form", "props": {"collection": "products", "then": "main"}},
                {"op": "add_node", "parent": "edit_product_root_1", "type": "heading", "props": {"text": "Edit product", "level": "1"}},
                {"op": "add_node", "parent": "edit_product_root_1", "type": "collection_form", "id": "edit_form", "props": {"collection": "products", "mode": "edit", "then": "main"}}
            ]),
        ),
        starter(
            "todo",
            "Todo & notes",
            "Todos stored per collection with a form and a table, and a notes page with a live Markdown preview.",
            "vue",
            json!([
                {"op": "set_theme", "preset": "neutral", "mode": "light"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "add_collection", "name": "todos", "fields": [{"name": "title", "type": "text", "required": true, "max": 120}, {"name": "due", "type": "date"}, {"name": "done", "type": "bool"}]},
                {"op": "set_seed", "collection": "todos", "records": [{"title": "Order resistors", "due": "2026-12-01", "done": false}, {"title": "Print enclosure", "done": true}]},
                {"op": "add_state", "name": "notes", "type": "string", "default": "## Ideas\n\n- A **cat feeder**\n- Plant monitor"},
                {"op": "set_page", "id": "main", "title": "Todos"},
                {"op": "add_page", "id": "notes_page", "title": "Notes"},
                {"op": "set_page", "id": "notes_page", "path": "/notes"},
                {"op": "add_node", "parent": "shell_header", "type": "navbar", "props": {"brand": "Bench"}},
                {"op": "add_node", "parent": "page_1", "type": "card", "id": "add_card", "props": {"title": "Add a todo"}},
                {"op": "add_node", "parent": "add_card", "type": "collection_form", "id": "todo_form", "props": {"collection": "todos", "fields": ["title", "due"], "submit_label": "Add"}},
                {"op": "add_node", "parent": "page_1", "type": "data_table", "id": "todo_table", "props": {"collection": "todos", "searchable": false}},
                {"op": "add_node", "parent": "notes_page_root_1", "type": "grid", "id": "notes_grid", "props": {"columns": 2}},
                {"op": "add_node", "parent": "notes_grid", "type": "textarea", "id": "notes_input", "props": {"label": "Markdown", "rows": 14}},
                {"op": "add_node", "parent": "notes_grid", "type": "markdown", "id": "notes_preview"},
                {"op": "bind", "id": "notes_input", "prop": "value", "var": "notes"},
                {"op": "bind", "id": "notes_preview", "prop": "text", "var": "notes"},
                {"op": "set_responsive", "id": "notes_grid", "bp": "sm", "key": "columns", "value": "1"}
            ]),
        ),
        starter(
            "inventory",
            "Parts inventory",
            "A desktop app for your parts drawers: search, a sortable parts table, a detail/edit page per part, an add form, and columns by category.",
            "tauri-app",
            json!([
                {"op": "set_theme", "preset": "workshop"},
                {"op": "set_shell", "slot": "sidebar", "enabled": true},
                {"op": "add_collection", "name": "parts", "label": "Parts", "fields": [
                    {"name": "name", "type": "text", "required": true, "max": 80},
                    {"name": "sku", "type": "text", "max": 40},
                    {"name": "category", "type": "enum", "required": true, "options": ["resistor", "capacitor", "ic", "connector", "other"]},
                    {"name": "qty", "type": "int", "required": true, "min": 0},
                    {"name": "location", "type": "text", "max": 40},
                    {"name": "datasheet", "type": "url"}
                ]},
                {"op": "set_seed", "collection": "parts", "records": [
                    {"name": "10k resistor 0805", "sku": "R10K-0805", "category": "resistor", "qty": 480, "location": "A1"},
                    {"name": "100nF capacitor", "sku": "C100N", "category": "capacitor", "qty": 250, "location": "A2"},
                    {"name": "ESP32-WROOM-32E", "sku": "ESP32E", "category": "ic", "qty": 6, "location": "B4", "datasheet": "https://www.espressif.com/"},
                    {"name": "JST-PH 2 pin", "category": "connector", "qty": 40, "location": "C1"}
                ]},
                {"op": "set_page", "id": "main", "title": "Parts"},
                {"op": "add_page", "id": "part", "title": "Part"},
                {"op": "set_page", "id": "part", "path": "/parts/:id", "hidden": true},
                {"op": "add_page", "id": "add_part", "title": "Add part"},
                {"op": "set_page", "id": "add_part", "path": "/add"},
                {"op": "add_page", "id": "board", "title": "By category"},
                {"op": "set_page", "id": "board", "path": "/board"},
                {"op": "add_node", "parent": "shell_sidebar", "type": "heading", "props": {"text": "Drawers", "level": "3"}},
                {"op": "add_node", "parent": "shell_sidebar", "type": "sidebar_nav"},
                {"op": "add_node", "parent": "page_1", "type": "heading", "props": {"text": "Parts", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "data_table", "id": "parts_table", "props": {"collection": "parts", "columns": ["name", "category", "qty", "location"], "link_to": "part", "page_size": 20}},
                {"op": "add_node", "parent": "part_root_1", "type": "breadcrumb", "props": {"pages": ["main"]}},
                {"op": "add_node", "parent": "part_root_1", "type": "record_detail", "props": {"collection": "parts"}},
                {"op": "add_node", "parent": "part_root_1", "type": "collection_form", "props": {"collection": "parts", "mode": "edit", "fields": ["qty", "location"], "submit_label": "Update stock"}},
                {"op": "add_node", "parent": "add_part_root_1", "type": "heading", "props": {"text": "Add a part", "level": "1"}},
                {"op": "add_node", "parent": "add_part_root_1", "type": "collection_form", "props": {"collection": "parts", "then": "main"}},
                {"op": "add_node", "parent": "board_root_1", "type": "grid", "id": "columns", "props": {"columns": 4}},
                {"op": "add_node", "parent": "columns", "type": "kanban_column", "props": {"title": "Resistors", "collection": "parts", "field": "category", "equals": "resistor"}},
                {"op": "add_node", "parent": "columns", "type": "kanban_column", "props": {"title": "Capacitors", "collection": "parts", "field": "category", "equals": "capacitor"}},
                {"op": "add_node", "parent": "columns", "type": "kanban_column", "props": {"title": "ICs", "collection": "parts", "field": "category", "equals": "ic"}},
                {"op": "add_node", "parent": "columns", "type": "kanban_column", "props": {"title": "Connectors", "collection": "parts", "field": "category", "equals": "connector"}}
            ]),
        ),
        with_domain(starter(
            "settings_screen",
            "Settings screen",
            "An app settings page in sections: account, notifications, appearance, with switches, choices, a date and notes.",
            "svelte",
            json!([
                {"op": "set_theme", "preset": "neutral", "mode": "auto"},
                {"op": "add_state", "name": "display_name", "type": "string", "default": "Ada"},
                {"op": "add_state", "name": "email_alerts", "type": "bool", "default": true},
                {"op": "add_state", "name": "digest", "type": "string", "default": "Weekly"},
                {"op": "add_state", "name": "theme_mode", "type": "string", "default": "System"},
                {"op": "add_handler", "id": "saved_toast", "kind": "toast", "params": {"message": "Settings saved", "tone": "ok"}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "props": {"text": "Settings", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "account", "props": {"title": "Account"}},
                {"op": "add_node", "parent": "account", "type": "text_input", "id": "name_in", "props": {"label": "Display name"}},
                {"op": "bind", "id": "name_in", "prop": "value", "var": "display_name"},
                {"op": "add_node", "parent": "account", "type": "date_picker", "props": {"label": "Birthday"}},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "notifications", "props": {"title": "Notifications"}},
                {"op": "add_node", "parent": "notifications", "type": "toggle", "id": "alerts", "props": {"label": "Email alerts"}},
                {"op": "bind", "id": "alerts", "prop": "value", "var": "email_alerts"},
                {"op": "add_node", "parent": "notifications", "type": "radio", "id": "digest_in", "props": {"label": "Digest", "options": ["Daily", "Weekly", "Never"], "value": "Weekly"}},
                {"op": "bind", "id": "digest_in", "prop": "value", "var": "digest"},
                {"op": "add_node", "parent": "page_1", "type": "section", "id": "appearance", "props": {"title": "Appearance"}},
                {"op": "add_node", "parent": "appearance", "type": "select", "id": "mode_in", "props": {"label": "Theme", "options": ["System", "Light", "Dark"], "value": "System"}},
                {"op": "bind", "id": "mode_in", "prop": "value", "var": "theme_mode"},
                {"op": "add_node", "parent": "appearance", "type": "textarea", "props": {"label": "Signature", "rows": 3}},
                {"op": "add_node", "parent": "page_1", "type": "button", "id": "save", "props": {"label": "Save"}},
                {"op": "connect", "id": "save", "event": "click", "handler": "saved_toast"},
                {"op": "add_node", "parent": "page_1", "type": "toast_area"}
            ]),
        ), "app"),
        with_domain(starter(
            "mobile",
            "Mobile-style app",
            "A phone-shaped app: a bottom tab bar, a contacts list that opens a detail page, favourites and a profile.",
            "sveltekit",
            json!([
                {"op": "set_theme", "preset": "brand", "hue": 160, "mode": "auto", "radius": "lg"},
                {"op": "set_shell", "slot": "footer", "enabled": true},
                {"op": "add_collection", "name": "contacts", "fields": [{"name": "name", "type": "text", "required": true}, {"name": "phone", "type": "text"}, {"name": "email", "type": "email"}, {"name": "favourite", "type": "bool"}]},
                {"op": "set_seed", "collection": "contacts", "records": [{"name": "Ada", "phone": "+44 20 7946 0001", "email": "ada@example.com", "favourite": true}, {"name": "Grace", "phone": "+1 202 555 0143", "favourite": false}, {"name": "Linus", "email": "linus@example.com", "favourite": true}]},
                {"op": "set_page", "id": "main", "title": "Contacts"},
                {"op": "add_page", "id": "contact", "title": "Contact"},
                {"op": "set_page", "id": "contact", "path": "/contacts/:id", "hidden": true},
                {"op": "add_page", "id": "favourites", "title": "Favourites"},
                {"op": "set_page", "id": "favourites", "path": "/favourites"},
                {"op": "add_page", "id": "profile", "title": "Profile"},
                {"op": "set_page", "id": "profile", "path": "/profile"},
                {"op": "add_node", "parent": "shell_footer", "type": "tab_bar", "props": {"icons": ["home", "bell", "info"]}},
                {"op": "add_node", "parent": "page_1", "type": "search_box", "props": {"placeholder": "Search contacts"}},
                {"op": "add_node", "parent": "page_1", "type": "list", "id": "contact_list", "props": {"collection": "contacts", "title_field": "name", "subtitle_field": "phone", "link_to": "contact"}},
                {"op": "add_node", "parent": "contact_root_1", "type": "record_detail", "props": {"collection": "contacts"}},
                {"op": "add_node", "parent": "favourites_root_1", "type": "kanban_column", "props": {"title": "Favourites", "collection": "contacts", "field": "favourite", "equals": "true", "title_field": "name"}},
                {"op": "add_node", "parent": "profile_root_1", "type": "avatar", "props": {"name": "Ada Maker", "size": "lg"}},
                {"op": "add_node", "parent": "profile_root_1", "type": "heading", "props": {"text": "Ada Maker", "level": "2"}},
                {"op": "add_node", "parent": "profile_root_1", "type": "badge", "props": {"text": "Pro", "tone": "ok"}}
            ]),
        ), "app"),
        starter(
            "auth",
            "Login & signup flow",
            "Sign in and sign up pages without the app chrome, a dashboard behind them, and sign-out; uses the stub auth provider with a marked integration point.",
            "html",
            json!([
                {"op": "set_theme", "preset": "brand", "hue": 280, "mode": "auto"},
                {"op": "set_shell", "slot": "header", "enabled": true},
                {"op": "add_state", "name": "user", "type": "string", "default": ""},
                {"op": "add_page", "id": "signup", "title": "Sign up"},
                {"op": "set_page", "id": "signup", "path": "/signup", "layout": false},
                {"op": "add_page", "id": "dashboard", "title": "Dashboard"},
                {"op": "set_page", "id": "dashboard", "path": "/dashboard"},
                {"op": "set_page", "id": "main", "title": "Sign in", "layout": false},
                {"op": "add_handler", "id": "sign_in", "kind": "auth_login", "params": {"user_var": "user", "then": "dashboard"}},
                {"op": "add_handler", "id": "sign_out", "kind": "auth_logout", "params": {"user_var": "user", "then": "main"}},
                {"op": "add_node", "parent": "page_1", "type": "login_form", "id": "login", "props": {"title": "Welcome back"}},
                {"op": "connect", "id": "login", "event": "submit", "handler": "sign_in"},
                {"op": "add_node", "parent": "page_1", "type": "link", "props": {"text": "No account? Sign up", "page": "signup"}},
                {"op": "add_node", "parent": "signup_root_1", "type": "login_form", "id": "register", "props": {"title": "Create an account", "submit_label": "Sign up", "signup": true}},
                {"op": "connect", "id": "register", "event": "submit", "handler": "sign_in"},
                {"op": "add_node", "parent": "signup_root_1", "type": "link", "props": {"text": "Have an account? Sign in", "page": "main"}},
                {"op": "add_node", "parent": "shell_header", "type": "stack", "id": "top", "props": {"direction": "row"}},
                {"op": "add_node", "parent": "top", "type": "heading", "props": {"text": "Workshop", "level": "3"}},
                {"op": "add_node", "parent": "top", "type": "spacer", "props": {"size": "fill"}},
                {"op": "add_node", "parent": "top", "type": "button", "id": "logout", "props": {"label": "Sign out", "variant": "secondary"}},
                {"op": "connect", "id": "logout", "event": "click", "handler": "sign_out"},
                {"op": "add_node", "parent": "dashboard_root_1", "type": "heading", "props": {"text": "Signed in", "level": "1"}},
                {"op": "add_node", "parent": "dashboard_root_1", "type": "text", "id": "who", "props": {"text": ""}},
                {"op": "bind", "id": "who", "prop": "text", "var": "user"},
                {"op": "add_node", "parent": "dashboard_root_1", "type": "toast_area"}
            ]),
        ),
    ]
}

fn device_starters() -> Vec<Starter> {
    vec![
        starter(
            "esp32-led",
            "ESP32 LED dashboard",
            "A switch for the on-board LED (GPIO 2) and a PWM brightness slider (GPIO 4), with a status light.",
            "esp32-arduino",
            json!([
                {"op": "add_state", "name": "led", "type": "bool", "default": false},
                {"op": "add_state", "name": "brightness", "type": "int", "default": 128},
                {"op": "add_handler", "id": "led_out", "kind": "gpio_write", "params": {"pin": 2, "mode": "digital", "var": "led"}},
                {"op": "add_handler", "id": "pwm_out", "kind": "gpio_write", "params": {"pin": 4, "mode": "pwm", "var": "brightness", "freq": 5000, "resolution": 8}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "id": "title", "props": {"text": "LED dashboard", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "card", "id": "led_card", "props": {"title": "On-board LED"}},
                {"op": "add_node", "parent": "led_card", "type": "stack", "id": "led_row", "props": {"direction": "row"}},
                {"op": "add_node", "parent": "led_row", "type": "toggle", "id": "led_switch", "props": {"label": "LED"}},
                {"op": "add_node", "parent": "led_row", "type": "spacer", "props": {"size": "fill"}},
                {"op": "add_node", "parent": "led_row", "type": "led", "id": "led_lamp", "props": {"label": "State"}},
                {"op": "bind", "id": "led_switch", "prop": "value", "var": "led"},
                {"op": "bind", "id": "led_lamp", "prop": "value", "var": "led"},
                {"op": "connect", "id": "led_switch", "event": "change", "handler": "led_out"},
                {"op": "add_node", "parent": "page_1", "type": "card", "id": "pwm_card", "props": {"title": "PWM output (GPIO 4)"}},
                {"op": "add_node", "parent": "pwm_card", "type": "slider", "id": "pwm_slider", "props": {"label": "Brightness", "min": 0, "max": 255}},
                {"op": "add_node", "parent": "pwm_card", "type": "progress", "id": "pwm_bar", "props": {"label": "Duty", "max": 255}},
                {"op": "bind", "id": "pwm_slider", "prop": "value", "var": "brightness"},
                {"op": "bind", "id": "pwm_bar", "prop": "value", "var": "brightness"},
                {"op": "connect", "id": "pwm_slider", "event": "change", "handler": "pwm_out"}
            ]),
        ),
        starter(
            "sensor",
            "Sensor readout",
            "An analog temperature sensor (LM35 on GPIO 34) and a light sensor (GPIO 35) read every second, with a gauge, a readout and a chart.",
            "esp32-arduino",
            json!([
                {"op": "add_state", "name": "temp", "type": "number", "default": 0},
                {"op": "add_state", "name": "light", "type": "int", "default": 0},
                {"op": "add_handler", "id": "read_temp", "kind": "gpio_read", "params": {"pin": 34, "mode": "analog", "var": "temp", "scale": 0.0806}},
                {"op": "add_handler", "id": "read_light", "kind": "gpio_read", "params": {"pin": 35, "mode": "analog", "var": "light"}},
                {"op": "add_handler", "id": "every_second", "kind": "timer", "params": {"interval_ms": 1000, "run": "read_temp"}},
                {"op": "add_handler", "id": "light_timer", "kind": "timer", "params": {"interval_ms": 1000, "run": "read_light"}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "id": "title", "props": {"text": "Sensors", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "grid", "id": "tiles", "props": {"columns": 2}},
                {"op": "add_node", "parent": "tiles", "type": "card", "id": "temp_card"},
                {"op": "add_node", "parent": "temp_card", "type": "gauge", "id": "temp_gauge", "props": {"label": "Temperature", "unit": "°C", "min": 0, "max": 60, "decimals": 1}},
                {"op": "add_node", "parent": "tiles", "type": "card", "id": "light_card"},
                {"op": "add_node", "parent": "light_card", "type": "readout", "id": "light_value", "props": {"label": "Light", "unit": "raw", "decimals": 0}},
                {"op": "add_node", "parent": "light_card", "type": "icon", "props": {"name": "sun"}},
                {"op": "add_node", "parent": "page_1", "type": "chart", "id": "temp_chart", "props": {"label": "Temperature", "unit": "°C", "points": 60}},
                {"op": "bind", "id": "temp_gauge", "prop": "value", "var": "temp"},
                {"op": "bind", "id": "light_value", "prop": "value", "var": "light"},
                {"op": "bind", "id": "temp_chart", "prop": "value", "var": "temp"}
            ]),
        ),
        starter(
            "robot",
            "Robot joystick",
            "A thumb stick drives two motors (PWM on GPIO 25/26, direction on 27/14) by differential steering, with a speed limit.",
            "esp32-arduino",
            json!([
                {"op": "add_state", "name": "x", "type": "int", "default": 0},
                {"op": "add_state", "name": "y", "type": "int", "default": 0},
                {"op": "add_state", "name": "speed", "type": "int", "default": 60},
                {"op": "add_state", "name": "left_pwm", "type": "int", "default": 0},
                {"op": "add_state", "name": "right_pwm", "type": "int", "default": 0},
                {"op": "add_state", "name": "left_fwd", "type": "bool", "default": true},
                {"op": "add_state", "name": "right_fwd", "type": "bool", "default": true},
                {"op": "add_handler", "id": "motor_l", "kind": "gpio_write", "params": {"pin": 25, "mode": "pwm", "var": "left_pwm"}},
                {"op": "add_handler", "id": "motor_r", "kind": "gpio_write", "params": {"pin": 26, "mode": "pwm", "var": "right_pwm"}},
                {"op": "add_handler", "id": "dir_l", "kind": "gpio_write", "params": {"pin": 27, "var": "left_fwd"}},
                {"op": "add_handler", "id": "dir_r", "kind": "gpio_write", "params": {"pin": 14, "var": "right_fwd"}},
                {"op": "add_handler", "id": "drive", "kind": "custom_code", "params": {"code": {
                    "esp32-arduino": "long l = constrain(s_y + s_x, -100L, 100L) * s_speed / 100;\nlong r = constrain(s_y - s_x, -100L, 100L) * s_speed / 100;\ns_left_fwd = l >= 0;\ns_right_fwd = r >= 0;\ns_left_pwm = labs(l) * 255 / 100;\ns_right_pwm = labs(r) * 255 / 100;\nh_dir_l(\"\");\nh_dir_r(\"\");\nh_motor_l(\"\");\nh_motor_r(\"\");\n",
                    "micropython": "l = max(-100, min(100, state[\"y\"] + state[\"x\"])) * state[\"speed\"] // 100\nr = max(-100, min(100, state[\"y\"] - state[\"x\"])) * state[\"speed\"] // 100\nstate[\"left_fwd\"] = l >= 0\nstate[\"right_fwd\"] = r >= 0\nstate[\"left_pwm\"] = abs(l) * 255 // 100\nstate[\"right_pwm\"] = abs(r) * 255 // 100\nh_dir_l(\"\")\nh_dir_r(\"\")\nh_motor_l(\"\")\nh_motor_r(\"\")\n",
                    "python-fastapi": "l = max(-100, min(100, state[\"y\"] + state[\"x\"])) * state[\"speed\"] // 100\nr = max(-100, min(100, state[\"y\"] - state[\"x\"])) * state[\"speed\"] // 100\nstate[\"left_fwd\"] = l >= 0\nstate[\"right_fwd\"] = r >= 0\nstate[\"left_pwm\"] = abs(l) * 255 // 100\nstate[\"right_pwm\"] = abs(r) * 255 // 100\nh_dir_l(\"\")\nh_dir_r(\"\")\nh_motor_l(\"\")\nh_motor_r(\"\")\n",
                    "html": "const x = MN.get(\"x\"), y = MN.get(\"y\"), s = MN.get(\"speed\");\nconst l = (Math.max(-100, Math.min(100, y + x)) * s) / 100;\nconst r = (Math.max(-100, Math.min(100, y - x)) * s) / 100;\nMN.set(\"left_fwd\", l >= 0);\nMN.set(\"right_fwd\", r >= 0);\nMN.set(\"left_pwm\", Math.round(Math.abs(l) * 2.55));\nMN.set(\"right_pwm\", Math.round(Math.abs(r) * 2.55));\n[\"dir_l\", \"dir_r\", \"motor_l\", \"motor_r\"].forEach((h) => MN.run(h));\n",
                    "svelte": "const l = (Math.max(-100, Math.min(100, ui.y + ui.x)) * ui.speed) / 100;\nconst r = (Math.max(-100, Math.min(100, ui.y - ui.x)) * ui.speed) / 100;\nset(\"left_fwd\", l >= 0);\nset(\"right_fwd\", r >= 0);\nset(\"left_pwm\", Math.round(Math.abs(l) * 2.55));\nset(\"right_pwm\", Math.round(Math.abs(r) * 2.55));\nfor (const h of [\"dir_l\", \"dir_r\", \"motor_l\", \"motor_r\"]) run(h);\n",
                    "lvgl": "int32_t l = (s_y + s_x) * s_speed / 100;\nint32_t r = (s_y - s_x) * s_speed / 100;\nif (l > 100) l = 100;\nif (l < -100) l = -100;\nif (r > 100) r = 100;\nif (r < -100) r = -100;\ns_left_fwd = l >= 0;\ns_right_fwd = r >= 0;\ns_left_pwm = (l < 0 ? -l : l) * 255 / 100;\ns_right_pwm = (r < 0 ? -r : r) * 255 / 100;\nh_dir_l(\"\");\nh_dir_r(\"\");\nh_motor_l(\"\");\nh_motor_r(\"\");\n"
                }}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "id": "title", "props": {"text": "Robot", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "joystick", "id": "stick", "props": {"label": "Drive"}},
                {"op": "bind", "id": "stick", "prop": "x", "var": "x"},
                {"op": "bind", "id": "stick", "prop": "y", "var": "y"},
                {"op": "connect", "id": "stick", "event": "change", "handler": "drive"},
                {"op": "connect", "id": "stick", "event": "release", "handler": "drive"},
                {"op": "add_node", "parent": "page_1", "type": "slider", "id": "speed_slider", "props": {"label": "Speed limit", "unit": "%"}},
                {"op": "bind", "id": "speed_slider", "prop": "value", "var": "speed"},
                {"op": "add_node", "parent": "page_1", "type": "grid", "id": "motors", "props": {"columns": 2}},
                {"op": "add_node", "parent": "motors", "type": "readout", "id": "left_out", "props": {"label": "Left motor", "unit": "/255", "decimals": 0}},
                {"op": "add_node", "parent": "motors", "type": "readout", "id": "right_out", "props": {"label": "Right motor", "unit": "/255", "decimals": 0}},
                {"op": "bind", "id": "left_out", "prop": "value", "var": "left_pwm"},
                {"op": "bind", "id": "right_out", "prop": "value", "var": "right_pwm"}
            ]),
        ),
        starter(
            "settings",
            "Settings form",
            "A form with text, number, choice and switch inputs; Save shows a confirmation. Every value is kept on the device.",
            "esp32-arduino",
            json!([
                {"op": "add_state", "name": "device_name", "type": "string", "default": "workbench"},
                {"op": "add_state", "name": "interval", "type": "int", "default": 60},
                {"op": "add_state", "name": "units", "type": "string", "default": "Metric"},
                {"op": "add_state", "name": "notify", "type": "bool", "default": true},
                {"op": "add_state", "name": "status", "type": "string", "default": ""},
                {"op": "add_handler", "id": "saved", "kind": "set_state", "params": {"var": "status", "op": "set", "value": "Saved."}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "id": "title", "props": {"text": "Settings", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "form", "id": "settings_form", "props": {"submit_label": "Save"}},
                {"op": "add_node", "parent": "settings_form", "type": "text_input", "id": "name_in", "props": {"label": "Device name", "placeholder": "workbench"}},
                {"op": "add_node", "parent": "settings_form", "type": "number_input", "id": "interval_in", "props": {"label": "Report every", "unit": "s", "min": 5, "max": 3600}},
                {"op": "add_node", "parent": "settings_form", "type": "select", "id": "units_in", "props": {"label": "Units", "options": ["Metric", "Imperial"], "value": "Metric"}},
                {"op": "add_node", "parent": "settings_form", "type": "toggle", "id": "notify_in", "props": {"label": "Notifications"}},
                {"op": "bind", "id": "name_in", "prop": "value", "var": "device_name"},
                {"op": "bind", "id": "interval_in", "prop": "value", "var": "interval"},
                {"op": "bind", "id": "units_in", "prop": "value", "var": "units"},
                {"op": "bind", "id": "notify_in", "prop": "value", "var": "notify"},
                {"op": "connect", "id": "settings_form", "event": "submit", "handler": "saved"},
                {"op": "add_node", "parent": "page_1", "type": "text", "id": "status_text", "props": {"muted": true, "text": ""}},
                {"op": "bind", "id": "status_text", "prop": "text", "var": "status"}
            ]),
        ),
        starter(
            "logger",
            "Data logger",
            "Reads an analog input every 2 s into a chart and a log, with a switch to pause logging and a Clear button.",
            "esp32-arduino",
            json!([
                {"op": "add_state", "name": "reading", "type": "number", "default": 0},
                {"op": "add_state", "name": "last_line", "type": "string", "default": ""},
                {"op": "add_state", "name": "logging", "type": "bool", "default": true},
                {"op": "add_handler", "id": "read", "kind": "gpio_read", "params": {"pin": 36, "mode": "analog", "var": "reading", "scale": 0.1}},
                {"op": "add_handler", "id": "log_line", "kind": "custom_code", "params": {"code": {
                    "esp32-arduino": "if (s_logging) {\n  s_last_line = String(millis() / 1000) + \" s: \" + String(s_reading, 1);\n}\n",
                    "micropython": "if state[\"logging\"]:\n    state[\"last_line\"] = \"%d s: %.1f\" % (time.ticks_ms() // 1000, state[\"reading\"])\n",
                    "python-fastapi": "if state[\"logging\"]:\n    state[\"last_line\"] = \"%d s: %.1f\" % (time.monotonic(), state[\"reading\"])\n",
                    "html": "if (MN.get(\"logging\")) MN.set(\"last_line\", Math.round(performance.now() / 1000) + \" s: \" + MN.get(\"reading\").toFixed(1));\n",
                    "svelte": "if (ui.logging) set(\"last_line\", Math.round(performance.now() / 1000) + \" s: \" + ui.reading.toFixed(1));\n",
                    "lvgl": "if (s_logging) {\n  snprintf(s_last_line, sizeof s_last_line, \"%lu s: %.1f\", (unsigned long)(lv_tick_get() / 1000), (double)s_reading);\n}\n"
                }}},
                {"op": "add_handler", "id": "sample", "kind": "timer", "params": {"interval_ms": 2000, "run": "read"}},
                {"op": "add_handler", "id": "write_log", "kind": "timer", "params": {"interval_ms": 2000, "run": "log_line"}},
                {"op": "add_handler", "id": "clear", "kind": "set_state", "params": {"var": "last_line", "op": "set", "value": ""}},
                {"op": "add_node", "parent": "page_1", "type": "heading", "id": "title", "props": {"text": "Data logger", "level": "1"}},
                {"op": "add_node", "parent": "page_1", "type": "stack", "id": "controls", "props": {"direction": "row"}},
                {"op": "add_node", "parent": "controls", "type": "toggle", "id": "logging_switch", "props": {"label": "Logging"}},
                {"op": "add_node", "parent": "controls", "type": "spacer", "props": {"size": "fill"}},
                {"op": "add_node", "parent": "controls", "type": "button", "id": "clear_button", "props": {"label": "Clear log", "variant": "secondary"}},
                {"op": "bind", "id": "logging_switch", "prop": "value", "var": "logging"},
                {"op": "connect", "id": "clear_button", "event": "click", "handler": "clear"},
                {"op": "add_node", "parent": "page_1", "type": "readout", "id": "now", "props": {"label": "Reading", "decimals": 1}},
                {"op": "add_node", "parent": "page_1", "type": "chart", "id": "history", "props": {"label": "Reading", "points": 100}},
                {"op": "add_node", "parent": "page_1", "type": "log", "id": "log_view", "props": {"label": "Log", "lines": 200}},
                {"op": "bind", "id": "now", "prop": "value", "var": "reading"},
                {"op": "bind", "id": "history", "prop": "value", "var": "reading"},
                {"op": "bind", "id": "log_view", "prop": "value", "var": "last_line"}
            ]),
        ),
    ]
}
