/// <reference types="node" />
import { defineConfig, type Plugin } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";

// Cross-origin isolation (§2.5 R4). Tauri's `app.security.headers` only
// applies to built output, so the dev and preview servers set them too.
const isolation = {
  "Cross-Origin-Opener-Policy": "same-origin",
  "Cross-Origin-Embedder-Policy": "require-corp",
};

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8")) as { version: string };
const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

/** PWA bits for `--mode web`: manifest link, web app manifest, and a
 *  service worker that precaches every emitted file (Phase 11). */
function pwa(): Plugin {
  return {
    name: "mn-pwa",
    transformIndexHtml(html) {
      return html.replace(
        "</head>",
        `    <link rel="manifest" href="/manifest.webmanifest" />\n    <meta name="theme-color" content="#0f1115" />\n    <link rel="apple-touch-icon" href="/icon-192.png" />\n  </head>`,
      );
    },
    generateBundle(_, bundle) {
      const files = Object.keys(bundle).filter((f) => !f.endsWith(".map"));
      files.push("index.html", "icon.svg", "icon-192.png", "icon-512.png", "manifest.webmanifest");
      const version = createHash("sha256").update(files.sort().join("\n")).digest("hex").slice(0, 12);
      const sw = readFileSync(here("./src/lib/web/sw.js"), "utf8")
        .replace("__VERSION__", version)
        .replace("__PRECACHE__", JSON.stringify([...new Set(files)].map((f) => `/${f}`)));
      this.emitFile({ type: "asset", fileName: "sw.js", source: sw });
      this.emitFile({
        type: "asset",
        fileName: "manifest.webmanifest",
        source: JSON.stringify(
          {
            name: "Maker's Notebook",
            short_name: "Notebook",
            description: "Notes, code and bench tools for makers",
            start_url: "/",
            scope: "/",
            display: "standalone",
            background_color: "#0f1115",
            theme_color: "#0f1115",
            icons: [
              { src: "/icon-192.png", sizes: "192x192", type: "image/png" },
              { src: "/icon-512.png", sizes: "512x512", type: "image/png" },
              { src: "/icon.svg", sizes: "any", type: "image/svg+xml" },
            ],
          },
          null,
          2,
        ),
      });
      this.emitFile({ type: "asset", fileName: "icon-192.png", source: readFileSync(here("./src-tauri/icons/128x128@2x.png")) });
      this.emitFile({ type: "asset", fileName: "icon-512.png", source: readFileSync(here("./src-tauri/icons/icon.png")) });
    },
  };
}

export default defineConfig(({ mode }) => {
  const web = mode === "web";
  const shim = (n: string) => here(`./src/lib/web/${n}.ts`);
  return {
    plugins: [svelte(), ...(web ? [pwa()] : [])],
    clearScreen: false,
    define: {
      "import.meta.env.MN_WEB": JSON.stringify(web),
      __APP_VERSION__: JSON.stringify(pkg.version),
    },
    resolve: web
      ? {
          alias: [
            { find: /^@tauri-apps\/api\/core$/, replacement: shim("core") },
            { find: /^@tauri-apps\/api\/event$/, replacement: shim("event") },
            { find: /^@tauri-apps\/api\/window$/, replacement: shim("window") },
            { find: /^@tauri-apps\/plugin-dialog$/, replacement: shim("dialog") },
          ],
        }
      : {},
    optimizeDeps: { exclude: ["@sqlite.org/sqlite-wasm"] },
    worker: { format: "es" },
    server: {
      port: 1420,
      strictPort: true,
      headers: isolation,
      watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/crates/**"] },
    },
    preview: { headers: isolation },
    build: { target: "es2022", sourcemap: true, outDir: web ? "dist-web" : "dist", emptyOutDir: true },
  };
});
