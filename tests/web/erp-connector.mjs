// Exercise the desktop Svelte panel with an in-process Tauri command fixture.
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { build } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

const entry = "virtual:erp-test";
const bundle = await build({
  configFile: false,
  logLevel: "error",
  plugins: [svelte(), {
    name: "erp-test",
    resolveId(id) {
      if (id.endsWith(entry)) return "\0" + entry;
      if (id === "../state.svelte") return "\0" + id;
    },
    load(id) {
      if (id === "\0../state.svelte") return "export const app = {}, errorText = String, toast = console.error;";
      if (id === "\0" + entry) return `
        import { mount } from "svelte";
        import Panel from "/src/lib/components/InvConnect.svelte";
        mount(Panel, { target: document.body, props: { onchange() {} } });
      `;
    },
  }],
  build: { write: false, lib: { entry, name: "ErpTest", formats: ["iife"] } },
});
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  page.on("pageerror", error => console.error(error));
  await page.route("https://inventory.test/", route => route.fulfill({ contentType: "text/html", body: "<body></body>" }));
  await page.goto("https://inventory.test/");
  await page.evaluate(() => {
    const sites = ["https://first.test", "https://second.test"];
    const cfg = { inventree_url: sites[0], inventree_sites: sites, inventree_authenticated_sites: sites, refresh_minutes: {}, erp_sites: {} };
    window.calls = [];
    window.__TAURI_INTERNALS__ = { invoke: async (cmd,args) => {
      window.calls.push(cmd);
      if (cmd === "inventory_integrations_set" && args.patch.inventree_url) {
        cfg.inventree_url = args.patch.inventree_url;
        if ("refresh_minutes" in args.patch) cfg.refresh_minutes[cfg.inventree_url] = args.patch.refresh_minutes;
      }
      if (cmd === "inventory_inventree_pull") {
        if (args.site === sites[0]) throw new Error("site unavailable");
        return { added: 0, linked: 1, differences: [{ sku: "R7", here: 4, inventree: 9 }] };
      }
      if(cmd === "inventory_integrations_set" && args.patch.erp_url) {
        cfg.erp_url = args.patch.erp_url;
        cfg.erp_sites[cfg.erp_url] = {mapping: args.patch.erp_mapping,authenticated:true};
      }
      if(cmd === "inventory_erp_preview") return [{id:"42",sku:"R1",name:"Resistor",quantity:3}];
      if(cmd === "inventory_erp_import") return 1;
      return JSON.parse(JSON.stringify(cfg));
    }};
  });
  await page.addScriptTag({ content: bundle[0].output.find(file => file.type === "chunk").code });
  const interval = page.getByLabel("Refresh interval in minutes (0 disables)");
  await interval.fill("15");
  await interval.press("Tab");
  await page.waitForFunction(() => document.querySelector('input[type="number"][max="1440"]').value === "15");
  const pull = page.getByRole("button", { name: "Pull parts" });
  await pull.click();
  await page.getByLabel("Saved site", { exact: true }).selectOption("https://second.test");
  assert.equal(await interval.inputValue(), "0");
  await pull.click();
  await page.getByRole("row", { name: "R7 4 9" }).waitFor();
  await page.getByLabel("Saved site", { exact: true }).selectOption("https://first.test");
  assert.equal(await interval.inputValue(), "15");
  assert.equal(await page.getByRole("row", { name: "R7 4 9" }).count(), 0);
  assert(!(await page.evaluate(() => window.calls)).includes("inventory_inventree_push"));
  await page.getByLabel("ERP JSON endpoint").fill("https://inventory.test/feed");
  await page.getByLabel("ERP bearer token").fill("demo");
  await page.getByRole("button",{name:"Save and preview"}).click();
  await page.getByText("Review mapped rows").click();
  await page.getByRole("cell",{name:"Resistor"}).waitFor();
  assert(!(await page.evaluate(() => window.calls)).includes("inventory_erp_import"));
  await page.getByLabel("quantity",{exact:true}).fill("/newStock");
  assert.equal(await page.getByRole("button",{name:"Import previewed parts"}).count(),0);
  await page.getByRole("button",{name:"Save and preview"}).click();
  await page.getByRole("button",{name:"Import previewed parts"}).click();
  await page.waitForFunction(() => window.calls.includes("inventory_erp_import"));
  console.log("PASS ERP UI preview, invalidation and explicit import");
} finally {
  await browser.close();
}
