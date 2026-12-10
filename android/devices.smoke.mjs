// Exercise the Android asset bundle using the same IPC boundary as the native plugins.
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { chromium } from "playwright";

const browser = await chromium.launch();
try {
  const page = await browser.newPage({ serviceWorkers: "block" });
  await page.route("https://android.local/**", async route => {
    const path = new URL(route.request().url()).pathname;
    if (path.startsWith("/api/")) return route.fulfill({ status: 404, body: "" });
    await route.fulfill({ path: resolve("android/dist", "." + (path === "/" ? "/index.html" : path)) });
  });
  await page.addInitScript(() => {
    let reads = 0;
    window.calls = [];
    window.__TAURI_INTERNALS__ = { invoke: async (cmd, args) => {
      window.calls.push([cmd,args]);
      switch (cmd) {
        case "plugin:serialplugin|available_ports": return { "/usb/42": { vid: "2341", pid: "43" } };
        case "plugin:serialplugin|open": return args.path;
        case "plugin:serialplugin|read_binary":
          if (++reads === 1) throw "no data received within 100 ms";
          await new Promise(r => setTimeout(r, 10));
          return [65, 10];
        case "plugin:serialplugin|write_binary": return args.value.length;
        case "plugin:serialplugin|close": return;
        case "plugin:barcode-scanner|request_permissions": return { camera: "granted" };
        case "plugin:barcode-scanner|scan": return { content: "PART-42" };
        default: throw Error(cmd);
      }
    } };
  });
  await page.goto("https://android.local/");
  await page.waitForFunction(() => !!document.querySelector("button[hidden]") && !!Object.getOwnPropertyDescriptor(navigator, "serial"));
  const bytes = await page.evaluate(async () => {
    const [device] = await navigator.serial.getPorts();
    await device.open({ baudRate: 115200 });
    const reader = device.readable.getReader();
    await reader.read();
    const { value } = await reader.read();
    await reader.cancel();
    const writer = device.writable.getWriter();
    await writer.write(new Uint8Array([66]));
    await device.close();
    const field = document.createElement("textarea");
    field.id = "scan-test";
    document.body.append(field);
    field.focus();
    return Array.from(value);
  });
  assert.deepEqual(bytes, [65,10]);
  await page.getByRole("button", { name: "Scan barcode", exact: true }).click();
  assert.equal(await page.locator("#scan-test").inputValue(), "PART-42");
  console.log("Android USB read/write/close and scanner insertion passed with mock IPC");
} finally {
  await browser.close();
}
