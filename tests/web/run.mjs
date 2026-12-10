// End-to-end tests for the browser version (Phase 11) in Playwright's
// Chromium: the PWA against the real server (setup, editing, search,
// passkeys, roles, serial proxy, OIDC through a fake identity provider) and
// stand-alone on a static host (service worker, offline, OPFS, SQLite
// search, and the WebSerial / WebUSB / WebHID drivers against mock devices).
//
//   npm run build:web && cargo build -p mn-server && node tests/web/run.mjs
//   MN_WEB_ONLY=server,local node tests/web/run.mjs
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { createHash, generateKeyPairSync, sign as rsaSign, randomBytes } from "node:crypto";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, readFileSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, extname } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const OUT = join(ROOT, "tests/web/out");
mkdirSync(OUT, { recursive: true });
const ONLY = (process.env.MN_WEB_ONLY ?? "").split(",").filter(Boolean);
const want = (k) => !ONLY.length || ONLY.includes(k);
const results = [];
const procs = [];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function check(name, fn) {
  try {
    await fn();
    results.push([name, true]);
    console.log(`PASS  ${name}`);
  } catch (e) {
    results.push([name, false, String(e?.stack ?? e).split("\n").slice(0, 4).join(" | ")]);
    console.log(`FAIL  ${name}: ${String(e?.message ?? e)}`);
  }
}

function assert(c, msg) {
  if (!c) throw new Error(msg);
}

async function until(fn, ms, what) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${what} (last: ${String(last).slice(0, 200)})`);
}

function freePort() {
  return new Promise((ok) => {
    const s = createServer();
    s.listen(0, "127.0.0.1", () => {
      const p = s.address().port;
      s.close(() => ok(p));
    });
  });
}

async function startServer(extraEnv = {}) {
  const data = mkdtempSync(join(tmpdir(), "mn-web-data-"));
  const port = await freePort();
  const env = { ...process.env, MN_DATA: data, MN_WEB: join(ROOT, "dist-web"), MN_LISTEN: `127.0.0.1:${port}`, MN_PUBLIC_URL: `http://localhost:${port}`, ...extraEnv };
  const p = spawn(join(ROOT, "target/debug/mn-server"), [], { env });
  procs.push(p);
  let log = "";
  p.stderr.on("data", (d) => (log += d));
  await until(() => log.includes("listening"), 10000, "server start");
  const code = log.match(/setup code ([A-Z0-9]{4}-[A-Z0-9]{4})/)?.[1];
  return { port, data, code, url: `http://localhost:${port}`, log: () => log };
}

/** Static host without COOP/COEP (like GitHub Pages): the service worker must add them. */
async function startStatic() {
  const port = await freePort();
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".png": "image/png", ".webmanifest": "application/manifest+json", ".json": "application/json" };
  const srv = createServer((req, res) => {
    let p = decodeURIComponent(new URL(req.url, "http://x").pathname);
    if (p === "/") p = "/index.html";
    const f = join(ROOT, "dist-web", p);
    if (!f.startsWith(join(ROOT, "dist-web")) || !existsSync(f)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { "content-type": types[extname(f)] ?? "application/octet-stream" });
    res.end(readFileSync(f));
  });
  await new Promise((ok) => srv.listen(port, "127.0.0.1", ok));
  return { url: `http://localhost:${port}`, close: () => srv.close() };
}

// ------------------------------------------------------------------ fake OIDC provider

