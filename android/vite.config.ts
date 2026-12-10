import { defineConfig, mergeConfig } from "vite";
import { fileURLToPath } from "node:url";
import notebookConfig from "../vite.config";

const root = fileURLToPath(new URL("../", import.meta.url));
export default defineConfig(async env => {
  const web = await notebookConfig({ ...env, mode: "web" });
  return mergeConfig(web, {
    root,
    build: { outDir: root + "android/dist" },
    plugins: [{
      name: "android-native-devices",
      transformIndexHtml: { order: "pre", handler() {
        return [{ tag: "script", attrs: { type: "module", src: "/android/devices.ts" }, injectTo: "head-prepend" }];
      } },
    }],
  });
});
