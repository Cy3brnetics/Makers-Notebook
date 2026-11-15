// Browser stand-in for @tauri-apps/plugin-dialog. Folder pickers become a
// project picker: projects on the server, or stored in this browser.
import { backend, serverJson } from "./backend";
import { listLocalProjects } from "./local";

interface OpenOptions {
  directory?: boolean;
  multiple?: boolean;
  title?: string;
}

async function projects(): Promise<string[]> {
  if (backend.mode === "server") return (await serverJson<{ id: string }[]>("GET", "/api/projects")).map((p) => p.id);
  return listLocalProjects();
}

export async function open(opts: OpenOptions = {}): Promise<string | null> {
  if (!opts.directory) throw "Choosing files from this computer is not available here yet: drag the file into the project instead.";
  const list = await projects().catch(() => [] as string[]);
  return new Promise((resolve) => {
    const wrap = document.createElement("div");
    wrap.className = "web-picker";
    wrap.setAttribute("role", "dialog");
    wrap.setAttribute("aria-label", "Choose a project");
    const where = backend.mode === "server" ? "on this server" : "stored in this browser";
    wrap.innerHTML = `<div class="web-picker-box"><h3></h3><p class="faint"></p><ul></ul><form><input placeholder="new-project" aria-label="New project name" pattern="[a-z0-9_-]{1,64}" /><button type="submit" class="primary">Create</button></form><div class="row"><button type="button" class="ghost cancel">Cancel</button></div></div>`;
    wrap.querySelector("h3")!.textContent = opts.title ?? "Open project";
    wrap.querySelector("p")!.textContent = list.length ? `Projects ${where}:` : `No projects ${where} yet. Name one to create it (a–z, 0–9, - and _).`;
    const ul = wrap.querySelector("ul")!;
    const done = (v: string | null) => {
      wrap.remove();
      resolve(v);
    };
    for (const id of list) {
      const li = document.createElement("li");
      const b = document.createElement("button");
      b.className = "ghost";
      b.textContent = id;
      b.dataset.project = id;
      b.onclick = () => done(id);
      li.append(b);
      ul.append(li);
    }
    const form = wrap.querySelector("form")!;
    form.onsubmit = async (e) => {
      e.preventDefault();
      const id = (form.querySelector("input") as HTMLInputElement).value.trim().toLowerCase();
      if (!/^[a-z0-9_-]{1,64}$/.test(id)) return;
      try {
        if (backend.mode === "server") await serverJson("POST", "/api/projects", { id });
        done(id);
      } catch (err) {
        (wrap.querySelector("p") as HTMLElement).textContent = String(err);
      }
    };
    (wrap.querySelector(".cancel") as HTMLButtonElement).onclick = () => done(null);
    wrap.addEventListener("keydown", (e) => e.key === "Escape" && done(null));
    document.body.append(wrap);
    (wrap.querySelector(list.length ? "ul button" : "input") as HTMLElement | null)?.focus();
  });
}

export async function save(): Promise<string | null> {
  throw "Saving to this computer is not available here yet.";
}
export async function ask(message: string): Promise<boolean> {
  return confirm(message);
}
export async function confirm_(message: string): Promise<boolean> {
  return confirm(message);
}
export { confirm_ as confirm };
export async function message(m: string): Promise<void> {
  alert(m);
}