async function startIdp() {
  const port = await freePort();
  const issuer = `http://127.0.0.1:${port}`;
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = { ...publicKey.export({ format: "jwk" }), kid: "k1", alg: "RS256", use: "sig" };
  const codes = new Map();
  const b64u = (b) => Buffer.from(b).toString("base64url");
  const srv = createServer(async (req, res) => {
    const u = new URL(req.url, issuer);
    const json = (v) => res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(v));
    if (u.pathname === "/.well-known/openid-configuration")
      return json({
        issuer,
        authorization_endpoint: `${issuer}/authorize`,
        token_endpoint: `${issuer}/token`,
        jwks_uri: `${issuer}/jwks`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["RS256"],
        scopes_supported: ["openid", "profile", "email"],
        token_endpoint_auth_methods_supported: ["client_secret_basic", "client_secret_post"],
        code_challenge_methods_supported: ["S256"],
      });
    if (u.pathname === "/jwks") return json({ keys: [jwk] });
    if (u.pathname === "/authorize") {
      const code = randomBytes(12).toString("hex");
      codes.set(code, { nonce: u.searchParams.get("nonce"), challenge: u.searchParams.get("code_challenge"), client: u.searchParams.get("client_id") });
      const back = new URL(u.searchParams.get("redirect_uri"));
      back.searchParams.set("code", code);
      back.searchParams.set("state", u.searchParams.get("state"));
      return res.writeHead(302, { location: back.toString() }).end();
    }
    if (u.pathname === "/token" && req.method === "POST") {
      let body = "";
      for await (const c of req) body += c;
      const f = new URLSearchParams(body);
      const c = codes.get(f.get("code"));
      const auth = Buffer.from((req.headers.authorization ?? "").replace(/^Basic /, ""), "base64").toString();
      const pkceOk = c && createHash("sha256").update(f.get("code_verifier") ?? "").digest("base64url") === c.challenge;
      if (!c || !pkceOk || !auth.startsWith("notebook:")) return res.writeHead(400, { "content-type": "application/json" }).end('{"error":"invalid_grant"}');
      codes.delete(f.get("code"));
      const now = Math.floor(Date.now() / 1000);
      const head = b64u(JSON.stringify({ alg: "RS256", kid: "k1", typ: "JWT" }));
      const claims = b64u(JSON.stringify({ iss: issuer, sub: "user-123", aud: c.client, iat: now, exp: now + 300, nonce: c.nonce, preferred_username: "robin", email: "robin@example.org" }));
      const sig = b64u(rsaSign("sha256", Buffer.from(`${head}.${claims}`), privateKey));
      return json({ access_token: "at", token_type: "Bearer", expires_in: 300, id_token: `${head}.${claims}.${sig}` });
    }
    res.writeHead(404).end();
  });
  await new Promise((ok) => srv.listen(port, "127.0.0.1", ok));
  return { issuer, close: () => srv.close() };
}

// ------------------------------------------------------------------ helpers in the page

const INIT = () => {
  if (window !== top) return;
  localStorage.setItem("mn.md.default", "edit");
  localStorage.setItem("mn.gfx.tested", "1");
};

async function watch(page, tag) {
  page.on("pageerror", (e) => console.log(`[${tag} pageerror]`, e.message));
}

async function openTreeFile(page, name) {
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("mn:tree-refresh")));
  await until(() => page.evaluate((n) => [...document.querySelectorAll(".rail button")].some((b) => b.querySelector(".name")?.textContent.trim() === n), name), 8000, `${name} in tree`);
  await page.evaluate((n) => [...document.querySelectorAll(".rail button")].find((b) => b.querySelector(".name")?.textContent.trim() === n).click(), name);
  await page.waitForSelector("section.col .cm-content", { timeout: 8000 });
}

async function expandDir(page, name) {
  await until(() => page.evaluate((n) => [...document.querySelectorAll(".rail button")].some((b) => b.querySelector(".name")?.textContent.trim() === n), name), 8000, `${name} folder`);
  await page.evaluate((n) => [...document.querySelectorAll(".rail button")].find((b) => b.querySelector(".name")?.textContent.trim() === n).click(), name);
}

async function typeAtEnd(page, text) {
  await page.click("section.col.focused .cm-content");
  await page.keyboard.press("Control+End");
  await page.keyboard.type(text);
}

async function saveNow(page) {
  await page.evaluate(() => [...document.querySelectorAll("section.col.focused header button")].find((b) => b.title.startsWith("Save now"))?.click());
}

async function toasts(page) {
  return page.evaluate(() => document.querySelector(".toasts")?.innerText ?? "");
}

async function createProject(page, name) {
  await page.fill("input[placeholder^='Project name']", name);
  await page.evaluate(() => [...document.querySelectorAll("label.tpl")].find((l) => l.textContent.includes("Notebook"))?.click());
  await page.evaluate(() => [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "Create")?.click());
  await until(() => page.evaluate((n) => document.querySelector("header .crumb strong")?.textContent.trim() === n, name), 10000, "project open");
}

async function openSerialDock(page) {
  await page.evaluate(() => {
    const d = document.querySelector(".dock");
    if (!d || getComputedStyle(d).display === "none") [...document.querySelectorAll("footer .dockbtn")].find((b) => b.textContent.includes("dock"))?.click();
  });
  await until(() => page.evaluate(() => !!document.querySelector(".dock .tab .tl")), 5000, "dock");
  await page.evaluate(() => [...document.querySelectorAll(".dock .tab .tl")].find((b) => b.textContent.trim().startsWith("Serial")).click());
}

async function choosePort(page, name) {
  await page.focus("header select[title='Serial / upload port']");
  await until(() => page.evaluate((n) => [...document.querySelectorAll("header select[title='Serial / upload port'] option")].some((o) => o.value === n), name), 6000, `port ${name} listed`);
  await page.selectOption("header select[title='Serial / upload port']", name);
}

