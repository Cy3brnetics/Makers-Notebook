// Maker's Notebook UI elements: hand-written custom elements (light DOM,
// styled by the shared CSS) for the components that need behaviour: data
// tables, lists, record forms, calendars, charts, markdown… They work the
// same in the plain HTML runtime, React, Vue and Svelte output.
// Data comes from the host the app registers: window.MN_HOST = { schema,
// list, get, create, update, remove, href, go, param }. Text is only ever
// set with textContent/attributes (no HTML from data).
(function () {
  "use strict";
  if (typeof window === "undefined" || !window.customElements || window.customElements.get("mn-data-table")) return;
  const host = () => window.MN_HOST || {};
  const el = (tag, attrs, ...kids) => {
    const e = document.createElement(tag);
    for (const k in attrs || {}) {
      const v = attrs[k];
      if (v === undefined || v === null || v === false) continue;
      if (k === "class") e.className = v;
      else if (k === "text") e.textContent = v;
      else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
      else e.setAttribute(k, v === true ? "" : String(v));
    }
    for (const c of kids) if (c !== null && c !== undefined) e.append(c);
    return e;
  };
  const fire = (node, name, detail) => node.dispatchEvent(new CustomEvent(name, { detail, bubbles: true }));
  const list = (s) =>
    String(s || "")
      .split(",")
      .map((x) => x.trim())
      .filter(Boolean);
  const fields = (coll) => (((host().schema || {}).collections || {})[coll] || { fields: [] }).fields;
  const titleField = (coll, given) => given || (fields(coll).find((f) => f.type === "text" || f.type === "email") || { name: "id" }).name;
  const label = (f) => f.label || f.name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
  const show = (v) => (v === true ? "Yes" : v === false ? "No" : v === null || v === undefined ? "" : String(v));
  const safeUrl = (u) => (/^(https?:\/\/|\/|#|\.\/|\.\.\/)/i.test(String(u || "")) ? String(u) : "");

  /** Field rules → messages (same rules and words as the generated backends). */
  function validate(coll, rec) {
    const errs = {};
    for (const f of fields(coll)) {
      const v = rec[f.name];
      const empty = v === undefined || v === null || v === "";
      if (empty) {
        if (f.required) errs[f.name] = "is required";
        continue;
      }
      const n = Number(v);
      if (f.type === "int" || f.type === "number" || f.type === "ref") {
        if (typeof v !== "number" && (typeof v !== "string" || v.trim() === "" || isNaN(n))) errs[f.name] = "must be a number";
        else if ((f.type === "int" || f.type === "ref") && !Number.isInteger(n)) errs[f.name] = "must be a whole number";
        else if (f.min != null && n < f.min) errs[f.name] = "must be at least " + f.min;
        else if (f.max != null && n > f.max) errs[f.name] = "must be at most " + f.max;
        continue;
      }
      if (f.type === "bool") {
        if (typeof v !== "boolean") errs[f.name] = "must be true or false";
        continue;
      }
      const s = String(v);
      if (f.min != null && s.length < f.min) errs[f.name] = "must be at least " + f.min + " characters";
      else if (f.max != null && s.length > f.max) errs[f.name] = "must be at most " + f.max + " characters";
      else if (f.type === "email" && !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(s)) errs[f.name] = "must be an email address";
      else if (f.type === "url" && !/^https?:\/\//.test(s)) errs[f.name] = "must be a URL (http:// or https://)";
      else if (f.type === "date" && !/^\d{4}-\d{2}-\d{2}$/.test(s)) errs[f.name] = "must be a date (YYYY-MM-DD)";
      else if (f.type === "datetime" && !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(s)) errs[f.name] = "must be a date and time (YYYY-MM-DDTHH:MM)";
      else if (f.type === "enum" && (f.options || []).indexOf(s) < 0) errs[f.name] = "must be one of: " + (f.options || []).join(", ");
    }
    return errs;
  }

  /** Markdown subset: headings, paragraphs, lists, code blocks, **bold**, *italic*, `code`, [links](url). */
  function markdown(target, src) {
    target.textContent = "";
    const inline = (parent, text) => {
      const re = /(\*\*[^*]+\*\*|\*[^*]+\*|`[^`]+`|\[[^\]]+\]\([^)\s]+\))/g;
      let last = 0;
      let m;
      while ((m = re.exec(text))) {
        if (m.index > last) parent.append(text.slice(last, m.index));
        const t = m[0];
        if (t.startsWith("**")) parent.append(el("strong", { text: t.slice(2, -2) }));
        else if (t.startsWith("`")) parent.append(el("code", { text: t.slice(1, -1) }));
        else if (t.startsWith("[")) {
          const i = t.indexOf("](");
          const url = safeUrl(t.slice(i + 2, -1));
          parent.append(url ? el("a", { href: url, text: t.slice(1, i), rel: /^https?:/.test(url) ? "noopener noreferrer" : null }) : t.slice(1, i));
        } else parent.append(el("em", { text: t.slice(1, -1) }));
        last = m.index + t.length;
      }
      if (last < text.length) parent.append(text.slice(last));
      return parent;
    };
    const lines = String(src || "").split("\n");
    let i = 0;
    while (i < lines.length) {
      const l = lines[i];
      if (/^```/.test(l)) {
        const buf = [];
        i++;
        while (i < lines.length && !/^```/.test(lines[i])) buf.push(lines[i++]);
        i++;
        target.append(el("pre", {}, el("code", { text: buf.join("\n") })));
        continue;
      }
      const h = /^(#{1,4})\s+(.*)$/.exec(l);
      if (h) {
        target.append(inline(el("h" + Math.min(6, h[1].length + 1)), h[2]));
        i++;
        continue;
      }
      if (/^\s*([-*]|\d+\.)\s+/.test(l)) {
        const ordered = /^\s*\d+\./.test(l);
        const ul = el(ordered ? "ol" : "ul");
        while (i < lines.length && /^\s*([-*]|\d+\.)\s+/.test(lines[i])) ul.append(inline(el("li"), lines[i++].replace(/^\s*([-*]|\d+\.)\s+/, "")));
        target.append(ul);
        continue;
      }
      if (!l.trim()) {
        i++;
        continue;
      }
      const buf = [];
      while (i < lines.length && lines[i].trim() && !/^(#{1,4}\s|```|\s*([-*]|\d+\.)\s)/.test(lines[i])) buf.push(lines[i++]);
      target.append(inline(el("p"), buf.join(" ")));
    }
  }

  const pairs = (data) =>
    String(data || "")
      .split("\n")
      .map((l) => l.split(","))
      .filter((p) => p.length >= 2 && p[0].trim())
      .map((p) => [p[0].trim(), Number(p[1]) || 0]);
  const SVG = "http://www.w3.org/2000/svg";
  const svg = (tag, attrs) => {
    const e = document.createElementNS(SVG, tag);
    for (const k in attrs) e.setAttribute(k, attrs[k]);
    return e;
  };

  class Base extends HTMLElement {
    static get observedAttributes() {
      return this.attrs || [];
    }
    connectedCallback() {
      this._on = true;
      this.render();
    }
    attributeChangedCallback() {
      if (this._on) this.render();
    }
    a(name, d) {
      const v = this.getAttribute(name);
      return v === null ? d : v;
    }
    render() {}
  }
  const prop = (cls, name) =>
    Object.defineProperty(cls.prototype, name, {
      get() {
        return this["_" + name];
      },
      set(v) {
        this["_" + name] = v;
        if (this._on) this.render();
      },
    });

  /** Rows from the bound `rows` property or the collection. */
  async function rowsOf(node) {
    if (Array.isArray(node.rows)) return node.rows;
    const c = node.getAttribute("collection");
    if (!c || !host().list) return null;
    try {
      return await host().list(c);
    } catch (e) {
      return [];
    }
  }
  function open(node, rec) {
    const page = node.getAttribute("link-to");
    fire(node, "mn-select", rec);
    if (page && host().go) host().go(page, { id: rec.id });
  }

  class DataTable extends Base {
    static attrs = ["collection", "columns", "page-size", "searchable", "link-to"];
    async render() {
      const rows = await rowsOf(this);
      if (!rows) return; // keep the pre-rendered rows
      this._all = rows;
      this._page = this._page || 1;
      this.draw();
    }
    draw() {
      const coll = this.a("collection", "");
      const fs = fields(coll);
      const cols = list(this.a("columns", "")).length ? list(this.a("columns", "")) : fs.length ? fs.map((f) => f.name) : Object.keys(this._all[0] || {}).filter((k) => k !== "id");
      const q = (this._q || "").toLowerCase();
      let rows = this._all.filter((r) => !q || cols.some((c) => show(r[c]).toLowerCase().includes(q)));
      if (this._sort) {
        const [k, dir] = this._sort;
        rows = rows.slice().sort((x, y) => (x[k] > y[k] ? 1 : x[k] < y[k] ? -1 : 0) * dir);
      }
      const size = Number(this.a("page-size", "10")) || 10;
      const pages = Math.max(1, Math.ceil(rows.length / size));
      this._page = Math.min(this._page, pages);
      const shown = rows.slice((this._page - 1) * size, this._page * size);
      this.textContent = "";
      if (this.a("searchable", "true") !== "false") {
        const inp = el("input", { type: "search", class: "mn-table-filter", placeholder: "Filter…", "aria-label": "Filter rows", value: this._q || "" });
        inp.addEventListener("input", () => {
          this._q = inp.value;
          this._page = 1;
          this.draw();
          const again = this.querySelector(".mn-table-filter");
          again.focus();
          again.setSelectionRange(again.value.length, again.value.length);
        });
        this.append(inp);
      }
      const head = el("tr");
      for (const c of cols) {
        const f = fs.find((x) => x.name === c);
        const dir = this._sort && this._sort[0] === c ? this._sort[1] : 0;
        const b = el("button", { type: "button", class: "mn-sort", text: f ? label(f) : c });
        b.addEventListener("click", () => {
          this._sort = [c, dir === 1 ? -1 : 1];
          this.draw();
        });
        head.append(el("th", { scope: "col", "aria-sort": dir === 1 ? "ascending" : dir === -1 ? "descending" : "none" }, b));
      }
      const body = el("tbody");
      for (const r of shown) {
        const tr = el("tr", { tabindex: this.a("link-to", "") ? "0" : null, class: this.a("link-to", "") ? "mn-clickable" : null });
        for (const c of cols) tr.append(el("td", { text: show(r[c]) }));
        tr.addEventListener("click", () => open(this, r));
        tr.addEventListener("keydown", (e) => e.key === "Enter" && open(this, r));
        body.append(tr);
      }
      if (!shown.length) body.append(el("tr", {}, el("td", { colspan: String(cols.length), class: "mn-muted", text: "No records" })));
      this.append(el("div", { class: "mn-table-wrap" }, el("table", { class: "mn-table" }, el("thead", {}, head), body)));
      if (pages > 1) {
        const pg = el("mn-pagination", { value: String(this._page), pages: String(pages) });
        pg.addEventListener("mn-change", (e) => {
          e.stopPropagation();
          this._page = e.detail;
          this.draw();
        });
        this.append(pg);
      }
    }
  }
  prop(DataTable, "rows");

  class List extends Base {
    static attrs = ["collection", "title-field", "subtitle-field", "link-to"];
    async render() {
      const rows = await rowsOf(this);
      if (!rows) return;
      const coll = this.a("collection", "");
      const tf = titleField(coll, this.a("title-field", ""));
      const sf = this.a("subtitle-field", "");
      const ul = el("ul", { class: "mn-list-ul" });
      for (const r of rows) {
        const li = el("li", { class: "mn-list-item" + (this.a("link-to", "") ? " mn-clickable" : ""), tabindex: "0" }, el("span", { class: "mn-li-title", text: show(r[tf]) }), sf ? el("span", { class: "mn-li-sub", text: show(r[sf]) }) : null);
        li.addEventListener("click", () => open(this, r));
        li.addEventListener("keydown", (e) => e.key === "Enter" && open(this, r));
        ul.append(li);
      }
      if (!rows.length) ul.append(el("li", { class: "mn-muted", text: "Nothing here yet" }));
      this.textContent = "";
      this.append(ul);
    }
  }
  prop(List, "rows");

  class CardGrid extends Base {
    static attrs = ["collection", "title-field", "text-field", "image-field", "columns", "link-to"];
    async render() {
      const rows = await rowsOf(this);
      if (!rows) return;
      const coll = this.a("collection", "");
      const tf = titleField(coll, this.a("title-field", ""));
      const xf = this.a("text-field", "");
      const imf = this.a("image-field", "");
      const grid = el("div", { class: "mn-grid mn-cols-" + this.a("columns", "3") });
      for (const r of rows) {
        const img = imf && safeUrl(r[imf]);
        const card = el("article", { class: "mn-card mn-clickable", tabindex: "0" }, img ? el("img", { class: "mn-card-img", src: img, alt: "" }) : null, el("h3", { class: "mn-card-title", text: show(r[tf]) }), xf ? el("p", { class: "mn-text mn-muted", text: show(r[xf]) }) : null);
        card.addEventListener("click", () => open(this, r));
        card.addEventListener("keydown", (e) => e.key === "Enter" && open(this, r));
        grid.append(card);
      }
      this.textContent = "";
      this.append(grid);
    }
  }
  prop(CardGrid, "rows");

  class Kanban extends Base {
    static attrs = ["collection", "field", "equals", "title-field", "title"];
    async render() {
      const all = (await rowsOf(this)) || [];
      const f = this.a("field", "");
      const rows = all.filter((r) => !f || String(r[f]) === this.a("equals", ""));
      const tf = titleField(this.a("collection", ""), this.a("title-field", ""));
      this.textContent = "";
      const col = el("section", { class: "mn-kanban", "aria-label": this.a("title", "") }, el("h3", { class: "mn-card-title", text: this.a("title", "") + " (" + rows.length + ")" }));
      for (const r of rows) {
        const c = el("div", { class: "mn-kanban-card mn-clickable", tabindex: "0", text: show(r[tf]) });
        c.addEventListener("click", () => fire(this, "mn-select", r));
        col.append(c);
      }
      this.append(col);
    }
  }
  prop(Kanban, "rows");

  function input(f, value) {
    const id = "mnf-" + Math.random().toString(36).slice(2, 9) + "-" + f.name;
    let inp;
    if (f.type === "longtext") inp = el("textarea", { rows: "4" });
    else if (f.type === "bool") inp = el("input", { type: "checkbox" });
    else if (f.type === "enum" || f.type === "ref") {
      inp = el("select", {}, el("option", { value: "", text: f.required ? "Choose…" : "—" }));
      for (const o of f.options || []) inp.append(el("option", { value: o, text: o }));
      if (f.type === "ref" && host().list)
        host()
          .list(f.ref)
          .then((rs) => {
            const tf = titleField(f.ref, "");
            for (const r of rs) inp.append(el("option", { value: String(r.id), text: show(r[tf]) }));
            if (value !== undefined && value !== null) inp.value = String(value);
          })
          .catch(() => {});
    } else {
      const type = { int: "number", number: "number", email: "email", url: "url", date: "date", datetime: "datetime-local" }[f.type] || "text";
      inp = el("input", { type, step: f.type === "number" ? "any" : null, min: f.type !== "text" && f.min != null && (f.type === "int" || f.type === "number") ? f.min : null, max: (f.type === "int" || f.type === "number") && f.max != null ? f.max : null, maxlength: f.type === "text" && f.max != null ? f.max : null });
    }
    inp.id = id;
    inp.name = f.name;
    if (f.required) inp.required = true;
    if (inp.type === "checkbox") inp.checked = value === true;
    else if (value !== undefined && value !== null) inp.value = String(value);
    const err = el("span", { class: "mn-field-error", id: id + "-err", "data-err": f.name, role: "alert" });
    inp.setAttribute("aria-describedby", err.id);
    return el("div", { class: "mn-field" + (f.type === "bool" ? " mn-field-check" : "") }, el("label", { for: id, text: label(f) + (f.required ? " *" : "") }), inp, err);
  }
  function read(f, form) {
    const inp = form.querySelector('[name="' + f.name + '"]');
    if (!inp) return undefined;
    if (f.type === "bool") return inp.checked;
    if (inp.value === "") return null;
    if (f.type === "int" || f.type === "number" || f.type === "ref") return isNaN(Number(inp.value)) ? inp.value : Number(inp.value);
    return inp.value;
  }

  class RecordForm extends Base {
    static attrs = ["collection", "fields", "mode", "submit-label", "then"];
    async render() {
      const coll = this.a("collection", "");
      const only = list(this.a("fields", ""));
      const fs = fields(coll).filter((f) => !only.length || only.indexOf(f.name) >= 0);
      let rec = this.value && typeof this.value === "object" && Object.keys(this.value).length ? this.value : null;
      if (!rec && this.a("mode", "create") === "edit" && host().get && host().param && host().param("id")) {
        try {
          rec = await host().get(coll, host().param("id"));
        } catch (e) {
          rec = null;
        }
      }
      rec = rec || {};
      const form = el("form", { class: "mn-form", novalidate: true });
      for (const f of fs) form.append(input(f, rec[f.name]));
      const status = el("p", { class: "mn-form-status", role: "status" });
      form.append(el("div", { class: "mn-form-actions" }, el("button", { type: "submit", class: "mn-button mn-primary", text: this.a("submit-label", "Save") })), status);
      form.addEventListener("submit", async (e) => {
        e.preventDefault();
        const next = Object.assign({}, rec);
        for (const f of fs) next[f.name] = read(f, form);
        const errs = validate(coll, next);
        form.querySelectorAll("[data-err]").forEach((s) => (s.textContent = errs[s.getAttribute("data-err")] || ""));
        form.querySelectorAll("[name]").forEach((i) => i.setAttribute("aria-invalid", errs[i.name] ? "true" : "false"));
        if (Object.keys(errs).length) {
          status.textContent = "Please fix the marked fields.";
          const first = form.querySelector('[aria-invalid="true"]');
          if (first) first.focus();
          return;
        }
        try {
          const saved = next.id !== undefined && next.id !== null && host().update ? await host().update(coll, next.id, next) : host().create ? await host().create(coll, next) : next;
          status.textContent = "Saved.";
          fire(this, "mn-submit", saved);
          if (this.a("then", "") && host().go) host().go(this.a("then", ""), { id: saved && saved.id });
        } catch (err) {
          const m = err && err.errors ? err.errors : null;
          if (m) form.querySelectorAll("[data-err]").forEach((s) => (s.textContent = m[s.getAttribute("data-err")] || ""));
          status.textContent = "Could not save: " + (err && err.message ? err.message : err);
        }
      });
      this.textContent = "";
      this.append(form);
    }
  }
  prop(RecordForm, "value");

  class RecordDetail extends Base {
    static attrs = ["collection", "fields"];
    async render() {
      const coll = this.a("collection", "");
      let rec = this.record && Object.keys(this.record).length ? this.record : null;
      if (!rec && host().get && host().param && host().param("id")) {
        try {
          rec = await host().get(coll, host().param("id"));
        } catch (e) {
          rec = null;
        }
      }
      this.textContent = "";
      if (!rec) return void this.append(el("p", { class: "mn-muted", text: "Not found." }));
      const only = list(this.a("fields", ""));
      const dl = el("dl", { class: "mn-detail" });
      for (const f of fields(coll).filter((f) => !only.length || only.indexOf(f.name) >= 0)) dl.append(el("dt", { text: label(f) }), el("dd", { text: show(rec[f.name]) }));
      this.append(dl);
    }
  }
  prop(RecordDetail, "record");

  class LoginForm extends Base {
    static attrs = ["title", "submit-label", "signup"];
    render() {
      const signup = this.a("signup", "false") === "true";
      const f = (name, type, text, auto) => {
        const id = "mnl-" + name + "-" + Math.random().toString(36).slice(2, 7);
        return el("div", { class: "mn-field" }, el("label", { for: id, text }), el("input", { id, name, type, autocomplete: auto, required: true }));
      };
      const status = el("p", { class: "mn-form-status", role: "status" });
      const form = el("form", { class: "mn-form mn-login", novalidate: true }, el("h2", { class: "mn-heading", text: this.a("title", "Sign in") }), signup ? f("name", "text", "Name", "name") : null, f("email", "email", "Email", "email"), f("password", "password", "Password", signup ? "new-password" : "current-password"), el("button", { type: "submit", class: "mn-button mn-primary", text: this.a("submit-label", "Sign in") }), status);
      form.addEventListener("submit", (e) => {
        e.preventDefault();
        const v = { email: form.email.value.trim(), password: form.password.value, name: signup ? form.querySelector('[name="name"]').value.trim() : "" };
        if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(v.email)) return void (status.textContent = "Enter a valid email address.");
        if (v.password.length < 4) return void (status.textContent = "The password needs at least 4 characters.");
        status.textContent = "";
        fire(this, "mn-submit", v);
      });
      this.textContent = "";
      this.append(form);
    }
  }

  class Calendar extends Base {
    static attrs = ["month", "value"];
    render() {
      const now = new Date();
      const m = /^(\d{4})-(\d{2})$/.exec(this._month || this.a("month", "")) || [0, now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0")];
      const y = Number(m[1]);
      const mo = Number(m[2]) - 1;
      const first = new Date(y, mo, 1);
      const days = new Date(y, mo + 1, 0).getDate();
      const lead = (first.getDay() + 6) % 7;
      const value = this.a("value", "");
      const head = el("div", { class: "mn-cal-head" });
      const step = (d) => () => {
        const t = new Date(y, mo + d, 1);
        this._month = t.getFullYear() + "-" + String(t.getMonth() + 1).padStart(2, "0");
        this.render();
      };
      head.append(el("button", { type: "button", class: "mn-cal-nav", "aria-label": "Previous month", text: "‹", onclick: step(-1) }), el("strong", { text: first.toLocaleDateString(undefined, { month: "long", year: "numeric" }) }), el("button", { type: "button", class: "mn-cal-nav", "aria-label": "Next month", text: "›", onclick: step(1) }));
      const grid = el("div", { class: "mn-cal-grid", role: "grid" });
      for (const d of ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]) grid.append(el("span", { class: "mn-cal-dow", text: d }));
      for (let i = 0; i < lead; i++) grid.append(el("span"));
      for (let d = 1; d <= days; d++) {
        const iso = y + "-" + String(mo + 1).padStart(2, "0") + "-" + String(d).padStart(2, "0");
        const b = el("button", { type: "button", class: "mn-cal-day" + (iso === value ? " mn-on" : ""), "aria-pressed": iso === value ? "true" : "false", text: String(d) });
        b.addEventListener("click", () => {
          this.setAttribute("value", iso);
          fire(this, "mn-change", iso);
        });
        grid.append(b);
      }
      this.textContent = "";
      this.append(head, grid);
    }
  }

  class Markdown extends Base {
    static attrs = ["text"];
    render() {
      markdown(this, this._text !== undefined ? this._text : this.a("text", this.textContent));
    }
  }
  prop(Markdown, "text");

  class BarChart extends Base {
    static attrs = ["data", "label", "unit"];
    render() {
      const d = pairs(this._data !== undefined ? this._data : this.a("data", ""));
      const max = Math.max(1, ...d.map((p) => p[1]));
      const w = 300;
      const bw = w / Math.max(1, d.length);
      const s = svg("svg", { viewBox: "0 0 " + w + " 140", role: "img", "aria-label": this.a("label", "Bar chart") });
      d.forEach(([k, v], i) => {
        const h = (v / max) * 98;
        s.append(svg("rect", { class: "mn-bar", x: (i * bw + bw * 0.15).toFixed(1), y: (115 - h).toFixed(1), width: (bw * 0.7).toFixed(1), height: h.toFixed(1), rx: "2" }));
        const t = svg("text", { x: (i * bw + bw / 2).toFixed(1), y: "132", "text-anchor": "middle", class: "mn-axis" });
        t.textContent = k;
        s.append(t);
        const n = svg("text", { x: (i * bw + bw / 2).toFixed(1), y: (112 - h).toFixed(1), "text-anchor": "middle", class: "mn-axis" });
        n.textContent = String(v);
        s.append(n);
      });
      this.textContent = "";
      this.append(el("figcaption", { class: "mn-label", text: this.a("label", "") + (this.a("unit", "") ? " (" + this.a("unit", "") + ")" : "") }), s);
    }
  }
  prop(BarChart, "data");

  class PieChart extends Base {
    static attrs = ["data", "label"];
    render() {
      const d = pairs(this._data !== undefined ? this._data : this.a("data", ""));
      const total = d.reduce((a, p) => a + Math.max(0, p[1]), 0) || 1;
      const s = svg("svg", { viewBox: "0 0 120 120", role: "img", "aria-label": this.a("label", "Pie chart") });
      let a0 = -Math.PI / 2;
      const legend = el("ul", { class: "mn-legend" });
      d.forEach(([k, v], i) => {
        const a1 = a0 + (Math.max(0, v) / total) * Math.PI * 2;
        const large = a1 - a0 > Math.PI ? 1 : 0;
        const p = (a) => (60 + 50 * Math.cos(a)).toFixed(2) + " " + (60 + 50 * Math.sin(a)).toFixed(2);
        s.append(svg("path", { class: "mn-slice mn-slice-" + (i % 6), d: d.length === 1 ? "M60 10 A50 50 0 1 1 59.99 10 Z" : "M60 60 L" + p(a0) + " A50 50 0 " + large + " 1 " + p(a1) + " Z" }));
        legend.append(el("li", {}, el("span", { class: "mn-swatch mn-slice-" + (i % 6) }), k + " " + Math.round((v / total) * 100) + "%"));
        a0 = a1;
      });
      this.textContent = "";
      this.append(el("figcaption", { class: "mn-label", text: this.a("label", "") }), el("div", { class: "mn-pie" }, s, legend));
    }
  }
  prop(PieChart, "data");

  class Pagination extends Base {
    static attrs = ["value", "pages"];
    render() {
      const cur = Math.max(1, Number(this.a("value", "1")) || 1);
      const n = Math.max(1, Number(this.a("pages", "1")) || 1);
      const go = (p) => () => {
        this.setAttribute("value", String(p));
        fire(this, "mn-change", p);
      };
      const nav = el("nav", { class: "mn-pagination", "aria-label": "Pages" });
      nav.append(el("button", { type: "button", text: "‹", "aria-label": "Previous page", disabled: cur <= 1, onclick: go(cur - 1) }));
      const nums = [];
      for (let p = 1; p <= n; p++) if (p === 1 || p === n || Math.abs(p - cur) <= 1) nums.push(p);
      let prev = 0;
      for (const p of nums) {
        if (p - prev > 1) nav.append(el("span", { class: "mn-muted", text: "…" }));
        nav.append(el("button", { type: "button", text: String(p), "aria-current": p === cur ? "page" : null, class: p === cur ? "mn-on" : null, onclick: go(p) }));
        prev = p;
      }
      nav.append(el("button", { type: "button", text: "›", "aria-label": "Next page", disabled: cur >= n, onclick: go(cur + 1) }));
      this.textContent = "";
      this.append(nav);
    }
  }

  class Menu extends Base {
    static attrs = ["label", "items"];
    render() {
      const btn = el("button", { type: "button", class: "mn-button mn-secondary", "aria-haspopup": "menu", "aria-expanded": "false", text: this.a("label", "Menu") + " ▾" });
      const ul = el("ul", { class: "mn-menu-list", role: "menu", hidden: true });
      const close = () => {
        ul.hidden = true;
        btn.setAttribute("aria-expanded", "false");
      };
      for (const it of list(this.a("items", ""))) {
        const b = el("button", { type: "button", role: "menuitem", text: it, tabindex: "-1" });
        b.addEventListener("click", () => {
          close();
          btn.focus();
          fire(this, "mn-select", it);
        });
        ul.append(el("li", { role: "none" }, b));
      }
      btn.addEventListener("click", () => {
        ul.hidden = !ul.hidden;
        btn.setAttribute("aria-expanded", String(!ul.hidden));
        if (!ul.hidden) {
          const f = ul.querySelector("button");
          if (f) f.focus();
        }
      });
      ul.addEventListener("keydown", (e) => {
        const items = Array.from(ul.querySelectorAll("button"));
        const i = items.indexOf(document.activeElement);
        if (e.key === "ArrowDown") (items[i + 1] || items[0]).focus();
        else if (e.key === "ArrowUp") (items[i - 1] || items[items.length - 1]).focus();
        else if (e.key === "Escape") {
          close();
          btn.focus();
        } else return;
        e.preventDefault();
      });
      this.addEventListener("focusout", (e) => !this.contains(e.relatedTarget) && close());
      this.textContent = "";
      this.append(btn, ul);
    }
  }

  // ---- for the framework targets (the plain HTML runtime has its own versions)
  class Gauge extends Base {
    static attrs = ["value", "min", "max", "unit", "decimals", "label"];
    render() {
      const min = Number(this.a("min", "0"));
      const max = Number(this.a("max", "100"));
      const v = Number(this.a("value", "0"));
      const pct = max === min ? 0 : Math.max(0, Math.min(1, (v - min) / (max - min))) * 100;
      const s = svg("svg", { viewBox: "0 0 120 70", "aria-hidden": "true" });
      s.append(svg("path", { class: "mn-gauge-track", d: "M10 64 A50 50 0 0 1 110 64" }), svg("path", { class: "mn-gauge-fill", d: "M10 64 A50 50 0 0 1 110 64", pathLength: "100", "stroke-dasharray": pct.toFixed(1) + " 100" }));
      this.className = "mn-gauge";
      this.setAttribute("role", "meter");
      this.setAttribute("aria-valuenow", String(v));
      this.setAttribute("aria-label", this.a("label", ""));
      this.textContent = "";
      this.append(s, el("div", { class: "mn-gauge-val" }, el("span", { text: v.toFixed(Number(this.a("decimals", "0"))) }), el("span", { class: "mn-unit", text: this.a("unit", "") })), el("div", { class: "mn-label", text: this.a("label", "") }));
    }
  }
  class LineChart extends Base {
    static attrs = ["value", "points", "min", "max", "unit", "label"];
    attributeChangedCallback(name) {
      if (name === "value" && this._on) {
        this._s = (this._s || []).concat(Number(this.a("value", "0"))).slice(-Number(this.a("points", "40")));
      }
      if (this._on) this.render();
    }
    render() {
      const s = this._s || (this._s = [Number(this.a("value", "0"))]);
      const n = Number(this.a("points", "40"));
      let lo = Number(this.a("min", "0"));
      let hi = Number(this.a("max", "0"));
      if (lo === hi) {
        lo = Math.min(...s);
        hi = Math.max(...s);
        if (lo === hi) {
          lo -= 1;
          hi += 1;
        }
      }
      const pts = s.map((y, i) => ((i / Math.max(1, n - 1)) * 200).toFixed(1) + "," + (58 - Math.max(0, Math.min(1, (y - lo) / (hi - lo))) * 56).toFixed(1)).join(" ");
      const g = svg("svg", { viewBox: "0 0 200 60", preserveAspectRatio: "none", role: "img", "aria-label": this.a("label", "") + " chart" });
      g.append(svg("polyline", { class: "mn-line", points: pts }));
      this.className = "mn-chart";
      this.textContent = "";
      this.append(el("figcaption", { text: this.a("label", "") + " " + Math.round(s[s.length - 1] * 100) / 100 + " " + this.a("unit", "") }), g);
    }
  }
  class Log extends Base {
    static attrs = ["value", "lines", "label"];
    attributeChangedCallback(name) {
      if (name === "value" && this._on && this.a("value", "")) this._t = (this._t ? this._t + "\n" : "") + this.a("value", "");
      if (this._on) this.render();
    }
    render() {
      const t = (this._t || "").split("\n").slice(-Number(this.a("lines", "50"))).join("\n");
      this._t = t;
      this.className = "mn-field";
      this.textContent = "";
      const pre = el("pre", { class: "mn-log", role: "log", "aria-live": "polite", text: t });
      this.append(el("div", { class: "mn-label", text: this.a("label", "") }), pre);
      pre.scrollTop = pre.scrollHeight;
    }
  }
  class Joystick extends Base {
    static attrs = ["mode", "label"];
    render() {
      if (this._built) return;
      this._built = true;
      const clamp = (v) => Math.max(-100, Math.min(100, v));
      let x = 0,
        y = 0,
        last = 0;
      const out = el("output", { text: "0, 0" });
      const knob = el("div", { class: "mn-knob" });
      const send = (nx, ny, force) => {
        x = nx;
        y = ny;
        knob.style.transform = "translate(" + x * 0.35 + "px," + -y * 0.35 + "px)";
        out.textContent = Math.round(x) + ", " + Math.round(y);
        const now = Date.now();
        if (force || now - last > 100) {
          last = now;
          fire(this, "mn-change", { x: Math.round(x), y: Math.round(y) });
        }
      };
      const release = () => {
        send(0, 0, true);
        fire(this, "mn-release", { x: 0, y: 0 });
      };
      let pad;
      if (this.a("mode", "stick") === "dpad") {
        pad = el("div", { class: "mn-joystick mn-dpad", role: "group", "aria-label": this.a("label", "") });
        for (const [n, dx, dy, g] of [["Up", 0, 100, "▲"], ["Left", -100, 0, "◀"], ["Right", 100, 0, "▶"], ["Down", 0, -100, "▼"]]) {
          const b = el("button", { type: "button", "data-dir": dx + "," + dy, "aria-label": n, text: g });
          b.addEventListener("pointerdown", () => send(dx, dy, true));
          b.addEventListener("pointerup", release);
          pad.append(b);
        }
      } else {
        pad = el("div", { class: "mn-joystick mn-stick", tabindex: "0", role: "application", "aria-label": this.a("label", "") + ": arrow keys move, space recentres" }, knob);
        const move = (e) => {
          const r = pad.getBoundingClientRect();
          const px = ((e.clientX - r.left) / r.width) * 2 - 1;
          const py = -(((e.clientY - r.top) / r.height) * 2 - 1);
          const len = Math.hypot(px, py);
          const k = len > 1 ? 1 / len : 1;
          send(px * k * 100, py * k * 100, false);
        };
        pad.addEventListener("pointerdown", (e) => {
          pad.setPointerCapture(e.pointerId);
          move(e);
        });
        pad.addEventListener("pointermove", (e) => pad.hasPointerCapture(e.pointerId) && move(e));
        pad.addEventListener("pointerup", release);
        pad.addEventListener("keydown", (e) => {
          const k = { ArrowUp: [0, 25], ArrowDown: [0, -25], ArrowLeft: [-25, 0], ArrowRight: [25, 0] }[e.key];
          if (k) {
            e.preventDefault();
            send(clamp(x + k[0]), clamp(y + k[1]), true);
          } else if (e.key === " ") {
            e.preventDefault();
            release();
          }
        });
      }
      this.className = "mn-field mn-joystick-wrap";
      this.append(el("span", { class: "mn-label", text: this.a("label", "") }), pad, out);
    }
  }

  const defs = { "mn-data-table": DataTable, "mn-list": List, "mn-card-grid": CardGrid, "mn-kanban": Kanban, "mn-record-form": RecordForm, "mn-record-detail": RecordDetail, "mn-login-form": LoginForm, "mn-calendar": Calendar, "mn-markdown": Markdown, "mn-bar-chart": BarChart, "mn-pie-chart": PieChart, "mn-pagination": Pagination, "mn-menu": Menu, "mn-gauge": Gauge, "mn-line-chart": LineChart, "mn-log": Log, "mn-joystick": Joystick };
  for (const k in defs) customElements.define(k, defs[k]);
  window.MN_ELEMENTS = { validate, markdown };
})();
