// Exercise the desktop Svelte panel with an in-process Tauri command fixture.
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { build } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

const entry = "virtual:purchase-test";
const bundle = await build({
  configFile: false,
  logLevel: "error",
  plugins: [svelte(), {
    name: "purchase-test",
    resolveId(id) {
      if (id.endsWith(entry)) return "\0" + entry;
      if (id === "../state.svelte") return "\0" + id;
    },
    load(id) {
      if (id === "\0../state.svelte") return "export const app = {}, errorText = String, toast = console.error;";
      if (id === "\0" + entry) return `
        import { mount } from "svelte";
        import Panel from "/src/lib/components/InvExtras.svelte";
        mount(Panel, { target: document.body, props: { onchange() {} } });
      `;
    },
  }],
  build: { write: false, lib: { entry, name: "PurchaseTest", formats: ["iife"] } },
});
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  page.on("pageerror", error => console.error(error));
  await page.route("https://inventory.test/", route => route.fulfill({ contentType: "text/html", body: "<body></body>" }));
  await page.goto("https://inventory.test/");
  await page.evaluate(() => {
    let orders = [];
    window.calls = [];
    window.__TAURI_INTERNALS__ = { invoke: async (cmd, args) => {
      window.calls.push([cmd, args]);
      switch (cmd) {
        case "inventory_integrations": return { inventree_authenticated_sites: ["site-a", "site-b"] };
        case "inventory_purchase_generate":
          orders = [{ id: "1", site: args.site, supplier: 42, status: "draft", lines: [{ sku: "R1", supplier_part: 17, quantity: 4 }] }];
          return ["unlinked-part"];
        case "inventory_purchase_list": return structuredClone(orders);
        case "inventory_purchase_discard": orders[0].status = "discarded"; return;
        case "inventory_alerts": return { low: [], msl: [], expiring: [] };
        default: return [];
      }
    }};
  });
  await page.addScriptTag({ content: bundle[0].output.find(file => file.type === "chunk").code });
  await page.getByLabel("InvenTree site").selectOption("site-b");
  await page.getByRole("button", { name: "Draft low-stock orders" }).click();
  await page.getByText("site-b · Supplier #42 · draft").waitFor();
  assert.deepEqual(await page.getByRole("row").filter({ hasText: "R1" }).getByRole("cell").allTextContents(), ["R1", "17", "4"]);
  await page.getByRole("status").filter({ hasText: "unlinked-part" }).waitFor();
  page.once("dialog", dialog => dialog.dismiss());
  await page.getByRole("button", { name: "Create PO in InvenTree" }).click();
  await page.getByRole("button", { name: "Discard draft" }).click();
  await page.getByText("site-b · Supplier #42 · discarded").waitFor();
  assert.equal(await page.evaluate(() => window.calls.some(([cmd]) => cmd === "inventory_purchase_submit")), false);
  console.log("PASS supplier draft UI generation, review, cancellation and discard");
} finally {
  await browser.close();
}