const dockLog = (page) => page.evaluate(() => document.querySelector(".dock .panel.active .log")?.innerText ?? "");

async function serialSend(page, text) {
  await page.fill(".dock .send input", text);
  await page.evaluate(() => document.querySelector(".dock .send button[type=submit]").click());
}

async function dockButton(page, label) {
  await until(() => page.evaluate((l) => [...document.querySelectorAll(".dock .panel.active button")].some((b) => b.textContent.trim() === l && !b.disabled), label), 6000, `${label} button`);
  await page.evaluate((l) => [...document.querySelectorAll(".dock .panel.active button")].find((b) => b.textContent.trim() === l).click(), label);
}

// ------------------------------------------------------------------ server mode

async function serverFlows(browser) {
  const pty = spawn("python3", ["-I", join(ROOT, "tests/web/ptyfake.py")]);
  procs.push(pty);
  const ptyPath = await new Promise((ok) => pty.stdout.once("data", (d) => ok(String(d).trim())));
  // A pty isn't in the OS port list; allow it explicitly.
  const srv = await startServer({ MN_SERIAL_EXTRA: ptyPath });

  const ctx = await browser.newContext();
  await ctx.addInitScript(INIT);
  const page = await ctx.newPage();
  await watch(page, "server");
  const cdp = await ctx.newCDPSession(page);

  await check("Server: first-run setup creates the admin with the logged code", async () => {
    await page.goto(srv.url);
    await page.waitForSelector("text=First run");
    await page.fill("input[aria-label='Setup code']", "WRONG-CODE");
    await page.fill("input[aria-label='User name']", "ada");
    await page.fill("input[aria-label='Password']", "correct horse");
    await page.click("button[type=submit]");
    await page.waitForSelector("[role=alert]");
    assert((await page.textContent("[role=alert]")).includes("setup code"), "wrong code accepted");
    await page.fill("input[aria-label='Setup code']", srv.code);
    await page.click("button[type=submit]");
    await page.waitForSelector("[data-account]", { timeout: 10000 });
    assert((await page.textContent("[data-account]")).includes("ada (admin)"), "not signed in as admin");
    assert(await page.evaluate(() => crossOriginIsolated), "page is not cross-origin isolated");
    await page.screenshot({ path: join(OUT, "server-01-welcome.png") });
  });

  await check("Server: create a project, edit a note, the server stores it as a sync revision", async () => {
    await createProject(page, "Bench Notes");
    await expandDir(page, "notes");
    await openTreeFile(page, "plan.md");
    await typeAtEnd(page, "\nscope probe arrived on tuesday");
    await saveNow(page);
    const f = join(srv.data, "projects/bench-notes/files/notes/plan.md");
    await until(() => existsSync(f) && readFileSync(f, "utf8").includes("scope probe arrived"), 6000, "saved on the server");
    const idx = JSON.parse(readFileSync(join(srv.data, "projects/bench-notes/meta/index.json"), "utf8"));
    assert(idx.files["notes/plan.md"].rev > 1, `plan.md rev ${idx.files["notes/plan.md"]?.rev}`);
    await page.screenshot({ path: join(OUT, "server-02-editor.png") });
  });

  await check("Server: search (Ctrl+K P) finds the saved text through the server's index", async () => {
    await page.keyboard.press("Control+k");
    await page.keyboard.press("p");
    await page.waitForSelector(".palette input, input[placeholder*='Search']");
    await page.keyboard.type("probe arrived");
    await until(() => page.evaluate(() => [...document.querySelectorAll("button.hit")].some((b) => b.textContent.includes("plan.md"))), 6000, "search hit");
    await page.keyboard.press("Escape");
  });

  await check("Server: desktop-only tools say so instead of failing silently", async () => {
    const r = await page.evaluate(async () => {
      const x = await fetch("/api/invoke/arduino_compile", { method: "POST", headers: { "content-type": "application/json", "x-mn-csrf": "1" }, body: "{}" });
      return [x.status, (await x.json()).error];
    });
    assert(r[0] === 501 && r[1].includes("browser version"), JSON.stringify(r));
  });

  await check("Server: register a passkey, sign out, sign back in with it", async () => {
    await cdp.send("WebAuthn.enable");
    await cdp.send("WebAuthn.addVirtualAuthenticator", { options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true } });
    await page.click("[data-account]");
    await page.click("text=Add a passkey");
    await until(async () => (await toasts(page)).includes("Passkey added"), 8000, "passkey toast");
    const users = JSON.parse(readFileSync(join(srv.data, "users.json"), "utf8"));
    assert(users.users[0].passkeys.length === 1, "passkey not stored");
    await page.click("text=Sign out");
    await page.waitForSelector("text=Sign in to this server");
    await page.fill("input[aria-label='User name']", "ada");
    await page.click("text=Sign in with a passkey");
    await page.waitForSelector("[data-account]", { timeout: 10000 });
  });

  let token = null;
  await check("Server: device token for desktop sync works as a bearer token, once shown", async () => {
    await page.click("[data-account]");
    await page.fill("input[aria-label='Device name']", "laptop");
    await page.click("text=Create token");
    token = await (await page.waitForSelector("[data-token]")).textContent();
    const r = await fetch(`${srv.url}/api/sync/bench-notes/manifest`, { headers: { authorization: `Bearer ${token}` } });
    assert(r.ok, `manifest ${r.status}`);
    const m = await r.json();
    assert(m.files["notes/plan.md"], "plan.md missing from manifest");
  });

  await check("Server: an admin adds a Guest; the Guest can read but not save", async () => {
    await page.fill("input[aria-label='New user name']", "gus");
    await page.selectOption("select[aria-label='New user role']", "guest");
    await page.fill("input[aria-label='New user password']", "guest-password");
    await page.click("text=Add user");
    await until(() => page.evaluate(() => !!document.querySelector("select[aria-label='Role of gus']")), 5000, "gus listed");
    await page.keyboard.press("Escape");
    const g = await browser.newContext();
    await g.addInitScript(INIT);
    const gp = await g.newPage();
    await gp.goto(srv.url);
    await gp.fill("input[aria-label='User name']", "gus");
    await gp.fill("input[aria-label='Password']", "guest-password");
    await gp.click("button[type=submit]");
    await gp.waitForSelector("[data-account]");
    await gp.evaluate(() => localStorage.setItem("mn.lastProject", "bench-notes"));
    await gp.reload();
    await until(() => gp.evaluate(() => document.querySelector("header .crumb strong")?.textContent.trim() === "Bench Notes"), 10000, "guest project");
    await openTreeFile(gp, "README.md");
    await typeAtEnd(gp, "\nguest edit");
    await saveNow(gp);
    await until(async () => (await toasts(gp)).includes("Maker"), 6000, "role refusal toast");
    assert(!readFileSync(join(srv.data, "projects/bench-notes/files/README.md"), "utf8").includes("guest edit"), "guest edit saved");
    await g.close();
  });

  await check("Server: serial proxy streams a server-side port to the browser and sends (Admin)", async () => {
    await choosePort(page, `server:${ptyPath}`);
    await openSerialDock(page);
    await dockButton(page, "Connect");
    await until(async () => /t:\d+/.test(await dockLog(page)), 8000, "lines from the server port");
    await serialSend(page, "hello bench");
    await until(async () => (await dockLog(page)).includes("ECHO hello bench"), 6000, "echo through the proxy");
    await page.screenshot({ path: join(OUT, "server-03-serial-proxy.png") });
    await dockButton(page, "Disconnect");
  });
  await ctx.close();
}

