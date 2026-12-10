// Maker's Notebook UI runtime: state, bindings, events and handlers for a
// generated page. Hand-written, no dependencies, no inline event handlers.
// It reads the page's <script type="application/json" id="mn-config">.
(function () {
  "use strict";
  const cfg = JSON.parse(document.getElementById("mn-config").textContent);
  const types = cfg.types || {};
  const nodes = cfg.nodes || {};
  const handlers = cfg.handlers || {};
  const base = cfg.api_base || "";
  const remote = cfg.backend !== "sim";
  const state = {};
  const subs = {};
  const MN = (window.MN = window.MN || {});
  MN.custom = MN.custom || {};
  MN.state = state;

  function coerce(t, v) {
    if (t === "list") return Array.isArray(v) ? v : [];
    if (t === "record") return v && typeof v === "object" && !Array.isArray(v) ? v : {};
    if (t === "bool") return v === true || v === "true" || v === 1 || v === "1" || v === "on";
    if (t === "int") return Math.round(Number(v)) || 0;
    if (t === "number") return Number(v) || 0;
    return v == null ? "" : String(v);
  }
  function wire(v) {
    return typeof v === "boolean" ? (v ? "1" : "0") : String(v);
  }
  const enc = encodeURIComponent;

  // ---- state
  function sub(name, fn) {
    (subs[name] = subs[name] || []).push(fn);
  }
  /** from: "ui" (posts to the device), "local" (no post), "device", "init" */
  function set(name, v, from) {
    if (!(name in types)) return;
    v = coerce(types[name], v);
    const changed = state[name] !== v || typeof v === "object";
    state[name] = v;
    (subs[name] || []).forEach((fn) => fn(v, changed, from));
    if (remote && (from === undefined || from === "ui") && typeof v !== "object") post("/api/set?name=" + enc(name) + "&value=" + enc(wire(v)));
  }
  MN.set = (name, v) => set(name, v, "ui");
  MN.get = (name) => state[name];

  // ---- device link (same JSON API on every device target)
  let queue = Promise.resolve();
  const statusEl = () => document.getElementById("mn-status");
  function online(ok) {
    const s = statusEl();
    if (s) {
      s.textContent = ok ? "connected" : "offline";
      s.className = "mn-status " + (ok ? "mn-ok" : "mn-off");
    }
  }
  function applyState(obj) {
    if (!obj || typeof obj !== "object") return;
    online(true);
    for (const k of Object.keys(obj)) set(k, obj[k], "device");
  }
  function post(path) {
    queue = queue
      .then(() => fetch(base + path, { method: "POST" }))
      .then((r) => (r.ok ? r.json() : null))
      .then(applyState)
      .catch(() => online(false));
    return queue;
  }
  function poll() {
    fetch(base + "/api/state")
      .then((r) => r.json())
      .then(applyState)
      .catch(() => online(false))
      .then(() => setTimeout(poll, cfg.poll_ms || 1000));
  }

  // ---- simulated device (preview, or no device configured)
  function log(msg) {
    console.info("[device] " + msg);
    const el = document.getElementById("mn-simlog");
    if (!el) return;
    const line = document.createElement("div");
    line.textContent = msg;
    el.appendChild(line);
    while (el.childNodes.length > 40) el.removeChild(el.firstChild);
    el.scrollTop = el.scrollHeight;
  }
  MN.log = log;
  const simRaw = {};
  function simulate(id, h, value) {
    const p = h.params;
    if (h.kind === "gpio_write") {
      const v = p.var ? state[p.var] : p.value !== undefined ? p.value : value;
      log((p.mode === "pwm" ? "PWM GPIO " + p.pin + " duty " : "GPIO " + p.pin + " = ") + wire(v));
    } else if (h.kind === "gpio_read") {
      let raw;
      if (p.mode === "analog") {
        const last = simRaw[id] === undefined ? 2048 : simRaw[id];
        raw = Math.max(0, Math.min(4095, Math.round(last + (Math.random() - 0.5) * 400)));
      } else raw = Math.random() < 0.5 ? 0 : 1;
      simRaw[id] = raw;
      set(p.var, raw * (p.scale === undefined ? 1 : p.scale) + (p.offset || 0), "device");
    } else log("handler " + id + " runs on the device");
  }

  // ---- handlers
  const sockets = {};
  function socket(url) {
    let s = sockets[url];
    if (s && s.readyState <= 1) return s;
    s = sockets[url] = new WebSocket(url);
    s.onmessage = (e) => {
      try {
        const m = JSON.parse(e.data);
        if (m && m.set) for (const k of Object.keys(m.set)) set(k, m.set[k], "device");
      } catch (_) {
        /* not for us */
      }
    };
    return s;
  }
  function run(id, value) {
    const h = handlers[id];
    if (!h) return;
    const p = h.params;
    if (h.side === "device") {
      if (remote) post("/api/event?h=" + enc(id) + "&v=" + enc(value === undefined ? "" : wire(value)));
      else simulate(id, h, value);
      return;
    }
    switch (h.kind) {
      case "set_state": {
        const op = p.op || (p.value !== undefined ? "set" : "from_event");
        const cur = state[p.var];
        const step = p.step === undefined ? 1 : Number(p.step);
        if (op === "toggle") set(p.var, !cur);
        else if (op === "inc") set(p.var, Number(cur) + step);
        else if (op === "dec") set(p.var, Number(cur) - step);
        else if (op === "set") set(p.var, p.value);
        else set(p.var, value);
        break;
      }
      case "navigate": {
        const params = {};
        for (const k of Object.keys(p.params || {})) params[k] = state[p.params[k]];
        go(p.page, params);
        break;
      }
      case "crud":
        crud(id, p, value);
        break;
      case "validate": {
        const errs = validateRec(p.collection, state[p.record_var] || {});
        if (p.errors_var) set(p.errors_var, Object.keys(errs).map((k) => k + " " + errs[k]).join("\n"), "ui");
        break;
      }
      case "toast":
        toast(p.message, p.tone);
        break;
      case "auth_login": {
        const v = value && typeof value === "object" ? value : {};
        const email = p.email_var ? state[p.email_var] : v.email;
        const pass = p.password_var ? state[p.password_var] : v.password;
        authProvider()
          .login(String(email || ""), String(pass || ""), v.name || "")
          .then((user) => {
            MN.user = user;
            if (p.user_var) set(p.user_var, types[p.user_var] === "record" ? user : user.email, "ui");
            if (p.then) go(p.then, {});
          })
          .catch((e) => toast(String(e && e.message ? e.message : e), "danger"));
        break;
      }
      case "auth_logout":
        authProvider()
          .logout()
          .then(() => {
            MN.user = null;
            if (p.user_var) set(p.user_var, types[p.user_var] === "record" ? {} : "", "ui");
            if (p.then) go(p.then, {});
          });
        break;
      case "fetch_json":
        fetch(p.url)
          .then((r) => r.json())
          .then((j) => {
            let x = j;
            for (const k of String(p.path || "").split(".").filter(Boolean)) x = x == null ? x : x[k];
            const map = p.map || {};
            const pick = (o) => {
              if (!Object.keys(map).length) return o;
              const out = {};
              for (const k of Object.keys(map)) {
                let y = o;
                for (const s of String(map[k]).split(".").filter(Boolean)) y = y == null ? y : y[s];
                out[k] = y;
              }
              return out;
            };
            set(p.var, Array.isArray(x) ? x.map(pick) : x && typeof x === "object" ? pick(x) : x, "ui");
          })
          .catch((e) => log("fetch_json " + id + ": " + e));
        break;
      case "http_call": {
        const init = { method: p.method || "GET" };
        if (p.body_var && init.method !== "GET") init.body = String(state[p.body_var]);
        fetch(p.url, init)
          .then((r) => r.text())
          .then((t) => p.var && set(p.var, t, "ui"))
          .catch((e) => log("http_call " + id + ": " + e));
        break;
      }
      case "ws_send": {
        const s = socket(p.url);
        const msg = JSON.stringify({ handler: id, value: value, state: state });
        if (s.readyState === 1) s.send(msg);
        else s.addEventListener("open", () => s.send(msg), { once: true });
        break;
      }
      case "custom_code":
        if (MN.custom[id]) MN.custom[id](value, MN);
        else log("custom code " + id + " runs here in the generated app");
        break;
      case "gpio_write":
      case "gpio_read":
        simulate(id, h, value);
        break;
    }
  }
  MN.run = run;

  // ---- pages and routes (#/path in one-page apps, real files in static sites)
  const routes = cfg.routes || [];
  let params = {};
  MN.params = params;
  function fill(path, ps) {
    return path.replace(/:([a-z_][a-z0-9_]*)/g, (_, k) => encodeURIComponent(ps && ps[k] !== undefined ? ps[k] : ""));
  }
  function match(path) {
    for (const r of routes) {
      const a = r.path.split("/");
      const b = path.split("/");
      if (a.length !== b.length) continue;
      const ps = {};
      let ok = true;
      for (let i = 0; i < a.length; i++) {
        if (a[i].startsWith(":")) ps[a[i].slice(1)] = decodeURIComponent(b[i]);
        else if (a[i] !== b[i]) ok = false;
      }
      if (ok) return { r, ps };
    }
    return null;
  }
  function href(page, ps) {
    const r = routes.find((x) => x.id === page);
    if (!r) return "#";
    if (cfg.router === "static") {
      const here = (routes.find((x) => x.id === cfg.page) || { path: "/" }).path;
      const up = "../".repeat(here.split("/").filter(Boolean).length);
      const p = fill(r.path, ps).replace(/^\/|\/$/g, "");
      return up + (p ? p + "/" : "") + "index.html";
    }
    return "#" + fill(r.path, ps);
  }
  function go(page, ps) {
    if (!routes.length || cfg.router === undefined) return show(page);
    const h = href(page, ps);
    if (cfg.router === "static") location.href = h;
    else if (location.hash === h) route();
    else location.hash = h;
  }
  function show(page) {
    let any = false;
    document.querySelectorAll("[data-page]").forEach((s) => {
      s.hidden = s.getAttribute("data-page") !== page;
      any = any || !s.hidden;
    });
    document.querySelectorAll("[data-goto]").forEach((b) => b.setAttribute("aria-current", b.getAttribute("data-goto") === page ? "page" : "false"));
    const r = routes.find((x) => x.id === page);
    const app = document.querySelector(".mn-app");
    if (app) app.setAttribute("data-layout", r && r.layout === false ? "false" : "true");
    if (r && cfg.router === "hash") document.title = r.title + (cfg.app ? "" : "");
    const sec = document.querySelector('[data-page="' + page + '"]');
    if (sec) sec.querySelectorAll("mn-data-table, mn-list, mn-card-grid, mn-kanban, mn-record-form, mn-record-detail").forEach((e) => e.render && e.render());
    return any;
  }
  function route() {
    const path = (location.hash || "").replace(/^#/, "") || "/";
    const m = match(path) || (cfg.start ? { r: routes.find((x) => x.id === cfg.start), ps: {} } : null) || { r: routes[0], ps: {} };
    if (!m.r) return;
    params = m.ps;
    MN.params = params;
    show(m.r.id);
    const main = document.getElementById("mn-main");
    if (main && routed) main.focus({ preventScroll: true });
    routed = true;
  }
  let routed = false;
  MN.go = go;

  // ---- data: collections in memory, the browser, the seed (read only) or a backend
  const data = cfg.data || null;
  const schema = data ? data.schema : { collections: {} };
  function validateRec(coll, rec) {
    return window.MN_ELEMENTS ? window.MN_ELEMENTS.validate(coll, rec) : {};
  }
  const mem = {};
  function table(coll) {
    if (mem[coll]) return mem[coll];
    let rows = null;
    const key = "mn:" + (cfg.app || "app") + ":" + coll;
    if (data && data.mode === "local") {
      try {
        rows = JSON.parse(localStorage.getItem(key) || "null");
      } catch (e) {
        rows = null;
      }
    }
    mem[coll] = rows || JSON.parse(JSON.stringify((data && data.seed && data.seed[coll]) || []));
    return mem[coll];
  }
  function save(coll) {
    if (data && data.mode === "local") {
      try {
        localStorage.setItem("mn:" + (cfg.app || "app") + ":" + coll, JSON.stringify(mem[coll]));
      } catch (e) {
        /* storage full or blocked: keep in memory */
      }
    }
  }
  async function rest(method, path, body) {
    const r = await fetch((data.base || "/api") + path, { method, headers: body ? { "Content-Type": "application/json" } : {}, body: body ? JSON.stringify(body) : undefined });
    if (r.status === 422) {
      const j = await r.json();
      const e = new Error("invalid");
      e.errors = j.errors;
      throw e;
    }
    if (!r.ok) throw new Error(r.status + " " + r.statusText);
    return r.status === 204 ? null : r.json();
  }
  const local = () => !data || data.mode !== "rest";
  const readonly = () => data && data.mode === "seed";
  const store = {
    schema,
    async list(coll) {
      return local() ? table(coll).slice() : rest("GET", "/" + coll);
    },
    async get(coll, id) {
      if (!local()) return rest("GET", "/" + coll + "/" + encodeURIComponent(id));
      const r = table(coll).find((x) => String(x.id) === String(id));
      if (!r) throw new Error("not found");
      return r;
    },
    async create(coll, rec) {
      const errs = validateRec(coll, rec);
      if (Object.keys(errs).length) throw Object.assign(new Error("invalid"), { errors: errs });
      if (!local()) return rest("POST", "/" + coll, rec);
      if (readonly()) throw new Error("this site is read-only");
      const t = table(coll);
      const out = Object.assign({}, rec, { id: t.reduce((m, x) => Math.max(m, Number(x.id) || 0), 0) + 1 });
      t.push(out);
      save(coll);
      return out;
    },
    async update(coll, id, rec) {
      const errs = validateRec(coll, rec);
      if (Object.keys(errs).length) throw Object.assign(new Error("invalid"), { errors: errs });
      if (!local()) return rest("PUT", "/" + coll + "/" + encodeURIComponent(id), rec);
      if (readonly()) throw new Error("this site is read-only");
      const t = table(coll);
      const i = t.findIndex((x) => String(x.id) === String(id));
      if (i < 0) throw new Error("not found");
      t[i] = Object.assign({}, rec, { id: t[i].id });
      save(coll);
      return t[i];
    },
    async remove(coll, id) {
      if (!local()) return rest("DELETE", "/" + coll + "/" + encodeURIComponent(id));
      if (readonly()) throw new Error("this site is read-only");
      mem[coll] = table(coll).filter((x) => String(x.id) !== String(id));
      save(coll);
      return null;
    },
    href,
    go,
    param: (k) => params[k],
  };
  window.MN_HOST = store;
  MN.data = store;
  function crud(id, p, value) {
    const idOf = () => (p.id_var ? state[p.id_var] : p.id_param ? params[p.id_param] : state[p.record_var] && state[p.record_var].id);
    const done = (v) => {
      if (p.var) set(p.var, v, "ui");
      refreshData(p.collection);
    };
    const fail = (e) => toast(e && e.errors ? Object.keys(e.errors).map((k) => k + " " + e.errors[k]).join("; ") : String(e && e.message ? e.message : e), "danger");
    const rec = p.record_var ? state[p.record_var] : value && typeof value === "object" ? value : {};
    const a = p.action;
    const job = a === "list" ? store.list(p.collection) : a === "get" ? store.get(p.collection, idOf()) : a === "create" ? store.create(p.collection, rec) : a === "update" ? store.update(p.collection, idOf() || rec.id, rec) : store.remove(p.collection, idOf() || rec.id);
    job.then(done, fail);
  }
  function refreshData(coll) {
    document.querySelectorAll('[collection="' + coll + '"]').forEach((e) => e.render && !e.closest("[hidden]") && e.render());
  }

  // ---- toasts and sign-in
  function toast(msg, tone) {
    let area = document.querySelector(".mn-toasts");
    if (!area) {
      area = document.createElement("div");
      area.className = "mn-toasts mn-toasts-bottom-right";
      area.setAttribute("role", "status");
      area.setAttribute("aria-live", "polite");
      document.body.appendChild(area);
    }
    const t = document.createElement("div");
    t.className = "mn-toast mn-tone-" + (tone || "info");
    t.textContent = msg;
    area.appendChild(t);
    setTimeout(() => t.remove(), 4000);
  }
  MN.toast = toast;
  /** The stub provider; app.js may set MN.authProvider (see its INTEGRATION POINT). */
  function authProvider() {
    return (
      MN.authProvider || {
        login(email, password, name) {
          if (!/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(email)) return Promise.reject(new Error("Enter a valid email address."));
          if (String(password).length < 4) return Promise.reject(new Error("Wrong email or password."));
          const user = { email, name: name || email.split("@")[0] };
          try {
            sessionStorage.setItem("mn:user", JSON.stringify(user));
          } catch (e) {
            /* private mode */
          }
          return Promise.resolve(user);
        },
        logout() {
          try {
            sessionStorage.removeItem("mn:user");
          } catch (e) {
            /* private mode */
          }
          return Promise.resolve();
        },
      }
    );
  }

  // ---- components
  function fmt(v, d) {
    if (typeof v === "number" && d !== undefined && d !== null) return v.toFixed(d);
    if (typeof v === "number") return String(Math.round(v * 100) / 100);
    return String(v);
  }
  function part(el, name) {
    return el.getAttribute("data-part") === name ? el : el.querySelector('[data-part="' + name + '"]');
  }
  function text(el, name, v) {
    const p = part(el, name);
    if (p) p.textContent = v;
  }
  const clamp = (x, a, b) => Math.max(a, Math.min(b, x));
  const series = {};

  function render(id, el, n, prop, v, changed, from) {
    const P = n.p;
    switch (n.t + "." + prop) {
      case "toggle.value":
      case "checkbox.value":
        el.querySelector("input").checked = !!v;
        el.querySelector("input").setAttribute("aria-checked", String(!!v));
        return;
      case "slider.value":
        el.querySelector("input").value = v;
        text(el, "value-text", fmt(v));
        return;
      case "number_input.value":
      case "text_input.value":
      case "color_picker.value":
        if (document.activeElement !== el.querySelector("input")) el.querySelector("input").value = v;
        return;
      case "select.value":
        el.querySelector("select").value = v;
        return;
      case "radio.value":
        el.querySelectorAll("input").forEach((i) => (i.checked = i.value === String(v)));
        return;
      case "select.options":
      case "radio.options":
        P.options = String(v).split(",").map((s) => s.trim()).filter(Boolean);
        rebuildOptions(id, el, n);
        return;
      case "button.disabled":
        el.disabled = !!v;
        return;
      case "modal.open":
        el.hidden = !v;
        if (v) {
          const f = el.querySelector("button, input, select, textarea");
          if (f) f.focus();
        }
        return;
      case "gauge.value": {
        const pct = P.max === P.min ? 0 : clamp((Number(v) - P.min) / (P.max - P.min), 0, 1) * 100;
        el.querySelector(".mn-gauge-fill").setAttribute("stroke-dasharray", pct.toFixed(1) + " 100");
        el.setAttribute("aria-valuenow", String(v));
        text(el, "value-text", fmt(Number(v), P.decimals));
        return;
      }
      case "readout.value":
        text(el, "value-text", typeof v === "number" ? fmt(v, P.decimals) : String(v));
        return;
      case "progress.value":
        el.querySelector("progress").value = Number(v);
        text(el, "value-text", Math.round((Number(v) / (P.max || 1)) * 100) + "%");
        return;
      case "led.value":
        el.classList.toggle("mn-on", !!v);
        text(el, "state", v ? "on" : "off");
        return;
      case "led.color":
        el.className = el.className.replace(/mn-led-\w+/, "mn-led-" + v);
        return;
      case "chart.value": {
        if (!changed && from !== "device") return;
        const s = (series[id] = series[id] || []);
        s.push(Number(v));
        while (s.length > P.points) s.shift();
        let lo = P.min,
          hi = P.max;
        if (lo === hi) {
          lo = Math.min.apply(null, s);
          hi = Math.max.apply(null, s);
          if (lo === hi) {
            lo -= 1;
            hi += 1;
          }
        }
        const pts = s.map((y, i) => ((i / Math.max(1, P.points - 1)) * 200).toFixed(1) + "," + (58 - clamp((y - lo) / (hi - lo), 0, 1) * 56).toFixed(1));
        el.querySelector("polyline").setAttribute("points", pts.join(" "));
        text(el, "value-text", fmt(Number(v)));
        return;
      }
      case "log.value": {
        if (!changed || v === "") return;
        const pre = el.querySelector("pre");
        const lines = (pre.textContent ? pre.textContent.split("\n") : []).concat(String(v).split("\n"));
        pre.textContent = lines.slice(-P.lines).join("\n");
        pre.scrollTop = pre.scrollHeight;
        return;
      }
      case "table.value":
        rebuildRows(el, String(v));
        return;
      case "joystick.x":
      case "joystick.y":
        P[prop] = Number(v);
        placeKnob(el, P);
        return;
      case "progress.max":
        el.querySelector("progress").max = Number(v);
        return;
      case "image.src":
        el.src = /^\s*javascript:/i.test(String(v)) ? "" : String(v);
        return;
      case "textarea.value":
      case "search_box.value":
      case "date_picker.value": {
        const i = el.querySelector("input, textarea");
        if (document.activeElement !== i) i.value = v;
        return;
      }
      case "markdown.text":
        el.text = String(v);
        return;
      case "bar_chart.data":
      case "pie_chart.data":
        el.data = String(v);
        return;
      case "list.rows":
      case "card_grid.rows":
      case "data_table.rows":
      case "kanban_column.rows":
        el.rows = Array.isArray(v) ? v : [];
        return;
      case "collection_form.value":
        el.value = v;
        return;
      case "record_detail.record":
        el.record = v;
        return;
      case "pagination.value":
      case "pagination.pages":
      case "calendar_month.value":
      case "calendar_month.month":
      case "menu.label":
      case "menu.items":
        el.setAttribute(prop, String(v));
        return;
      case "stepper.value":
        el.querySelectorAll(".mn-step").forEach((li, i) => {
          li.classList.toggle("mn-done", i < Number(v));
          li.classList.toggle("mn-current", i === Number(v));
          if (i === Number(v)) li.setAttribute("aria-current", "step");
          else li.removeAttribute("aria-current");
        });
        return;
      case "badge.tone":
      case "alert.tone":
        el.className = el.className.replace(/mn-tone-\w+/, "mn-tone-" + v);
        return;
      case "stat_tile.trend":
        el.querySelector(".mn-stat-delta").className = "mn-stat-delta mn-trend-" + v;
        return;
    }
    text(el, prop, typeof v === "number" ? fmt(v, P.decimals) : String(v));
  }

  function rebuildOptions(id, el, n) {
    const P = n.p;
    const cur = state[n.b.value] !== undefined ? state[n.b.value] : P.value;
    if (n.t === "select") {
      const s = el.querySelector("select");
      s.textContent = "";
      for (const o of P.options) {
        const opt = document.createElement("option");
        opt.value = opt.textContent = o;
        s.appendChild(opt);
      }
      s.value = cur;
    } else {
      el.querySelectorAll("label").forEach((l) => l.remove());
      for (const o of P.options) {
        const l = document.createElement("label");
        const i = document.createElement("input");
        i.type = "radio";
        i.name = id;
        i.value = o;
        i.checked = o === String(cur);
        const t = document.createElement("span");
        t.textContent = o;
        l.append(i, " ", t);
        el.appendChild(l);
      }
    }
  }

  function rebuildRows(el, csv) {
    const tb = el.querySelector("tbody");
    tb.textContent = "";
    for (const line of csv.split("\n")) {
      if (!line.trim()) continue;
      const tr = document.createElement("tr");
      for (const cell of line.split(",")) {
        const td = document.createElement("td");
        td.textContent = cell.trim();
        tr.appendChild(td);
      }
      tb.appendChild(tr);
    }
  }

  function placeKnob(el, P) {
    const k = el.querySelector(".mn-knob");
    if (k) k.style.transform = "translate(" + clamp(P.x, -100, 100) * 0.35 + "px," + -clamp(P.y, -100, 100) * 0.35 + "px)";
    text(el, "xy", Math.round(P.x) + ", " + Math.round(P.y));
  }

  /** A component changed its value: write the bound variable, then run the event's handler. */
  function emit(n, event, value) {
    const h = n.e[event];
    if (h) run(h, value);
  }
  function write(n, prop, value, from) {
    if (n.b[prop]) set(n.b[prop], value, from || "ui");
    else n.p[prop] = value;
  }

  function wire_(id, el, n) {
    const input = el.querySelector("input, select");
    switch (n.t) {
      case "button":
        el.addEventListener("click", () => emit(n, "click"));
        break;
      case "toggle":
      case "checkbox":
        input.addEventListener("change", () => {
          write(n, "value", input.checked);
          emit(n, "change", input.checked);
        });
        break;
      case "slider":
        input.addEventListener("input", () => {
          text(el, "value-text", input.value);
          write(n, "value", Number(input.value), "local");
        });
        input.addEventListener("change", () => {
          write(n, "value", Number(input.value));
          emit(n, "change", Number(input.value));
        });
        break;
      case "number_input": {
        const commit = (v) => {
          v = clamp(v, n.p.min, n.p.max);
          input.value = v;
          write(n, "value", v);
          emit(n, "change", v);
        };
        input.addEventListener("change", () => commit(Number(input.value)));
        el.querySelectorAll("[data-step]").forEach((b) => b.addEventListener("click", () => commit(Number(input.value) + Number(b.getAttribute("data-step")) * (n.p.step || 1))));
        break;
      }
      case "text_input":
        input.addEventListener("change", () => {
          write(n, "value", input.value);
          emit(n, "change", input.value);
        });
        input.addEventListener("keydown", (e) => {
          if (e.key === "Enter") {
            write(n, "value", input.value);
            emit(n, "submit", input.value);
          }
        });
        break;
      case "select":
      case "color_picker":
        input.addEventListener("change", () => {
          write(n, "value", input.value);
          emit(n, "change", input.value);
        });
        break;
      case "radio":
        el.addEventListener("change", (e) => {
          const v = e.target.value;
          write(n, "value", v);
          emit(n, "change", v);
        });
        break;
      case "file_upload":
        input.addEventListener("change", () => {
          const f = input.files && input.files[0];
          if (!f) return;
          f.slice(0, 262144).text().then((t) => {
            write(n, "value", t);
            emit(n, "change", f.name);
          });
        });
        break;
      case "form":
        el.addEventListener("submit", (e) => {
          e.preventDefault();
          emit(n, "submit");
        });
        break;
      case "modal": {
        const close = () => {
          write(n, "open", false);
          el.hidden = true;
          emit(n, "close");
        };
        el.querySelector("[data-close]").addEventListener("click", close);
        el.addEventListener("keydown", (e) => e.key === "Escape" && close());
        break;
      }
      case "tabs": {
        const tabs = Array.from(el.querySelectorAll(':scope > [role="tablist"] > [role="tab"]'));
        const panels = Array.from(el.querySelectorAll(':scope > [role="tabpanel"]'));
        const pick = (i) => {
          tabs.forEach((t, j) => {
            t.setAttribute("aria-selected", String(i === j));
            t.tabIndex = i === j ? 0 : -1;
          });
          panels.forEach((p, j) => (p.hidden = i !== j));
        };
        tabs.forEach((t, i) => {
          t.addEventListener("click", () => pick(i));
          t.addEventListener("keydown", (e) => {
            const d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
            if (!d) return;
            const j = (i + d + tabs.length) % tabs.length;
            pick(j);
            tabs[j].focus();
          });
        });
        break;
      }
      case "textarea":
      case "date_picker": {
        const i = el.querySelector("input, textarea");
        i.addEventListener("change", () => {
          write(n, "value", i.value);
          emit(n, "change", i.value);
        });
        break;
      }
      case "search_box": {
        const i = el.querySelector("input");
        i.addEventListener("input", () => {
          write(n, "value", i.value);
          emit(n, "change", i.value);
        });
        i.addEventListener("keydown", (e) => e.key === "Enter" && emit(n, "submit", i.value));
        break;
      }
      case "accordion": {
        const heads = Array.from(el.querySelectorAll(":scope > .mn-acc-item > .mn-acc-h > button"));
        heads.forEach((b) =>
          b.addEventListener("click", () => {
            const open = b.getAttribute("aria-expanded") !== "true";
            if (open && !n.p.multiple) heads.forEach((o) => o !== b && (o.setAttribute("aria-expanded", "false"), (document.getElementById(o.getAttribute("aria-controls")).hidden = true)));
            b.setAttribute("aria-expanded", String(open));
            document.getElementById(b.getAttribute("aria-controls")).hidden = !open;
          }),
        );
        break;
      }
      case "navbar": {
        const t = el.querySelector(".mn-nav-toggle");
        t.addEventListener("click", () => {
          const open = !el.classList.contains("mn-open");
          el.classList.toggle("mn-open", open);
          t.setAttribute("aria-expanded", String(open));
        });
        el.querySelectorAll("a").forEach((a) => a.addEventListener("click", () => el.classList.remove("mn-open")));
        break;
      }
      case "chip": {
        const x = el.querySelector(".mn-chip-x");
        if (x) x.addEventListener("click", () => emit(n, "close", n.p.text));
        break;
      }
      case "alert": {
        const x = el.querySelector(".mn-alert-x");
        if (x)
          x.addEventListener("click", () => {
            el.hidden = true;
            emit(n, "close");
          });
        break;
      }
      case "hero": {
        const c = el.querySelector("[data-cta]");
        if (c) c.addEventListener("click", () => emit(n, "click"));
        break;
      }
      case "empty_state": {
        const c = el.querySelector("[data-action]");
        if (c) c.addEventListener("click", () => emit(n, "click"));
        break;
      }
      case "list_item":
        el.addEventListener("click", () => emit(n, "click"));
        break;
      case "pricing_table":
        el.querySelectorAll("[data-plan]").forEach((b) => b.addEventListener("click", () => emit(n, "select", b.getAttribute("data-plan"))));
        break;
      case "menu":
      case "list":
      case "card_grid":
      case "data_table":
      case "kanban_column":
        el.addEventListener("mn-select", (e) => emit(n, "select", e.detail));
        break;
      case "pagination":
      case "calendar_month":
        el.addEventListener("mn-change", (e) => {
          write(n, "value", e.detail);
          emit(n, "change", e.detail);
        });
        break;
      case "collection_form":
        el.addEventListener("mn-submit", (e) => {
          if (n.b.value) set(n.b.value, e.detail, "ui");
          emit(n, "submit", e.detail);
        });
        break;
      case "login_form":
        el.addEventListener("mn-submit", (e) => emit(n, "submit", e.detail));
        break;
      case "joystick": {
        const pad = el.querySelector(".mn-joystick");
        let last = 0;
        const send = (x, y, force) => {
          n.p.x = x;
          n.p.y = y;
          placeKnob(el, n.p);
          write(n, "x", Math.round(x), "local");
          write(n, "y", Math.round(y), "local");
          const now = Date.now();
          if (force || now - last > 100) {
            last = now;
            write(n, "x", Math.round(x));
            write(n, "y", Math.round(y));
            emit(n, "change", Math.round(x) + "," + Math.round(y));
          }
        };
        const release = () => {
          send(0, 0, true);
          emit(n, "release", "0,0");
        };
        if (n.p.mode === "dpad") {
          pad.querySelectorAll("[data-dir]").forEach((b) => {
            const [x, y] = b.getAttribute("data-dir").split(",").map(Number);
            b.addEventListener("pointerdown", () => send(x, y, true));
            b.addEventListener("pointerup", release);
            b.addEventListener("pointerleave", (e) => e.buttons && release());
          });
        } else {
          const move = (e) => {
            const r = pad.getBoundingClientRect();
            const x = ((e.clientX - r.left) / r.width) * 2 - 1;
            const y = -(((e.clientY - r.top) / r.height) * 2 - 1);
            const len = Math.hypot(x, y);
            const s = len > 1 ? 1 / len : 1;
            send(x * s * 100, y * s * 100, false);
          };
          pad.addEventListener("pointerdown", (e) => {
            pad.setPointerCapture(e.pointerId);
            move(e);
          });
          pad.addEventListener("pointermove", (e) => pad.hasPointerCapture(e.pointerId) && move(e));
          pad.addEventListener("pointerup", release);
          pad.addEventListener("pointercancel", release);
        }
        pad.addEventListener("keydown", (e) => {
          const k = { ArrowUp: [0, 25], ArrowDown: [0, -25], ArrowLeft: [-25, 0], ArrowRight: [25, 0] }[e.key];
          if (k) {
            e.preventDefault();
            send(clamp(n.p.x + k[0], -100, 100), clamp(n.p.y + k[1], -100, 100), true);
          } else if (e.key === " ") {
            e.preventDefault();
            release();
          }
        });
        break;
      }
    }
  }

  function init() {
    for (const k of Object.keys(types)) state[k] = coerce(types[k], cfg.state[k]);
    for (const id of Object.keys(nodes)) {
      const el = document.getElementById(id);
      if (!el) continue;
      const n = nodes[id];
      n.b = n.b || {};
      n.e = n.e || {};
      for (const prop of Object.keys(n.b)) {
        const name = n.b[prop];
        sub(name, (v, changed, from) => render(id, el, n, prop, v, changed, from));
        render(id, el, n, prop, state[name], true, "init");
      }
      wire_(id, el, n);
    }
    document.querySelectorAll("[data-goto]").forEach((b) =>
      b.addEventListener("click", (e) => {
        if (b.tagName === "A" && b.getAttribute("href") !== "#") return; // a real link
        e.preventDefault();
        go(b.getAttribute("data-goto"), {});
      }),
    );
    if (cfg.router === "hash") {
      window.addEventListener("hashchange", route);
      route();
    } else if (cfg.start) show(cfg.start);
    for (const id of Object.keys(handlers)) {
      const h = handlers[id];
      if (h.kind === "timer" && h.side === "client") setInterval(() => run(h.params.run), Math.max(20, h.params.interval_ms));
      if (h.kind === "timer" && h.side === "device" && !remote) setInterval(() => run(h.params.run), Math.max(200, h.params.interval_ms));
    }
    if (remote) poll();
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
