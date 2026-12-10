import "./app.css";
import "./designs.css";
import "./lib/design.svelte";
import { mount } from "svelte";
import App from "./App.svelte";

async function boot(): Promise<void> {
  const target = document.getElementById("app")!;
  if (import.meta.env.MN_WEB) {
    const { detectBackend, backend } = await import("./lib/web/backend");
    await detectBackend();
    if ("serviceWorker" in navigator && import.meta.env.PROD) {
      void navigator.serviceWorker.register("/sw.js", { scope: "/" }).then(() => {
        // First visit on a host without COOP/COEP: the worker adds them; reload once to get isolation.
        if (!crossOriginIsolated && !sessionStorage.getItem("mn.coi-reload") && navigator.serviceWorker.controller === null) {
          sessionStorage.setItem("mn.coi-reload", "1");
          void navigator.serviceWorker.ready.then(() => location.reload());
        }
      });
    }
    if (backend.mode === "server" && !backend.me) {
      const { default: Login } = await import("./lib/components/web/Login.svelte");
      mount(Login, { target });
      return;
    }
    window.addEventListener("mn:signed-out", () => location.reload());
  }
  mount(App, { target });
}

void boot();