// ------------------------------------------------------------------ OIDC

async function oidcFlows(browser) {
  const idp = await startIdp();
  const srv = await startServer({ MN_OIDC_ISSUER: idp.issuer, MN_OIDC_CLIENT_ID: "notebook", MN_OIDC_CLIENT_SECRET: "s3cret", MN_OIDC_ROLE: "guest" });
  const ctx = await browser.newContext();
  await ctx.addInitScript(INIT);
  const page = await ctx.newPage();
  await watch(page, "oidc");
  await check("OIDC: single sign-on through the provider (PKCE, signed ID token) creates a Guest", async () => {
    // Set up an admin first so the sign-in page (not first-run) shows.
    await fetch(`${srv.url}/api/setup`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ code: srv.code, name: "ada", password: "correct horse" }) });
    await page.goto(srv.url);
    await page.click("text=Sign in with single sign-on");
    await page.waitForSelector("[data-account]", { timeout: 10000 });
    assert((await page.textContent("[data-account]")).includes("robin (guest)"), await page.textContent("[data-account]"));
    const users = JSON.parse(readFileSync(join(srv.data, "users.json"), "utf8"));
    assert(users.users.some((u) => u.name === "robin" && u.oidc === `${idp.issuer}|user-123`), "OIDC user not stored");
  });
  await ctx.close();
  idp.close();
}

