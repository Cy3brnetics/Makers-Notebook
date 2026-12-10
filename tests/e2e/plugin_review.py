"""Review two quarantined plugins through the Plugins column in an embedded debug build."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import run


def review(session, root):
    for kind in ["js", "wasm"]:
        plugin_id = "review-" + kind
        folder = root / ".maker" / "plugins" / plugin_id
        (folder / "assets").mkdir(parents=True)
        (folder / "assets" / "note.txt").write_text("Nested review asset")
        manifest = {"id": plugin_id, "name": plugin_id, "version": "1.0.0"}
        if kind == "js":
            (folder / "assets" / "large.txt").write_bytes(b"x" * (512 * 1024 + 1))
            for index in range(8):
                (folder / f"z{index}.txt").write_bytes(b"a" * (512 * 1024))
            manifest.update(capabilities=["cap:ui.statusbar"], contributes={
                "statusbar": [{"id": "s", "fn": "status", "every_s": 30}]})
            (folder / "main.js").write_text("// fixture\nfunction status() { return mn.project.root(); }")
        else:
            manifest["runtime"] = "wasmtime"
            # (module (func (export "_start")))
            (folder / "main.wasm").write_bytes(bytes.fromhex(
                "0061736d01000000 010401600000 03020100 070a01065f73746172740000 0a040102000b"))
        (folder / "plugin.json").write_text(json.dumps(manifest))
    session.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload()", str(root))
    session.wait("return document.querySelector('.shell') && document.body.innerText.includes('notes')", 30)
    session.chord("'")
    for kind in ["js", "wasm"]:
        plugin_id = "review-" + kind
        selector = f"[...document.querySelectorAll('button.row')].find(b=>b.textContent.includes('{plugin_id}'))"
        session.wait(f"return !!{selector}")
        session.js(f"{selector}.click()")
        session.wait(f"return document.querySelector('.dhead strong')?.textContent==='{plugin_id}'")
        session.click_button("assets/")
        session.click_button("note.txt")
        session.wait("return [...document.querySelectorAll('pre')].some(p=>p.textContent==='Nested review asset')")
        if kind == "js":
            session.click_button("large.txt")
            session.wait("return [...document.querySelectorAll('pre')].some(p=>p.textContent==='Preview size limit reached')")
        button = "main.js L2" if kind == "js" else "main.wasm L"
        line = session.js("const b=[...document.querySelectorAll('table button')].find(b=>b.textContent.startsWith(arguments[0])); if(!b) throw Error('Missing evidence'); b.click(); return Number(b.textContent.split(' L').pop())", button)
        expected = "function status" if kind == "js" else '(export "_start"'
        assert session.js("return [...document.querySelectorAll('pre')].some(p=>p.textContent.split('\\n')[arguments[1]-1]?.includes(arguments[0]))", expected, line)
        detail = session.invoke("plugin_get", {"id": plugin_id})["ok"]
        assert detail["state"]["state"] == "quarantined" and not detail["errors"], detail
        if kind == "js":
            files = {f["path"]: f for f in detail["files"]}
            assert files["assets/large.txt"]["text"] is None
            assert files["z6.txt"]["text"] == "a" * (512 * 1024)
            assert files["z7.txt"]["notice"] == "Preview size limit reached"
            assert sum(len((f["text"] or "").encode()) for f in files.values()) <= 4 * 1024 * 1024
            (root / ".maker" / "plugins" / plugin_id / "main.js").write_text("function status(){return 0}")
            response = session.invoke("plugin_approve", {"id": plugin_id, "hash": detail["hash"], "granted": []})
            assert "changed" in response["err"], response
            current = session.invoke("plugin_get", {"id": plugin_id})["ok"]
            assert current["hash"] != detail["hash"] and current["state"]["state"] == "quarantined"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "project"
        (root / "notes").mkdir(parents=True)
        (root / "notes" / "plan.md").write_text("# Review")
        profile = Path(tmp) / "home"
        profile.mkdir()
        env = dict(os.environ, HOME=str(profile), XDG_STATE_HOME=tmp + "/state",
                   XDG_DATA_HOME=tmp + "/data", XDG_CONFIG_HOME=tmp + "/config",
                   XDG_CACHE_HOME=tmp + "/cache")
        run.BASE = "http://127.0.0.1:4478"
        driver = subprocess.Popen([run.DRIVER, "--port", "4478", "--native-port", "4479"], env=env)
        try:
            time.sleep(1)
            session = run.Session()
            try:
                review(session, root)
                print("PASS quarantined JS/WASM approval review")
            finally:
                session.close()
        finally:
            driver.terminate()
            driver.wait(timeout=10)