// Integration tier: the same sign-in against a real Keycloak 26 (realm
// "makers" from tests/integration/keycloak-realm.json). Needs
// `docker compose -f tests/integration/compose.yaml -p mn-it up -d` and
// MN_IT=1; MN_WEB_ONLY=keycloak runs just this.
async function keycloakFlows(browser) {
  const issuer = process.env.MN_IT_KEYCLOAK ?? "http://localhost:18180/realms/makers";
  const srv = await startServer({ MN_OIDC_ISSUER: issuer, MN_OIDC_CLIENT_ID: "notebook", MN_OIDC_CLIENT_SECRET: "notebook-secret", MN_OIDC_ROLE: "guest" });
  await fetch(`${srv.url}/api/setup`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ code: srv.code, name: "ada", password: "correct horse" }) });
  const ctx = await browser.newContext();
  await ctx.addInitScript(INIT);
  const page = await ctx.newPage();
  await watch(page, "keycloak");
  await check("Keycloak: a wrong password stays on Keycloak and signs nobody in", async () => {
    await page.goto(srv.url);
    await page.click("text=Sign in with single sign-on");
    await page.waitForSelector("#username", { timeout: 15000 });
    assert(page.url().startsWith(issuer), `not on Keycloak: ${page.url()}`);
    await page.fill("#username", "robin");
    await page.fill("#password", "wrong-password");
    await page.click("#kc-login");
    await page.waitForSelector("text=Invalid username or password", { timeout: 10000 });
    assert(page.url().startsWith(issuer), `left Keycloak: ${page.url()}`);
    const users = JSON.parse(readFileSync(join(srv.data, "users.json"), "utf8"));
    assert(!users.users.some((u) => u.name === "robin"), "robin was created");
  });
  await check("Keycloak: real sign-in (authorization code + PKCE, RS256 ID token) creates a Guest", async () => {
    await page.fill("#username", "robin");
    await page.fill("#password", "robin-pass");
    await page.click("#kc-login");
    await page.waitForSelector("[data-account]", { timeout: 15000 });
    assert(page.url().startsWith(srv.url), page.url());
    assert((await page.textContent("[data-account]")).includes("robin (guest)"), await page.textContent("[data-account]"));
    const users = JSON.parse(readFileSync(join(srv.data, "users.json"), "utf8"));
    const robin = users.users.find((u) => u.name === "robin");
    assert(robin?.oidc?.startsWith(`${issuer}|`) && robin.oidc.length > issuer.length + 10, `stored: ${robin?.oidc}`);
    assert(robin.role === "guest" || robin.role === "Guest", `role ${robin.role}`);
  });
  await check("Keycloak: a second sign-in reuses the same account", async () => {
    const ctx2 = await browser.newContext();
    await ctx2.addInitScript(INIT);
    const p2 = await ctx2.newPage();
    await p2.goto(srv.url);
    await p2.click("text=Sign in with single sign-on");
    await p2.waitForSelector("#username", { timeout: 15000 });
    await p2.fill("#username", "robin");
    await p2.fill("#password", "robin-pass");
    await p2.click("#kc-login");
    await p2.waitForSelector("[data-account]", { timeout: 15000 });
    const users = JSON.parse(readFileSync(join(srv.data, "users.json"), "utf8"));
    assert(users.users.filter((u) => u.name.startsWith("robin")).length === 1, JSON.stringify(users.users.map((u) => u.name)));
    await ctx2.close();
  });
  await ctx.close();
}

// ------------------------------------------------------------------ local (static host) mode

const MOCKS = () => {
  const enc = new TextEncoder(), dec = new TextDecoder();
  class FakePort {
    written = [];
    signals = [];
    getInfo() {
      return { usbVendorId: 0x2341, usbProductId: 0x0043 };
    }
    async open(o) {
      this.baud = o.baudRate;
      const self = this;
      let n = 0;
      this.readable = new ReadableStream({
        start(c) {
          self.timer = setInterval(() => c.enqueue(enc.encode(`v:${n++}\n`)), 50);
        },
        cancel() {
          clearInterval(self.timer);
        },
      });
      this.writable = new WritableStream({ write: (ch) => void self.written.push(dec.decode(ch)) });
    }
    async setSignals(s) {
      this.signals.push(s);
    }
    async close() {
      clearInterval(this.timer);
      this.readable = null;
    }
  }
  const port = new FakePort();
  const usb = {
    vendorId: 0x2e8a, productId: 0x000a, productName: "Pico", opened: false, configuration: null, ctl: [], out: [], n: 0,
    configurations: [{ configurationValue: 1, interfaces: [
      { interfaceNumber: 0, alternates: [{ interfaceClass: 2, endpoints: [{ endpointNumber: 1, direction: "in", type: "interrupt", packetSize: 8 }] }] },
      { interfaceNumber: 1, alternates: [{ interfaceClass: 10, endpoints: [{ endpointNumber: 2, direction: "in", type: "bulk", packetSize: 64 }, { endpointNumber: 2, direction: "out", type: "bulk", packetSize: 64 }] }] },
    ] }],
    async open() { this.opened = true; },
    async selectConfiguration() { this.configuration = this.configurations[0]; },
    async claimInterface() {},
    async releaseInterface() {},
    async close() { this.opened = false; },
    async controlTransferOut(setup, data) { this.ctl.push({ request: setup.request, value: setup.value, index: setup.index, data: data ? [...data] : null }); return { status: "ok" }; },
    async transferIn() { await new Promise((r) => setTimeout(r, 50)); if (!this.opened) throw new Error("closed"); const b = enc.encode(`usb:${this.n++}\n`); return { status: "ok", data: new DataView(b.buffer) }; },
    async transferOut(ep, data) { this.out.push(dec.decode(data)); return { status: "ok", bytesWritten: data.length }; },
  };
  const hid = {
    vendorId: 0x10c4, productId: 0xea80, productName: "CP2110 HID USB-to-UART Bridge", opened: false, features: [], reports: [], listeners: [],
    async open() { this.opened = true; },
    async close() { this.opened = false; clearInterval(this.t); },
    async sendFeatureReport(id, data) {
      this.features.push([id, ...data]);
      if (id === 0x41 && data[0] === 1) {
        let n = 0;
        this.t = setInterval(() => {
          const s = enc.encode(`hid:${n++}\n`), b = new Uint8Array(63);
          b.set(s);
          for (const l of this.listeners) l({ reportId: s.length, data: new DataView(b.buffer) });
        }, 50);
      }
    },
    async sendReport(id, data) { this.reports.push([id, dec.decode(data)]); },
    addEventListener(t, l) { if (t === "inputreport") this.listeners.push(l); },
    removeEventListener(t, l) { this.listeners = this.listeners.filter((x) => x !== l); },
  };
  Object.assign(window, { __port: port, __usb: usb, __hid: hid });
  Object.defineProperty(Navigator.prototype, "serial", { value: { getPorts: async () => [port], requestPort: async () => port, addEventListener() {} }, configurable: true });
  Object.defineProperty(Navigator.prototype, "usb", { value: { getDevices: async () => [usb], requestDevice: async () => usb }, configurable: true });
  Object.defineProperty(Navigator.prototype, "hid", { value: { getDevices: async () => [hid], requestDevice: async () => [hid] }, configurable: true });
};

async function localFlows(browser) {
  const st = await startStatic();
  const ctx = await browser.newContext();
  await ctx.addInitScript(INIT);
  await ctx.addInitScript(MOCKS);
  const page = await ctx.newPage();
  await watch(page, "local");

  await check("PWA: service worker installs and makes a plain static host cross-origin isolated", async () => {
    await page.goto(st.url);
    await until(() => page.evaluate(() => navigator.serviceWorker.controller !== null && crossOriginIsolated), 15000, "SW control + isolation");
    const m = await (await fetch(`${st.url}/manifest.webmanifest`)).json();
    assert(m.display === "standalone" && m.icons.length >= 2, "manifest");
    assert(await page.evaluate(() => typeof SharedArrayBuffer === "function"), "no SharedArrayBuffer");
  });

  await check("PWA: a project stored in the browser (OPFS): create, edit, save, reopen", async () => {
    await page.waitForSelector("text=Stored in this browser");
    await createProject(page, "Offline Lab");
    await openTreeFile(page, "README.md");
    await typeAtEnd(page, "\nflux pen is in drawer seven");
    await saveNow(page);
    await sleep(500);
    const text = await page.evaluate(async () => {
      const d = await (await (await navigator.storage.getDirectory()).getDirectoryHandle("projects")).getDirectoryHandle("offline-lab");
      return (await (await d.getFileHandle("README.md")).getFile()).text();
    });
    assert(text.includes("drawer seven"), text);
    await page.screenshot({ path: join(OUT, "local-01-opfs.png") });
  });

  await check("PWA: search uses SQLite WASM (FTS5 trigram) stored in OPFS", async () => {
    await page.keyboard.press("Control+k");
    await page.keyboard.press("p");
    await page.keyboard.type("drawer seven");
    await until(() => page.evaluate(() => [...document.querySelectorAll("button.hit")].some((b) => b.textContent.includes("README.md"))), 8000, "search hit");
    await page.keyboard.press("Escape");
    const files = await page.evaluate(async () => {
      const out = [];
      const d = await (await navigator.storage.getDirectory()).getDirectoryHandle(".mn-search").catch(() => null);
      if (d) for await (const [n] of d) out.push(n);
      return out;
    });
    assert(files.length > 0, "no SQLite files in OPFS");
  });

  await check("PWA: starts and opens the project offline", async () => {
    await ctx.setOffline(true);
    await page.reload();
    await until(() => page.evaluate(() => document.querySelector("header .crumb strong")?.textContent.trim() === "Offline Lab"), 10000, "project offline");
    await openTreeFile(page, "README.md");
    assert((await page.textContent("section.col.focused .cm-content")).includes("drawer seven"), "file not readable offline");
    await ctx.setOffline(false);
  });

  await check("PWA notebook: offline Python and TypeScript, dependency inputs, diagnostics and worker limits", async () => {
    await ctx.setOffline(true);
    const editor = page.locator("section.col.focused .cm-content");
    async function run(source) {
      await editor.click();
      await page.keyboard.press("Control+a");
      await page.keyboard.insertText(source);
      await page.keyboard.press("Control+End");
      await page.keyboard.press("Shift+Enter");
    }
    const python = "```python {run id=calc}\nimport math\nmath.factorial(8)\n```";
    try {
      await run(python);
      await until(async () => (await editor.innerText()).includes("40320"), 30000, "Python result");
      await saveNow(page);
      await until(() => page.evaluate(async () => {
        const projects = await (await navigator.storage.getDirectory()).getDirectoryHandle("projects");
        const project = await projects.getDirectoryHandle("offline-lab");
        const file = await (await project.getFileHandle("README.md")).getFile();
        return (await file.text()).includes("40320");
      }), 5000, "saved output");
      await run("```@slider {run id=level}\n{\"value\":7}\n```\n\n```output {of=level ok=true ms=1}\n7\n```\n\n```typescript {run deps=level}\nconst level: number = inputs.level; level * 13\n```");
      await until(async () => (await editor.innerText()).includes("91"), 10000, "offline TypeScript dependency");
      await run("```ts {run id=broken}\nconst value: = 1;\n```");
      await until(async () => /of=broken ok=false[\s\S]*cell\.ts:1:14 TS1110/.test(await editor.innerText()), 5000, "TypeScript syntax diagnostic");
      await run("```ts {run}\nconst size: number = 1048576; 'x'.repeat(size)\n```");
      await until(async () => (await editor.innerText()).includes("Cell output limit exceeded"), 5000, "TypeScript output limit");
      await run("```ts {run timeout=1}\nwhile (true) {}\n```");
      await until(async () => (await toasts(page)).includes("timed out"), 5000, "TypeScript timeout");
      await run("---\ncaps: [fs]\n---\n```ts {run}\n1\n```");
      await until(async () => (await toasts(page)).includes("declared capability fs"), 5000, "TypeScript capability refusal");
      await ctx.setOffline(false);
      await run("```js {run}\nPromise.allSettled([fetch(" + JSON.stringify(st.url + "/index.html") + "), Promise.resolve().then(() => navigator.storage.getDirectory())]).then(results => results.map(r => r.status).join(','))\n```");
      await until(async () => (await editor.innerText()).includes("rejected,rejected"), 5000, "worker network and OPFS isolation");
      await run("---\ncaps: [net]\n---\n" + python);
      await until(async () => (await toasts(page)).includes("declared capability net"), 5000, "capability refusal");
      await run("```js {run timeout=1}\nwhile (true) {}\n```");
      const frame = page.locator('iframe[sandbox="allow-scripts"]');
      await frame.waitFor({ state: "attached" });
      await frame.waitFor({ state: "detached", timeout: 5000 });
      await until(async () => (await toasts(page)).includes("timed out"), 5000, "worker timeout");
      await run("```js {run timeout=60}\nwhile (true) {}\n```");
      await page.waitForSelector('iframe[sandbox="allow-scripts"]', {state: "attached"});
      await editor.click({button: "right"});
      await page.getByText("Restart kernels", {exact: true}).click();
      await page.waitForSelector('iframe[sandbox="allow-scripts"]', {state: "detached", timeout: 3000});
      await run("```@slider {run id=level}\n{\"value\":7}\n```\n\n```output {of=level ok=true ms=1}\n7\n```\n\n```python {run deps=level}\ninputs['level'] * 11\n```");
      await until(async () => (await editor.innerText()).includes("77"), 5000, "Python dependency input");
      await run("```js {run}\n6 * 7\n```");
      await until(async () => (await editor.innerText()).includes("42"), 5000, "run after cancellation");
    } finally {
      await ctx.setOffline(false);
    }
  });

  await check("Web Serial: grant, connect, stream lines with the plotter parser, send, DTR reset", async () => {
    await page.click("text=+ device");
    await until(() => page.evaluate(() => document.body.innerText.includes("USB serial port (Web Serial)")), 3000, "device menu");
    await page.keyboard.press("Escape");
    await choosePort(page, "usb-serial:0");
    await openSerialDock(page);
    await dockButton(page, "Connect");
    await until(async () => /v:\d+/.test(await dockLog(page)), 6000, "web serial lines");
    await serialSend(page, "status");
    await until(() => page.evaluate(() => window.__port.written.join("").includes("status")), 3000, "written");
    assert((await page.evaluate(() => window.__port.baud)) === 115200, "baud");
    await dockButton(page, "Disconnect");
  });

  await check("WebUSB CDC-ACM driver: line coding, DTR, bulk in/out", async () => {
    await choosePort(page, "webusb:0");
    await dockButton(page, "Connect");
    await until(async () => /usb:\d+/.test(await dockLog(page)), 6000, "webusb lines");
    await serialSend(page, "ping");
    await until(() => page.evaluate(() => window.__usb.out.join("").includes("ping")), 3000, "usb out");
    const ctl = await page.evaluate(() => window.__usb.ctl);
    const coding = ctl.find((c) => c.request === 0x20);
    assert(JSON.stringify(coding.data) === JSON.stringify([0x00, 0xc2, 0x01, 0x00, 0, 0, 8]), `SET_LINE_CODING ${JSON.stringify(coding)}`);
    assert(ctl.some((c) => c.request === 0x22 && c.value === 1), "DTR not raised");
    await dockButton(page, "Disconnect");
  });

  await check("WebHID CP2110 driver: UART enable + config reports, length-prefixed data", async () => {
    await choosePort(page, "webhid:0");
    await dockButton(page, "Connect");
    await until(async () => /hid:\d+/.test(await dockLog(page)), 6000, "hid lines");
    await serialSend(page, "id?");
    await until(() => page.evaluate(() => window.__hid.reports.length > 0), 3000, "hid report");
    const h = await page.evaluate(() => ({ f: window.__hid.features, r: window.__hid.reports }));
    assert(JSON.stringify(h.f[0]) === JSON.stringify([0x41, 1]), `enable ${JSON.stringify(h.f)}`);
    assert(JSON.stringify(h.f[1]) === JSON.stringify([0x50, 0x00, 0x01, 0xc2, 0x00, 0, 0, 3, 0]), `config ${JSON.stringify(h.f[1])}`);
    assert(h.r[0][0] === h.r[0][1].length && h.r[0][1].startsWith("id?"), `report ${JSON.stringify(h.r)}`);
    await page.screenshot({ path: join(OUT, "local-02-webhid.png") });
    await dockButton(page, "Disconnect");
  });
  await ctx.close();

  const plain = await browser.newContext();
  await plain.addInitScript(INIT);
  await plain.addInitScript(() => {
    for (const k of ["serial", "usb", "hid"]) Object.defineProperty(Navigator.prototype, k, { value: undefined, configurable: true });
  });
  const pp = await plain.newPage();
  await watch(pp, "plain");
  await check("Graceful degradation: without USB APIs the app explains the alternatives", async () => {
    await pp.goto(st.url);
    // First visit reloads once when the service worker takes over (isolation); wait for that.
    await until(() => pp.evaluate(() => navigator.serviceWorker.controller !== null && crossOriginIsolated), 15000, "SW control");
    await pp.waitForSelector("text=Stored in this browser");
    await createProject(pp, "Plain");
    await pp.click("text=+ device");
    await until(async () => (await toasts(pp)).includes("can't reach USB devices"), 6000, "explanation");
  });
  await plain.close();
  st.close();
}

// ------------------------------------------------------------------ main

const browser = await chromium.launch();
try {
  if (want("server")) await serverFlows(browser);
  if (want("oidc")) await oidcFlows(browser);
  if (process.env.MN_IT === "1" && (ONLY.includes("keycloak") || !ONLY.length)) await keycloakFlows(browser);
  if (want("local")) await localFlows(browser);
} finally {
  await browser.close();
  for (const p of procs) p.kill();
}
const passed = results.filter((r) => r[1]).length;
console.log(`\n${passed}/${results.length} passed`);
for (const r of results.filter((r) => !r[1])) console.log(`  FAIL ${r[0]}\n       ${r[2]}`);
process.exit(passed === results.length ? 0 : 1);
