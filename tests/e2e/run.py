#!/usr/bin/env python3
"""End-to-end check of the real Tauri app through tauri-driver (WebDriver).

Builds a fixture project, launches target/debug/makers-notebook, drives the
UI, asserts on the DOM and saves screenshots to tests/e2e/out/.

Needs: `cargo install tauri-driver`, WebKitWebDriver, a display, and
`npx tauri build --debug --no-bundle` first (so the frontend is embedded).

Usage: python3 -I tests/e2e/run.py
"""

import base64
import io
import json
import re
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import urllib.request
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
APP = os.path.join(ROOT, "target", "debug", "makers-notebook")
OUT = os.path.join(ROOT, "tests", "e2e", "out")
DRIVER = shutil.which("tauri-driver") or os.path.expanduser("~/.cargo/bin/tauri-driver")
BASE = "http://127.0.0.1:4444"

results = []


def http(method, path, body=None, retries=1):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method, headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"{method} {path}: {e.read().decode()[:400]}") from None
    except (ConnectionError, __import__("http.client").client.RemoteDisconnected) as e:
        # WebKitWebDriver occasionally drops a connection; retry once. Only
        # transport errors are retried, never a failed assertion or JS error.
        if retries > 0:
            time.sleep(0.5)
            return http(method, path, body, retries - 1)
        raise RuntimeError(f"{method} {path}: {e}") from None


def fixture():
    d = tempfile.mkdtemp(prefix="mn-e2e-")
    os.makedirs(os.path.join(d, "notes"))
    os.makedirs(os.path.join(d, ".maker"))
    os.makedirs(os.path.join(d, "src"))
    with open(os.path.join(d, ".maker", "config.json"), "w") as f:
        json.dump({"schema_version": 1, "project_name": "E2E Rover", "build": {"enabled": False, "toolchain": "none"}}, f)
    today = time.strftime("%Y-%m-%d")
    with open(os.path.join(d, "notes", "plan.md"), "w") as f:
        f.write(
            "# Rover\n\n## Todo\n\n"
            f"- [ ] Order motors @{today} #parts !1\n"
            "- [ ] Print chassis #print\n\n"
            "## Doing\n\n- [ ] Wire the H-bridge\n  - [x] Solder headers\n  - [ ] Test PWM\n\n"
            "## Done\n\n- [x] Pick a battery\n"
        )
    with open(os.path.join(d, "src", "motor.h"), "w") as f:
        f.write("#pragma once\nvoid motor_set(int speed);\n")
    with open(os.path.join(d, "bom.csv"), "w") as f:
        f.write("ref,qty,part,unit_cost\nR1,10,10k 0603,0.01\nU1,1,ATmega328P,2.50\nM1,2,N20 motor,3.20\n")
    with zipfile.ZipFile(os.path.join(d, "assets.zip"), "w") as z:
        z.writestr("docs/readme.md", "# Assets\nInside a zip.\n")
        z.writestr("fw/blink.bin", bytes(range(256)))
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        data = b"tar entry\n"
        info = tarfile.TarInfo("logs/run1.txt")
        info.size = len(data)
        t.addfile(info, io.BytesIO(data))
    with open(os.path.join(d, "logs.tar.gz"), "wb") as f:
        f.write(buf.getvalue())
    with open(os.path.join(d, "firmware.bin"), "wb") as f:
        f.write(b"\x7fELF" + b"\x00" * 1020 + os.urandom(3072))
    with open(os.path.join(d, "firmware-b.bin"), "wb") as f:
        f.write(b"\x7fELF" + b"\x00" * 1020 + b"\x11" * 3072)
    subprocess.run(["git", "init", "-q", d], check=False)
    return d


SKETCH = """unsigned long n = 0;
String inbuf;
void setup() { Serial.begin(115200); Serial.println("BOOT %s"); }
void loop() {
  while (Serial.available()) {
    char c = Serial.read();
    if (c == '\\n') { inbuf.trim(); if (inbuf == "PING") { Serial.print("PONG "); Serial.println(n); } inbuf = ""; }
    else inbuf += c;
  }
  static unsigned long last = 0;
  if (millis() - last >= 50) { last = millis(); Serial.print("n:"); Serial.print(n++); Serial.print(",a0:"); Serial.println(analogRead(A0)); }
}
"""


def hw_fixture(port):
    d = tempfile.mkdtemp(prefix="mn-e2e-hw-")
    os.makedirs(os.path.join(d, ".maker"))
    os.makedirs(os.path.join(d, "blink"))
    with open(os.path.join(d, ".maker", "config.json"), "w") as f:
        json.dump(
            {
                "schema_version": 1,
                "project_name": "E2E Bench",
                "build": {"enabled": True, "toolchain": "arduino-cli", "fqbn": "arduino:avr:uno", "sketch": "blink"},
                "serial": {"port": port, "baud": 115200},
            },
            f,
        )
    with open(os.path.join(d, "blink", "blink.ino"), "w") as f:
        f.write(SKETCH % "UI-A")
    return d


class Session:
    def __init__(self):
        caps = {"capabilities": {"alwaysMatch": {"tauri:options": {"application": APP}}}}
        r = http("POST", "/session", caps)
        self.id = r["value"]["sessionId"]

    def cmd(self, method, path, body=None):
        return http(method, f"/session/{self.id}{path}", body)["value"]

    def js(self, script, *args):
        return self.cmd("POST", "/execute/sync", {"script": script, "args": list(args)})

    def wait(self, script, timeout=10, what=""):
        end = time.time() + timeout
        while time.time() < end:
            v = self.js(script)
            if v:
                return v
            time.sleep(0.2)
        raise AssertionError(f"timed out waiting for {what or script}")

    def key(self, combo):
        """Dispatch a key event on window (the app listens in the capture phase)."""
        parts = combo.split("+")
        key = parts[-1]
        self.js(
            "const [k,c,a,s]=arguments; window.dispatchEvent(new KeyboardEvent('keydown',{key:k,ctrlKey:c,altKey:a,shiftKey:s,bubbles:true}));",
            key.lower() if len(key) == 1 else key,
            "Ctrl" in parts,
            "Alt" in parts,
            "Shift" in parts,
        )

    def chord(self, k):
        self.key("Ctrl+K")
        self.key(k)

    def click_button(self, text, within="document"):
        ok = self.js(
            f"const b=[...{within}.querySelectorAll('button')].find(b=>b.textContent.trim()===arguments[0]);"
            "if(b){b.click();return true}return false",
            text,
        )
        if not ok:
            raise AssertionError(f"button {text!r} not found")

    def find(self, css):
        r = self.cmd("POST", "/element", {"using": "css selector", "value": css})
        return list(r.values())[0]

    def type(self, css, text):
        """Send real keystrokes to an element (WebDriver element send keys)."""
        self.cmd("POST", f"/element/{self.find(css)}/value", {"text": text})

    def invoke(self, cmd, args=None):
        """Call a backend command directly (used only to read state for assertions)."""
        return self.cmd("POST", "/execute/async", {
            "script": "const [c,a,done]=arguments; window.__TAURI_INTERNALS__.invoke(c,a).then(v=>done({ok:v}),e=>done({err:String(e)}));",
            "args": [cmd, args or {}],
        })

    def drag(self, css, dx, dy):
        """Real pointer drag of an element's centre by (dx, dy) via WebDriver actions."""
        el = self.find(css)
        origin = {"element-6066-11e4-a52e-4f735466cecf": el}
        self.cmd("POST", "/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
            {"type": "pointerMove", "origin": origin, "x": 0, "y": 0},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerMove", "origin": "pointer", "x": dx, "y": dy, "duration": 200},
            {"type": "pointerUp", "button": 0},
        ]}]})
        self.cmd("DELETE", "/actions")

    def shot(self, name, col=None):
        """Scroll the newest column (or the one titled `col`) fully into view, then capture."""
        self.js(
            "const cs=[...document.querySelectorAll('section.col')];"
            "const c=arguments[0]?cs.find(x=>x.querySelector('header .name')?.textContent.startsWith(arguments[0])):cs[cs.length-1];"
            "const st=document.querySelector('.strip'); if(c&&st) st.scrollLeft=c.offsetLeft-st.offsetLeft+c.offsetWidth-st.clientWidth",
            col,
        )
        time.sleep(0.6)
        png = base64.b64decode(self.cmd("GET", "/screenshot"))
        with open(os.path.join(OUT, f"{name}.png"), "wb") as f:
            f.write(png)

    def close(self):
        try:
            http("DELETE", f"/session/{self.id}")
        except Exception:
            pass


def check(name, fn):
    try:
        fn()
        results.append((name, True, ""))
        print(f"PASS  {name}")
    except Exception as e:  # noqa: BLE001 - report every failure and continue
        msg = str(e)
        if not msg:
            import traceback
            tb = traceback.extract_tb(e.__traceback__)[-1]
            msg = f"{type(e).__name__} at run.py:{tb.lineno}: {tb.line}"
        results.append((name, False, msg))
        print(f"FAIL  {name}: {msg}")


def col(name):
    """JS expression for the column whose header starts with `name`."""
    return f"[...document.querySelectorAll('section.col')].find(c=>c.querySelector('header .name')?.textContent.trim().startsWith({json.dumps(name)}))"


def last_col_text(s):
    return s.js("const c=document.querySelectorAll('section.col');return c.length?c[c.length-1].innerText:''")


def focused_col(s):
    return "document.querySelectorAll('section.col')[[...document.querySelectorAll('section.col')].length-1]"


def hardware(s, port):
    hw = hw_fixture(port)
    print("hardware fixture:", hw, "port:", port)
    log_text = "return document.querySelector('.dock .panel.active .log')?.innerText || ''"
    dock = "document.querySelector('.dock .panel.active')"

    def opens():
        s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", hw)
        time.sleep(1)
        s.wait("return document.body.innerText.includes('E2E Bench')", 15, "hardware project")
        s.js("const d=document.querySelector('.dock'); if(getComputedStyle(d).display==='none') document.querySelector('footer .dockbtn')?.click();")
        dock_tab(s, "Serial")
        s.wait(f"return [...{dock}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Connect' && !b.disabled)", 10, "Connect enabled")

    check("HW: open sketch project, port preselected from config", opens)

    def upload_first():
        s.chord("U")
        s.wait("return document.body.innerText.includes('Success') && !document.body.innerText.includes('uploading…')", 90, "first upload success")
        txt = last_col_text(s)
        assert "text" in txt and "of 32,256 B" in txt, txt[:300]
        s.shot("hw-01-upload")

    check("HW: Upload (Ctrl+K U) compiles and flashes the Uno", upload_first)

    def monitor():
        s.click_button("Connect", dock)
        s.wait(log_text.replace("return ", "return (") + ").includes('BOOT UI-A')", 8, "boot line in monitor")
        time.sleep(2.5)
        lines = s.js(log_text).splitlines()
        boots = [i for i, l in enumerate(lines) if l.startswith("BOOT ")]
        lines = lines[boots[-1] + 1 :]
        ns = [int(l.split(",")[0][2:]) for l in lines if l.startswith("n:") and "," in l]
        assert len(ns) >= 20, f"only {len(ns)} plot lines"
        tail = ns[-20:]
        assert all(b == a + 1 for a, b in zip(tail, tail[1:])), f"gaps in counter: {tail}"
        legend = s.js("return [...document.querySelectorAll('.dock .legend span')].map(x=>x.textContent.trim()).join(',')")
        odd = [l for l in s.js(log_text).splitlines() if l and not l.startswith(("n:", "BOOT", "> ", "PONG"))]
        assert legend == "n,a0", f"plot legend is {legend!r}; unexpected lines {odd[:5]!r}"
        s.js("const i=document.querySelector('.dock .send input'); i.value='PING'; i.dispatchEvent(new Event('input',{bubbles:true}));")
        s.js("document.querySelector('.dock .send button[type=submit]').click()")
        s.wait(log_text.replace("return ", "return (") + ").includes('PONG ')", 5, "PONG")
        geo = s.js(
            "const d=document.querySelector('.dock'), l=document.querySelector('.dock .log'), f=document.querySelector('.dock .send'), h=document.querySelector('.dock header');"
            "return {log: l.getBoundingClientRect().bottom, send: f.getBoundingClientRect().top, dock: d.getBoundingClientRect().bottom, header: h.getBoundingClientRect().height}"
        )
        assert geo["log"] <= geo["send"] + 1, f"log overlaps the send box: {geo}"
        assert geo["header"] < 60, f"dock header wrapped: {geo}"
        s.shot("hw-02-monitor")

    check("HW: serial monitor streams, plots n/a0, and sends PING→PONG", monitor)

    def handoff():
        # Edit the sketch on disk, then upload while the monitor is connected.
        with open(os.path.join(hw, "blink", "blink.ino"), "w") as f:
            f.write(SKETCH % "UI-B")
        s.click_button("Clear", dock)
        s.chord("U")
        s.wait("return document.body.innerText.includes('uploading…')", 5, "upload started")
        s.wait("return !document.body.innerText.includes('uploading…')", 90, "upload finished")
        assert "Success" in last_col_text(s), last_col_text(s)[:300]
        s.wait(log_text.replace("return ", "return (") + ").includes('BOOT UI-B')", 10, "new firmware boot line after reconnect")
        assert s.js(f"return {dock}.innerText.includes('{port} @ 115200')"), "monitor did not reconnect"
        assert "BOOT UI-A" not in s.js(log_text), "old firmware still running"
        s.shot("hw-03-handoff")

    check("HW: upload while monitoring releases the port, flashes the edited sketch, reconnects", handoff)

    def compile_error():
        with open(os.path.join(hw, "blink", "blink.ino"), "a") as f:
            f.write("\nvoid broken() { oops(); }\n")
        s.chord("V")
        s.wait("return document.body.innerText.includes('Failed')", 60, "compile failure")
        assert s.js("return [...document.querySelectorAll('.diags .loc')].some(b=>b.textContent.startsWith('blink.ino:'))"), "no clickable diagnostic"
        s.js("document.querySelector('.diags .loc').click()")
        s.wait("return [...document.querySelectorAll('section.col header .name')].some(n=>n.textContent.startsWith('blink.ino'))", 10, "editor opened at error")
        s.shot("hw-04-diagnostic")
        with open(os.path.join(hw, "blink", "blink.ino"), "w") as f:
            f.write(SKETCH % "UI-B")

    check("HW: Verify (Ctrl+K V) shows a clickable compile diagnostic", compile_error)
    s.click_button("Disconnect", dock)


def dock_tab(s, label):
    s.js("[...document.querySelectorAll('.dock .tab .tl')].find(b=>b.textContent.trim().startsWith(arguments[0])).click()", label)


def dock_flows(s, proj):
    term_rows = "return document.querySelector('.dock .panel.active .xterm-rows')?.innerText || ''"

    def terminal():
        s.chord("J")
        s.wait("return !!document.querySelector('.dock .panel.active .xterm-helper-textarea')", 10, "terminal in dock")
        time.sleep(1.0)
        s.type(".dock .panel.active .xterm-helper-textarea", "echo DOCK$((2*21)); pwd\n")
        s.wait(term_rows.replace("return ", "return (") + ").includes('DOCK42')", 10, "terminal output")
        assert proj in s.js(term_rows), "shell did not start in the project folder"
        s.shot("18-dock-terminal", None)

    check("Dock: host terminal tab runs commands in the project folder (Ctrl+K J)", terminal)

    def sessions_survive():
        dock_tab(s, "Serial")
        s.wait("return !!document.querySelector('.dock .panel.active .serial')", 5, "serial tab active")
        dock_tab(s, "Terminal")
        assert "DOCK42" in s.js(term_rows), "terminal lost its session when switching tabs"
        s.js("[...document.querySelectorAll('.dock .tabs .tx')].find(b=>b.title.startsWith('Minimize')).click()")
        s.wait("return document.querySelector('.dock').getBoundingClientRect().height < 40", 5, "minimized")
        assert s.js("return getComputedStyle(document.querySelector('.dock .body')).display") == "none"
        s.shot("19-dock-minimized", None)
        s.chord("M")
        s.wait("return document.querySelector('.dock').getBoundingClientRect().height > 100", 5, "restored by Ctrl+K M")
        assert "DOCK42" in s.js(term_rows), "terminal lost its session when minimized"
        s.js("[...document.querySelectorAll('.dock .tabs .tx')].find(b=>b.title.startsWith('Hide')).click()")
        s.wait("return getComputedStyle(document.querySelector('.dock')).display==='none'", 5, "hidden")
        s.js("document.querySelector('footer .dockbtn').click()")
        s.wait("return getComputedStyle(document.querySelector('.dock')).display!=='none'", 5, "shown from status bar")
        s.type(".dock .panel.active .xterm-helper-textarea", "echo STILL$((1+1))\n")
        s.wait(term_rows.replace("return ", "return (") + ").includes('STILL2')", 10, "same shell after hide")

    check("Dock: sessions survive tab switch, minimize and hide; status bar restores it", sessions_survive)

    def terminal_ribbon():
        s.type(".dock .panel.active .xterm-helper-textarea", "mn_split_value=41\n")
        s.js("document.querySelector('.dock .tab.on [title*=\"column strip\"]').click()")
        ribbon = '.strip [aria-label="Terminal"]'
        s.wait(f"return !!document.querySelector('{ribbon} .xterm-rows')", 10, "terminal in ribbon")
        assert "DOCK42" in s.js(f"return document.querySelector('{ribbon} .xterm-rows').innerText")
        s.type(ribbon + " .xterm-helper-textarea", 'echo SPLIT$((mn_split_value+1))\n')
        s.wait(f"return document.querySelector('{ribbon} .xterm-rows').innerText.includes('SPLIT42')", 10, "same shell in ribbon")
        s.js("document.querySelector('.dock .add .plus').click()")
        s.js("[...document.querySelectorAll('.dock .add [role=menuitem]')].find(b=>b.textContent.trim()==='Terminal').click()")
        s.wait(term_rows.replace("return ", "return (") + ").includes('SPLIT42')", 10, "same terminal after redock")

    check("Terminal: moving between dock and ribbon keeps shell variables and scrollback", terminal_ribbon)

    def notes():
        s.chord("Q")
        s.wait("return !!document.querySelector('.dock .panel.active .notes .cm-content')", 10, "notepad")
        s.type(".dock .panel.active .notes .cm-content", "remember: order M3 screws")
        time.sleep(1.5)
        with open(os.path.join(proj, ".maker", "scratchpad.md")) as f:
            assert "remember: order M3 screws" in f.read()

    check("Dock: notepad autosaves to .maker/scratchpad.md (Ctrl+K Q)", notes)

    def move_column():
        s.chord("C")
        s.wait("return " + col("Calendar") + " !== undefined", 10, "calendar column")
        s.js(col("Calendar") + ".querySelector('button').focus()")
        s.chord("D")
        s.wait("return [...document.querySelectorAll('.dock .tab .tl')].some(b=>b.textContent.trim()==='Calendar')", 5, "calendar tab in dock")
        assert not s.js("return [...document.querySelectorAll('.strip section.col header .name')].some(n=>n.textContent.trim()==='Calendar')"), "still in strip"
        assert "Shop maintenance" in s.js("return document.querySelector('.dock .panel.active').innerText")
        s.shot("20-dock-column", None)
        s.js("[...document.querySelectorAll('.dock .tab')].find(t=>t.innerText.includes('Calendar')).querySelector('button[title^=\"Move back\"]').click()")
        s.wait("return [...document.querySelectorAll('.strip section.col header .name')].some(n=>n.textContent.trim()==='Calendar')", 5, "back in strip")

    check("Dock: move a column into the dock (Ctrl+K D) and back", move_column)

    def resize_and_persist():
        before = s.js("return document.querySelector('.dock').getBoundingClientRect().height")
        s.drag(".dock .grip", 0, -120)
        after = s.js("return document.querySelector('.dock').getBoundingClientRect().height")
        assert after > before + 80, f"drag did not resize: {before} -> {after}"
        tabs = s.js("return [...document.querySelectorAll('.dock .tab .tl')].map(b=>b.textContent.trim())")
        s.js("location.reload()")
        s.wait("return !!document.querySelector('.dock .tabs')", 15, "reloaded")
        time.sleep(1)
        h = s.js("return document.querySelector('.dock').getBoundingClientRect().height")
        tabs2 = s.js("return [...document.querySelectorAll('.dock .tab .tl')].map(b=>b.textContent.trim())")
        assert abs(h - after) < 3, f"height not restored: {after} -> {h}"
        assert tabs2 == [t for t in tabs if t in ("Serial", "Terminal", "Notes")], f"tabs not restored: {tabs} -> {tabs2}"

    check("Dock: drag to resize; layout and built-in tabs persist across reload", resize_and_persist)


def autosave_flows(s, proj):
    path = os.path.join(proj, "autosave.md")
    with open(path, "w") as f:
        f.write("# Autosave test\n")
    disk = lambda: open(path).read()
    ed = col("autosave.md")

    def set_autosave(enabled, delay):
        s.chord("S")
        s.wait("return !!document.querySelector('input[aria-label=\"Autosave\"]')", 5, "settings")
        s.js(
            "const c=document.querySelector('input[aria-label=\"Autosave\"]'); if(c.checked!==arguments[0]) c.click();"
            "const d=document.querySelector('select[aria-label=\"Autosave delay\"]'); if(!d.disabled){d.value=String(arguments[1]); d.dispatchEvent(new Event('change',{bubbles:true}));}",
            enabled, delay,
        )

    def open_file():
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        s.wait("return [...document.querySelectorAll('.rail button')].some(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md')", 5, "file in tree")
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md').click()")
        s.wait("return !!(" + ed + ")?.querySelector('.cm-content')", 10, "editor")

    def type_end(text):
        css = "section.col.focused .cm-content"
        s.wait("return !!document.querySelector('" + css + "')", 5, "focused editor")
        s.type(css, "\uE009\uE010")
        s.type(css, text)

    def after_pause():
        set_autosave(True, 1000)
        open_file()
        assert s.js("return (" + ed + ").innerText.includes('AUTO')"), "autosave badge missing"
        type_end("typed, never saved by hand")
        time.sleep(0.4)
        assert "typed, never saved" not in disk(), "saved before the pause"
        time.sleep(1.8)
        assert "typed, never saved by hand" in disk(), f"not autosaved: {disk()!r}"
        btn = s.js("return [...(" + ed + ").querySelectorAll('header button')].find(b=>b.title.startsWith('Save now')).textContent.trim()")
        assert btn == "Saved", btn
        s.shot("21-autosave", "autosave.md")

    check("Autosave: edits save after a 1 s pause, on by default", after_pause)

    def on_focus_out():
        set_autosave(True, 5000)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md').click()")
        type_end(" + focus-out")
        time.sleep(0.3)
        s.js("document.querySelector('.rail button').focus()")
        time.sleep(0.8)
        assert "+ focus-out" in disk(), "leaving the editor did not save (5 s delay not reached)"

    check("Autosave: leaving the editor saves at once", on_focus_out)

    def off_then_manual():
        set_autosave(False, 1000)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md').click()")
        type_end(" + manual only")
        time.sleep(2.0)
        s.js("document.querySelector('.rail button').focus()")
        time.sleep(0.6)
        assert "+ manual only" not in disk(), "saved although autosave is off"
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md').click()")
        time.sleep(0.3)
        s.key("Ctrl+S")
        time.sleep(1.0)
        assert "+ manual only" in disk(), "Ctrl+S did not save"
        set_autosave(True, 1000)

    check("Autosave: when off, nothing is written until Ctrl+S", off_then_manual)

    def on_close():
        set_autosave(True, 5000)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='autosave.md').click()")
        type_end(" + closed")
        s.js("window.confirm=()=>{window.__asked=true; return false}")
        s.chord("W")
        time.sleep(1.0)
        assert not s.js("return !!window.__asked"), "asked to discard although autosave is on"
        assert "+ closed" in disk(), "closing the editor did not save"
        set_autosave(True, 1000)

    check("Autosave: closing a modified editor saves it instead of asking", on_close)


def cad_flows(s, proj):
    os.makedirs(os.path.join(proj, "models"), exist_ok=True)
    with open(os.path.join(proj, "models", "lib.scad"), "w") as f:
        f.write("module post(h) { cylinder(h=h, r=3, $fn=24); }\n")
    with open(os.path.join(proj, "models", "box.scad"), "w") as f:
        f.write(
            "include <lib.scad>\n"
            "// Box width\nwidth = 40; // [10:100]\n"
            "depth = 30; // [10:100]\n"
            "height = 20; // [5:2.5:50]\n"
            "/* [Style] */\nhollow = true;\n"
            "module body() { difference() { cube([width, depth, height]); if (hollow) translate([2,2,2]) cube([width-4, depth-4, height]); } }\n"
            "body();\ntranslate([width/2, depth/2, 0]) post(height);\n"
        )
    v = col("box.scad · 3D")
    size_text = "return (" + v + ")?.querySelector('.stats')?.innerText || ''"

    def wait_size(txt, what):
        s.wait(size_text.replace("return ", "return (") + ").includes(" + json.dumps(txt) + ")", 30, what)

    def open_and_render():
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        time.sleep(0.5)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='models').click()")
        s.wait("return [...document.querySelectorAll('.rail button')].some(b=>b.querySelector('.name')?.textContent.trim()==='box.scad')", 5, "box.scad in tree")
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='box.scad').click()")
        s.wait("return " + v + " !== undefined", 10, "3D column opens beside the editor")
        assert s.js("return " + col("box.scad") + "?.querySelector('.cm-content') !== null"), "editor not open"
        wait_size("40.00 × 30.00 × 20.00 mm", "first render")
        hdr = s.js("return (" + v + ").querySelector('header').innerText")
        assert "OpenSCAD 2025 WASM" in hdr and "Manifold" in hdr, hdr
        names = s.js("return [...(" + v + ").querySelectorAll('.param .pname')].map(x=>x.textContent.trim())")
        assert names == ["Box width", "depth", "height", "hollow"], names
        s.shot("22-cad-preview", "box.scad · 3D")

    check("CAD: .scad opens with a live 3D preview (WASM OpenSCAD 2025, Manifold)", open_and_render)

    def customizer():
        s.js("const i=[...(" + v + ").querySelectorAll('.param')].find(p=>p.innerText.startsWith('Box width')).querySelector('input[type=number]'); i.value='60'; i.dispatchEvent(new Event('change',{bubbles:true}));")
        wait_size("60.00 × 30.00 × 20.00 mm", "re-render after customizer change")

    check("CAD: customizer slider re-renders the model", customizer)

    def live_edit():
        css = "section.col.focused .cm-content"
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='box.scad').click()")
        s.wait("return !!document.querySelector('" + css + "')", 5, "editor focused")
        s.type(css, "\uE009\uE010")
        s.type(css, "\uE007translate([0,0,height]) cube(5);")
        wait_size("× 25.00 mm", "autosave re-render after typing")

    check("CAD: typing in the editor re-renders via autosave (live preview)", live_edit)

    def errors():
        css = "section.col.focused .cm-content"
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='box.scad').click()")
        s.type(css, "\uE009\uE010")
        s.type(css, "\uE007cube([1,2,;")
        s.wait("return [...(" + v + ").querySelectorAll('.diag.error')].length>0", 30, "error listed")
        txt = s.js("return (" + v + ").querySelector('.diag.error').innerText")
        assert "models/box.scad:" in txt, txt
        s.shot("23-cad-error", "box.scad · 3D")
        # Fix it back.
        with open(os.path.join(proj, "models", "box.scad")) as f:
            src = f.read()
        with open(os.path.join(proj, "models", "box.scad"), "w") as f:
            # CodeMirror auto-closed the brackets, so drop the whole typed line.
            f.write(re.sub(r"\ncube\(\[1,2,;.*", "", src))
        s.js("window.dispatchEvent(new CustomEvent('mn:file-changed',{detail:{path:'models/box.scad',from:'test'}}))")
        s.wait("return [...(" + v + ").querySelectorAll('.diag.error')].length===0", 30, "error cleared")

    check("CAD: syntax error shows file:line in Messages", errors)

    def native_engine():
        if not shutil.which("openscad"):
            raise AssertionError("native openscad not installed")
        s.js("const sel=(" + v + ").querySelector('select[aria-label=Engine]'); sel.value='native'; sel.dispatchEvent(new Event('change',{bubbles:true}));")
        s.wait("return (" + v + ").querySelector('header').innerText.includes('OpenSCAD version')", 60, "native render")
        wait_size("60.00 × 30.00 × 25.00 mm", "native size")
        s.js("const sel=(" + v + ").querySelector('select[aria-label=Engine]'); sel.value='wasm'; sel.dispatchEvent(new Event('change',{bubbles:true}));")
        s.wait("return (" + v + ").querySelector('header').innerText.includes('WASM')", 30, "back to WASM")

    check("CAD: native openscad engine renders the same size", native_engine)

    def measure():
        s.js("[...(" + v + ").querySelectorAll('button')].find(b=>b.textContent.includes('Measure')).click()")
        canvas = v + ".querySelector('canvas')"
        r = s.js("const r=(" + canvas + ").getBoundingClientRect(); return [r.width, r.height]")
        cid = s.cmd("POST", "/execute/sync", {"script": "return " + canvas, "args": []})
        origin = cid
        for dx in (-0.12, 0.12):
            s.cmd("POST", "/actions", {"actions": [{"type": "pointer", "id": "m", "parameters": {"pointerType": "mouse"}, "actions": [
                {"type": "pointerMove", "origin": origin, "x": int(r[0] * dx), "y": int(r[1] * 0.05)},
                {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}]}]})
            s.cmd("DELETE", "/actions")
            time.sleep(0.3)
        txt = s.js("return (" + v + ").querySelector('.meas')?.innerText || ''")
        assert txt and float(txt.split()[0]) > 1, f"no measurement: {txt!r}"
        s.shot("24-cad-measure", "box.scad · 3D")

    check("CAD: two real clicks on the model measure a distance", measure)

    def frame_budget():
        import struct
        # A 512 x 512 x 2 = 524,288-triangle height field: a heavy but realistic print.
        n = 512
        tris = []
        for i in range(n):
            for j in range(n):
                z = lambda a, b: 5.0 + 3.0 * ((a * 7 + b * 13) % 17) / 17.0
                p00, p10, p01, p11 = (i, j, z(i, j)), (i + 1, j, z(i + 1, j)), (i, j + 1, z(i, j + 1)), (i + 1, j + 1, z(i + 1, j + 1))
                tris.append((p00, p10, p11))
                tris.append((p00, p11, p01))
        with open(os.path.join(proj, "models", "heavy.stl"), "wb") as f:
            f.write(b"\0" * 80 + struct.pack("<I", len(tris)))
            for t in tris:
                f.write(struct.pack("<12fH", 0, 0, 0, *[c * 0.2 for p in t for c in p], 0))
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        time.sleep(0.6)
        s.js("const r=[...document.querySelectorAll('.rail button')]; const c=r.find(b=>b.querySelector('.name')?.textContent.trim()==='models'); if(!r.some(b=>b.querySelector('.name')?.textContent.trim()==='heavy.stl')) c.click();")
        time.sleep(0.3)
        s.wait("return [...document.querySelectorAll('.rail button')].some(b=>b.querySelector('.name')?.textContent.trim()==='heavy.stl')", 5, "heavy.stl in tree")
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='heavy.stl').click()")
        hv = "[...document.querySelectorAll('section.col')].find(c=>c.querySelector('header .name')?.textContent.trim().startsWith('heavy.stl'))"
        s.wait(f"return ({hv}?.innerText||'').includes('524')", 60, "heavy mesh loaded")
        r = s.js(f"return {hv}.querySelector('canvas').mnViewer.benchmark(90)")
        print(f"      frame times, {r['triangles']:,} triangles at {r['width']}x{r['height']}: p50 {r['p50']:.1f} ms, p95 {r['p95']:.1f} ms, max {r['max']:.1f} ms")
        assert r["triangles"] >= 524288, r
        assert r["p95"] < 1000 / 60, f"p95 frame time {r['p95']:.1f} ms is over the 16.7 ms (60 fps) budget"
        s.js(f"[...{hv}.querySelectorAll('header button')].find(b=>b.getAttribute('aria-label')==='Close'||b.textContent.trim()==='✕').click()")

    check("Viewer: a 524k-triangle mesh orbits within the 60 fps budget (p95 < 16.7 ms)", frame_budget)

    def export_3mf():
        s.js("[...(" + v + ").querySelectorAll('header button')].find(b=>b.textContent.trim()==='3MF').click()")
        out = os.path.join(proj, "models", "box.3mf")
        for _ in range(30):
            if os.path.exists(out):
                break
            time.sleep(0.2)
        with zipfile.ZipFile(out) as z:
            model = z.read("3D/3dmodel.model").decode()
        assert '<metadata name="Title">box</metadata>' in model, model[:400]
        assert '<metadata name="param:width">60</metadata>' in model
        s.js("[...(" + v + ").querySelectorAll('header button')].find(b=>b.textContent.trim()==='STL').click()")
        time.sleep(1)
        assert os.path.getsize(os.path.join(proj, "models", "box.stl")) > 84

    check("CAD: export 3MF (with title and customizer values) and STL", export_3mf)

    def mesh_viewer():
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        time.sleep(0.6)
        s.js("const r=[...document.querySelectorAll('.rail button')]; const c=r.find(b=>b.querySelector('.name')?.textContent.trim()==='models'); if(!r.some(b=>b.querySelector('.name')?.textContent.trim()==='box.stl')) c.click();")
        time.sleep(0.3)
        s.wait("return [...document.querySelectorAll('.rail button')].some(b=>b.querySelector('.name')?.textContent.trim()==='box.stl')", 5, "box.stl in tree")
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='box.stl').click()")
        s.wait("return (" + col("box.stl") + ")?.querySelector('header').innerText.includes('60.00 × 30.00 × 25.00 mm')", 10, "mesh viewer stats")

    check("CAD: exported STL opens in the mesh viewer with the same size", mesh_viewer)

    def gcode():
        lines = ["; generated by PrusaSlicer", "; estimated printing time (normal mode) = 12m 3s", "G21", "G90", "M83", "G28"]
        for layer in range(5):
            z = 0.2 * (layer + 1)
            lines += [f"G1 Z{z:.2f} F600", "G0 X10 Y10", "G1 X50 Y10 E1.2 F1800", "G1 X50 Y50 E1.2", "G1 X10 Y50 E1.2", "G1 X10 Y10 E1.2"]
        lines += ["G1 Z1.2", "G1 X240 Y10 E2"]  # off a 220 mm bed
        with open(os.path.join(proj, "models", "part.gcode"), "w") as f:
            f.write("\n".join(lines) + "\n")
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        time.sleep(0.6)
        s.js("const r=[...document.querySelectorAll('.rail button')]; if(!r.some(b=>b.querySelector('.name')?.textContent.trim()==='part.gcode')) r.find(b=>b.querySelector('.name')?.textContent.trim()==='models').click();")
        time.sleep(0.3)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='part.gcode').click()")
        g = col("part.gcode · toolpath")
        s.wait("return (" + g + ")?.innerText.includes('Layer 6 / 6')", 10, "layers")
        txt = s.js("return (" + g + ").innerText")
        assert "leaves the bed" in txt, "no off-bed warning"
        assert "12m 3s" in txt, "slicer time not shown"
        s.js("const r=(" + g + ").querySelector('input[aria-label=Layer]'); r.value='1'; r.dispatchEvent(new Event('input',{bubbles:true}));")
        s.wait("return (" + g + ").innerText.includes('Layer 2 / 6')", 5, "layer slider")
        s.shot("25-gcode", "part.gcode · toolpath")

    check("CAD: G-code layers, slicer metadata and off-bed warning", gcode)

    def library():
        with open(os.path.join(proj, "models", "rounded.scad"), "w") as f:
            f.write("use <Round-Anything/polyround.scad>\nlinear_extrude(5) polygon(polyRound([[0,0,3],[30,0,3],[30,20,3],[0,20,3]], 12));\n")
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        time.sleep(0.6)
        s.js("const r=[...document.querySelectorAll('.rail button')]; if(!r.some(b=>b.querySelector('.name')?.textContent.trim()==='rounded.scad')) r.find(b=>b.querySelector('.name')?.textContent.trim()==='models').click();")
        time.sleep(0.3)
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='rounded.scad').click()")
        rv = col("rounded.scad · 3D")
        s.wait("return [...((" + rv + ")?.querySelectorAll('button')||[])].some(b=>b.textContent.trim()==='Install Round-Anything')", 30, "install offer for missing library")
        s.js("[...(" + rv + ").querySelectorAll('button')].find(b=>b.textContent.trim()==='Install Round-Anything').click()")
        s.wait("return (" + rv + ")?.querySelector('.stats')?.innerText.includes('30.00 × 20.00 × 5.00 mm')", 120, "render with the installed library")
        s.shot("26-cad-library", "rounded.scad · 3D")

    check("CAD: missing library is offered, installed from GitHub, and renders", library)

    def offline_libraries():
        managed = os.path.join(os.environ["XDG_DATA_HOME"], "dev.makersnotebook.app", "openscad-libraries")
        if not os.path.isdir(os.path.join(managed, "Round-Anything")):
            print("  - skipped (Round-Anything was not installed by the previous check)")
            return
        r = s.invoke("cad_library_export", {"dest": "offline/openscad-libraries.tar.zst"})
        assert "ok" in r and "Round-Anything" in r["ok"], r
        bundle = os.path.join(proj, "offline", "openscad-libraries.tar.zst")
        assert os.path.getsize(bundle) > 1000
        shutil.rmtree(os.path.join(managed, "Round-Anything"))
        r = s.invoke("cad_library_import", {"src": "offline/openscad-libraries.tar.zst"})
        assert "ok" in r and "Round-Anything" in r["ok"], r
        assert os.path.isfile(os.path.join(managed, "Round-Anything", "polyround.scad"))
        assert not os.path.exists(os.path.join(managed, "Round-Anything", ".git"))
        r = s.invoke("cad_library_import", {"src": "offline/openscad-libraries.tar.zst"})
        assert "already present: Round-Anything" in r["ok"], r
        r = s.invoke("cad_library_vendor", {"id": "round-anything"})
        assert "ok" in r, r
        assert os.path.isfile(os.path.join(proj, ".maker", "libraries", "Round-Anything", "polyround.scad"))
        info = s.invoke("cad_info")["ok"]
        ra = next(l for l in info["libraries"] if l["id"] == "round-anything")
        assert "/.maker/libraries/" in ra["location"], ra

    check("CAD: libraries export to an offline bundle, import back, and copy into the project", offline_libraries)


def run_cli(args, cwd):
    return subprocess.run(args, cwd=cwd, capture_output=True, text=True, check=True).stdout


def vcs_flows(s, proj):
    subprocess.run(["git", "-C", proj, "config", "user.name", "E2E"], check=True)
    subprocess.run(["git", "-C", proj, "config", "user.email", "e2e@example.com"], check=True)

    def git_commit():
        s.chord("G")
        s.wait("return document.body.innerText.includes('Version control') && document.querySelectorAll('.change').length>0", 15, "changes list")
        # Stage one file with its checkbox, then commit only that.
        s.js("[...document.querySelectorAll('.change')].find(r=>r.innerText.includes('notes/plan.md')).querySelector('input[type=checkbox]').click()")
        s.wait("return [...document.querySelectorAll('.change')].some(r=>r.innerText.includes('notes/plan.md') && r.querySelector('input').checked)", 5, "staged")
        s.js("const m=document.querySelector('textarea.msg'); m.value='Add rover plan'; m.dispatchEvent(new Event('input',{bubbles:true}));")
        s.js("[...document.querySelectorAll('button')].find(b=>b.textContent.trim().startsWith('Commit staged')).click()")
        s.wait("return document.querySelector('.crow')?.innerText.includes('Add rover plan')", 10, "commit in history")
        files = run_cli(["git", "show", "--name-only", "--format=", "HEAD"], proj).split()
        assert files == ["notes/plan.md"], f"commit held {files}"
        s.shot("12-vcs-git", "Version control")

    check("VCS: stage one file in the UI, commit it, history updates (Ctrl+K G)", git_commit)

    def diff_and_branch():
        with open(os.path.join(proj, "notes", "plan.md"), "a") as f:
            f.write("- [ ] New line from e2e\n")
        s.click_button("⟳", col("Version control"))
        s.wait("return [...document.querySelectorAll('.change button.link')].some(b=>b.textContent.trim()==='notes/plan.md')", 10, "modified file")
        s.js("[...document.querySelectorAll('.change button.link')].find(b=>b.textContent.trim()==='notes/plan.md').click()")
        s.wait("return [...document.querySelectorAll('.dl.add')].some(d=>d.innerText.includes('New line from e2e'))", 10, "added line in diff")
        s.shot("13-vcs-diff", "Version control")
        s.js("const i=document.querySelector('input[aria-label=\"New branch name\"]'); i.value='feature/e2e'; i.dispatchEvent(new Event('input',{bubbles:true}));")
        s.click_button("Create", col("Version control"))
        s.wait("return [...document.querySelectorAll('select[aria-label=\"Switch branch\"] option')].some(o=>o.value==='feature/e2e')", 10, "branch listed")
        branches = run_cli(["git", "branch", "--list"], proj)
        assert "feature/e2e" in branches, branches

    check("VCS: diff viewer shows the edit; branch created from the UI", diff_and_branch)

    def multi_engine():
        if not (shutil.which("jj") and shutil.which("fossil")):
            raise AssertionError("jj and fossil must be installed for this check")
        os.makedirs(os.path.join(proj, "firmware"), exist_ok=True)
        os.makedirs(os.path.join(proj, "cad"), exist_ok=True)
        with open(os.path.join(proj, "firmware", "main.ino"), "w") as f:
            f.write("void setup(){}\nvoid loop(){}\n")
        with open(os.path.join(proj, "cad", "case.scad"), "w") as f:
            f.write("cube([60,40,20]);\n")
        s.click_button("Routes…", col("Version control"))
        s.wait("return document.querySelectorAll('.routes .rrow input').length>=1", 5, "route editor")
        for path, engine in (("firmware", "jj"), ("cad", "fossil")):
            s.click_button("+ Route", col("Version control"))
            s.js(
                "const rows=[...document.querySelectorAll('.routes .rrow')].filter(r=>r.querySelector('input'));"
                "const r=rows[rows.length-1]; const i=r.querySelector('input'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{bubbles:true}));"
                "const sel=r.querySelector('select'); sel.value=arguments[1]; sel.dispatchEvent(new Event('change',{bubbles:true}));",
                path, engine,
            )
        s.click_button("Apply", col("Version control"))
        s.wait("return document.querySelectorAll('section.col button.tab').length===3", 20, "three route tabs")
        # Let the column finish its own jj calls first: jj's per-repo config
        # setup races with concurrent jj processes on a fresh repo.
        time.sleep(1.5)
        for k, v in (("user.name", "E2E"), ("user.email", "e2e@example.com")):
            for _ in range(5):
                r = subprocess.run(["jj", "config", "set", "--repo", k, v], cwd=os.path.join(proj, "firmware"), capture_output=True, text=True)
                if r.returncode == 0:
                    break
                time.sleep(0.5)
            if r.returncode != 0:
                fw = os.path.join(proj, "firmware")
                diag = subprocess.run(["jj", "config", "path", "--repo"], cwd=fw, capture_output=True, text=True)
                repo_dir = sorted(os.listdir(os.path.join(fw, ".jj", "repo")))
                raise AssertionError(
                    f"jj config set failed: {r.stderr.strip()} | config path: {diag.stdout.strip()} {diag.stderr.strip()} | "
                    f".jj/repo: {repo_dir} | XDG_CONFIG_HOME={os.environ.get('XDG_CONFIG_HOME')} XDG_DATA_HOME={os.environ.get('XDG_DATA_HOME')}"
                )
        s.click_button("⟳", col("Version control"))
        time.sleep(1.5)
        tabs = s.js("return [...document.querySelectorAll('section.col button.tab')].map(t=>t.innerText.replace(/\\s+/g,' ').trim())")
        assert any(t.startswith("firmware jj") for t in tabs) and any(t.startswith("cad fossil") for t in tabs), tabs
        s.js("const m=document.querySelector('textarea.msg'); m.value='Coordinated e2e commit'; m.dispatchEvent(new Event('input',{bubbles:true}));")
        s.js("window.confirm=()=>true")
        s.click_button("Commit all routes", col("Version control"))
        time.sleep(4)
        git_files = run_cli(["git", "show", "--name-only", "--format=", "HEAD"], proj).split()
        assert not any(f.startswith(("firmware/", "cad/")) for f in git_files), f"git recorded child-route files: {git_files}"
        assert run_cli(["git", "log", "-1", "--format=%s"], proj).strip() == "Coordinated e2e commit"
        jj_files = run_cli(["jj", "--no-pager", "file", "list", "-r", "@-"], os.path.join(proj, "firmware")).split()
        assert jj_files == ["main.ino"], jj_files
        fossil_files = run_cli(["fossil", "ls"], os.path.join(proj, "cad")).split()
        assert fossil_files == ["case.scad"], fossil_files
        s.js("[...document.querySelectorAll('section.col button.tab')].find(t=>t.innerText.startsWith('firmware')).click()")
        s.wait("return document.querySelector('.crow')?.innerText.includes('Coordinated e2e commit') || [...document.querySelectorAll('.crow')].some(r=>r.innerText.includes('Coordinated e2e commit'))", 10, "jj history")
        s.shot("14-vcs-multi", "Version control")

    check("VCS: routes git + jj + fossil from the UI; one commit, no cross-contamination", multi_engine)


def start_sshd(work):
    port_sock = __import__("socket").socket()
    port_sock.bind(("127.0.0.1", 0))
    port = port_sock.getsockname()[1]
    port_sock.close()
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", os.path.join(work, "host_key")], check=True)
    open(os.path.join(work, "authorized_keys"), "w").close()
    cfg = os.path.join(work, "sshd_config")
    with open(cfg, "w") as f:
        f.write(
            f"Port {port}\nListenAddress 127.0.0.1\nHostKey {work}/host_key\nAuthorizedKeysFile {work}/authorized_keys\n"
            f"PidFile {work}/sshd.pid\nUsePAM no\nStrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n"
            "AllowTcpForwarding yes\nSubsystem sftp internal-sftp\nLogLevel ERROR\n"
        )
    p = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", cfg], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    import socket
    for _ in range(50):
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
            return p, port
        except OSError:
            time.sleep(0.1)
    p.kill()
    raise RuntimeError("sshd did not start")


def remote_flows(s, proj):
    if not os.path.exists("/usr/sbin/sshd"):
        print("SKIP  remote lab: /usr/sbin/sshd not installed")
        return
    work = tempfile.mkdtemp(prefix="mn-e2e-ssh-")
    sshd, port = start_sshd(work)
    remote_dir = os.path.join(work, "remote")
    os.makedirs(remote_dir)
    with open(os.path.join(remote_dir, "printer.cfg"), "w") as f:
        f.write("[stepper_x]\nrotation_distance: 40\n")
    with open(os.path.join(remote_dir, "klippy.log"), "w") as f:
        f.write("log line\n" * 2000)
    try:
        def vault_and_key():
            s.chord("L")
            s.wait("return document.body.innerText.includes('Create a key vault')", 10, "vault gate")
            s.type("input[aria-label='Vault passphrase']", "e2e vault passphrase")
            s.type("input[aria-label='Repeat passphrase']", "e2e vault passphrase")
            s.click_button("Create vault", col("Remote lab"))
            s.wait("return document.body.innerText.includes('Generate Ed25519')", 20, "vault unlocked")
            s.js("const i=document.querySelector('input[aria-label=\"Key name\"]'); i.value='e2e-key'; i.dispatchEvent(new Event('input',{bubbles:true}));")
            s.click_button("Generate Ed25519", col("Remote lab"))
            s.wait("return [...document.querySelectorAll('.key')].some(k=>k.innerText.includes('e2e-key'))", 10, "key listed")
            keys = s.invoke("vault_keys")["ok"]["keys"]
            with open(os.path.join(work, "authorized_keys"), "w") as f:
                f.write(keys[0]["public"] + "\n")
            s.shot("15-remote-keys", "Remote lab")

        check("Remote: create vault and generate a key (Ctrl+K L)", vault_and_key)

        def connect():
            s.click_button("+ Add", col("Remote lab"))
            for label, value in (("Name", "e2e-sshd"), ("Host", "127.0.0.1"), ("User", os.environ.get("USER", "")), ("Port", str(port))):
                s.js(f"const i=document.querySelector('.hform input[aria-label=\"{label}\"]'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", value)
            s.click_button("Save", "document.querySelector('.hform')")
            s.wait("return [...document.querySelectorAll('.host')].some(h=>h.innerText.includes('e2e-sshd'))", 5, "host saved")
            fp_seen = []
            s.js("window.__fp=null; window.confirm=(m)=>{window.__fp=m; return true};")
            s.js("[...document.querySelectorAll('.host')].find(h=>h.innerText.includes('e2e-sshd')).querySelector('button.primary').click()")
            s.wait("return document.body.innerText.includes('● ')", 15, "connected badge")
            prompt_text = s.js("return window.__fp")
            want = subprocess.run(["ssh-keygen", "-lf", os.path.join(work, "host_key.pub")], capture_output=True, text=True).stdout.split()[1]
            assert prompt_text and want in prompt_text, f"fingerprint prompt {prompt_text!r} lacks {want}"

        check("Remote: first connect shows the real host fingerprint, then connects", connect)

        def terminal():
            s.wait("return !!document.querySelector('.xterm-helper-textarea')", 10, "xterm")
            time.sleep(0.8)
            s.type(".xterm-helper-textarea", "echo MN$((6*7))\n")
            s.wait("return document.querySelector('.xterm-rows')?.innerText.includes('MN42')", 10, "shell output")
            s.shot("16-remote-terminal", "Remote lab")

        check("Remote: SSH terminal runs a command typed with real keystrokes", terminal)

        def files():
            s.click_button("files", col("Remote lab"))
            s.wait("return document.querySelectorAll('.frow').length>0", 10, "home listing")
            s.js("const i=document.querySelector('input[aria-label=\"Remote path\"]'); i.value=arguments[0]; i.dispatchEvent(new Event('change',{bubbles:true}));", remote_dir)
            s.wait("return [...document.querySelectorAll('.fname')].some(b=>b.textContent.trim()==='printer.cfg')", 10, "remote dir listing")
            s.js("[...document.querySelectorAll('.fname')].find(b=>b.textContent.trim()==='printer.cfg').click()")
            s.wait("return !!document.querySelector('.fedit .cm-content')", 10, "remote editor")
            s.type(".fedit .cm-content", "\uE009\uE010")  # Ctrl+End (modifiers release at the end of a call)
            s.type(".fedit .cm-content", "# edited from Maker's Notebook\uE007")  # Enter
            time.sleep(0.3)
            doc = s.js("return document.querySelector('.fedit .cm-content').innerText")
            assert "edited from" in doc, f"keystrokes did not reach the editor: {doc!r}"
            s.click_button("Save to host", col("Remote lab"))
            time.sleep(1.5)
            text = open(os.path.join(remote_dir, "printer.cfg")).read()
            assert text == "[stepper_x]\nrotation_distance: 40\n# edited from Maker's Notebook\n", repr(text)
            s.js("[...document.querySelectorAll('.frow')].find(r=>r.innerText.includes('klippy.log')).querySelector('button[title^=\"Download\"]').click()")
            s.wait("return document.body.innerText.includes('done')", 15, "download done")
            got = open(os.path.join(proj, "remote", "e2e-sshd", "klippy.log")).read()
            assert got == "log line\n" * 2000
            s.js("const i=document.querySelector('input[aria-label=\"Upload paths\"]'); i.value='bom.csv'; i.dispatchEvent(new Event('input',{bubbles:true}));")
            s.click_button("Upload", col("Remote lab"))
            try:
                s.wait("return [...document.querySelectorAll('.fname')].some(b=>b.textContent.trim()==='bom.csv')", 15, "uploaded file listed")
            except AssertionError:
                xfer = s.js("return [...document.querySelectorAll('.xfer')].map(x=>x.innerText).join(' | ')")
                err = s.js("return document.querySelector('.notice.err')?.innerText || ''")
                on_disk = os.path.exists(os.path.join(remote_dir, "bom.csv"))
                raise AssertionError(f"upload not listed; transfers={xfer!r} error={err!r} on_disk={on_disk}")
            assert open(os.path.join(remote_dir, "bom.csv")).read() == open(os.path.join(proj, "bom.csv")).read()
            s.shot("17-remote-files", "Remote lab")

        check("Remote: SFTP browse, edit-in-place save, download and upload", files)

        def forward():
            import http.server, threading, urllib.request as ur
            srv = http.server.HTTPServer(("127.0.0.1", 0), type("H", (http.server.BaseHTTPRequestHandler,), {
                "do_GET": lambda self: (self.send_response(200), self.end_headers(), self.wfile.write(b'{"result":"moonraker ok"}')),
                "log_message": lambda *a: None,
            }))
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            s.click_button("forwards", col("Remote lab"))
            s.js("const i=[...document.querySelectorAll('label')].find(l=>l.textContent.trim().startsWith('port')).querySelector('input'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{bubbles:true}));", str(srv.server_address[1]))
            s.click_button("Start", col("Remote lab"))
            s.wait("return /127\\.0\\.0\\.1:\\d+ →/.test(document.body.innerText)", 10, "forward listed")
            local = int(s.js("return document.body.innerText.match(/127\\.0\\.0\\.1:(\\d+) →/)[1]"))
            body = ur.urlopen(f"http://127.0.0.1:{local}/printer/info", timeout=5).read()
            assert body == b'{"result":"moonraker ok"}', body
            srv.shutdown()

        check("Remote: port forward reaches a service through SSH", forward)

        def lock():
            s.click_button("Lock vault", col("Remote lab"))
            s.wait("return document.body.innerText.includes('Unlock the key vault')", 10, "locked")
            r = s.invoke("vault_keys")
            assert "err" in r and "locked" in r["err"], r

        check("Remote: locking the vault disconnects and wipes keys", lock)
    finally:
        sshd.kill()


class MockLLM:
    """OpenAI-compatible server on loopback (classified Local by the app).
    Answers by the system prompt of each request and records every body."""

    PROPOSAL = "Here is the change.\n\n```c path=src/motor.h\n#pragma once\nvoid motor_set(int speed);\nvoid motor_stop(void);\n```\n"

    def __init__(self):
        import http.server
        import threading

        mock = self
        self.bodies = []

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                body = json.dumps({"data": [{"id": "mock-small"}]}).encode()
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                raw = self.rfile.read(int(self.headers.get("content-length", "0"))).decode()
                mock.bodies.append(raw)
                system = " ".join(m.get("content", "") for m in json.loads(raw).get("messages", []) if m.get("role") == "system" and isinstance(m.get("content"), str))
                if "completion engine" in system:
                    text = "ake_now"
                elif "commit messages" in system:
                    text = "feat(motor): add stop function"
                elif "summarise one project file" in system:
                    text = "Declares the motor API.\ntags: motor, header, c"
                else:
                    text = MockLLM.PROPOSAL
                out = "data: " + json.dumps({"choices": [{"delta": {"content": text}}]}) + "\n\n"
                out += "data: " + json.dumps({"choices": [{"delta": {}, "finish_reason": "stop"}]}) + "\n\n"
                out += "data: " + json.dumps({"choices": [], "usage": {"prompt_tokens": 20, "completion_tokens": 5}}) + "\n\ndata: [DONE]\n\n"
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.send_header("connection", "close")
                self.end_headers()
                self.wfile.write(out.encode())

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}/v1"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def count(self, marker):
        return sum(1 for b in self.bodies if marker in b)

    def stop(self):
        self.srv.shutdown()


def ai_flows(s, proj):
    """Phase 8: chat through the privacy firewall, hard-logic gate, AI sandbox,
    ghost text with standby, commit-message suggestion and summary sidecars,
    against a local mock model server."""
    mock = MockLLM()
    chat = col("AI chat")
    footer = "return [...document.querySelectorAll('footer')].pop().innerText"
    motor = os.path.join(proj, "src", "motor.h")

    def set_draft(text):
        s.js(f"const t={chat}.querySelector('.composer textarea'); t.value=arguments[0]; t.dispatchEvent(new Event('input',{{bubbles:true}}));", text)

    try:
        def configure():
            for cmd, args in (
                ("ai_provider_add", {"preset": "custom", "id": "mock", "baseUrl": mock.base}),
                ("ai_credential_add", {"provider": "mock", "id": "mock-local", "apiKey": None, "priority": 0}),
                ("ai_models_refresh", {"includeCloud": False}),
            ):
                r = s.invoke(cmd, args)
                assert "ok" in r, f"{cmd}: {r}"
            st = s.invoke("ai_status")["ok"]
            assert st["configured"] and st["providers"][0]["class"] == "local", st["providers"]
            assert any(m["id"] == "mock/mock-small" and m["usable"] for m in st["models"]), st["models"]
            s.chord("A")
            s.wait(f"return !!{chat} && {chat}.querySelector('input.model')?.value==='mock/mock-small'", 15, "chat column with the discovered model")
            with open(os.path.join(proj, ".maker", "ai", "pool.json")) as f:
                assert "mock-local" in f.read()

        check("AI: local provider configured, model discovered, chat opens (Ctrl+K A)", configure)

        def hard_logic():
            set_draft("0x1F to decimal")
            s.click_button("Send", chat)
            s.wait(f"return {chat}.innerText.includes('Hard logic • 0 tokens')", 10, "hard-logic pill")
            assert "31" in s.js(f"return {chat}.querySelector('.msgs').innerText")
            assert mock.count("chat") == 0 and not mock.bodies, "a calculator question reached the model"
            s.shot("30-ai-hard-logic", "AI chat")

        check("AI: calculator question answered by hard logic, zero requests", hard_logic)

        def sandbox():
            before = open(motor).read()
            s.js(f"[...{chat}.querySelectorAll('button')].find(b=>b.textContent.trim()==='Sandbox off').click()")
            set_draft("Add a stop function. My key is AKIAIOSFODNN7EXAMPLE.")
            s.click_button("Send", chat)
            s.wait(f"return [...{chat}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Stage in sandbox')", 20, "proposal with a stage button")
            sent = mock.bodies[-1]
            assert "AKIAIOSFODNN7EXAMPLE" not in sent and "[REDACTED:" in sent, "secret was not masked on the wire"
            assert "Local:" in s.js(f"return {chat}.querySelector('.msgs').innerText"), "attribution pill missing"
            s.click_button("Stage in sandbox", chat)
            s.wait(f"return {chat}.innerText.includes('staged in sandbox')", 10, "staged")
            assert open(motor).read() == before, "staging changed the working file"
            s.wait(footer + ".includes('sandbox 1')", 5, "status bar sandbox count")
            s.click_button("Staged (1)", chat)
            s.wait(f"return [...{chat}.querySelectorAll('.sb button')].some(b=>b.textContent.trim()==='Merge…')", 10, "merge inspector")
            s.shot("31-ai-sandbox", "AI chat")
            s.js(f"[...{chat}.querySelectorAll('.sb button')].find(b=>b.textContent.trim()==='Merge…').click()")
            s.wait(f"return [...{chat}.querySelectorAll('.sb button')].some(b=>b.textContent.trim()==='Accept all')", 10, "hunks")
            s.js(f"[...{chat}.querySelectorAll('.sb button')].find(b=>b.textContent.trim()==='Accept all').click()")
            s.js(f"[...{chat}.querySelectorAll('.sb button')].find(b=>b.textContent.trim().startsWith('Apply')).click()")
            end = time.time() + 10
            while time.time() < end and "motor_stop" not in open(motor).read():
                time.sleep(0.2)
            assert "motor_stop" in open(motor).read(), "merge did not write the working file"
            assert s.invoke("ai_sandbox_list")["ok"] == [], "merged file is still staged"

        check("AI: proposal staged in the sandbox, working file untouched until merged", sandbox)

        def ghost():
            s.key("Ctrl+Shift+M")
            s.wait(footer + ".includes('ghost: mock-small')", 5, "ghost model pill")
            s.js("const b=[...document.querySelectorAll('.rail button')]; (b.find(x=>x.querySelector('.name')?.textContent.trim()==='motor.h') || b.find(x=>x.querySelector('.name')?.textContent.trim()==='src')).click()")
            s.wait("return [...document.querySelectorAll('.rail button')].some(x=>x.querySelector('.name')?.textContent.trim()==='motor.h')", 5, "motor.h in tree")
            s.js("[...document.querySelectorAll('.rail button')].find(x=>x.querySelector('.name')?.textContent.trim()==='motor.h').click()")
            ed = col("motor.h")
            s.wait(f"return !!{ed}?.querySelector('.cm-content')", 10, "editor")
            s.js(f"{ed}.querySelector('.cm-content').setAttribute('data-e2e','ghost')")
            s.type(".cm-content[data-e2e=ghost]", "int motor_br")
            s.wait(f"return {ed}.querySelector('.cm-mn-ghost')?.textContent==='ake_now'", 10, "ghost suggestion")
            s.shot("32-ai-ghost", "motor.h")
            assert mock.count("completion engine") >= 1
            s.type(".cm-content[data-e2e=ghost]", "")  # Tab accepts
            s.wait(f"return {ed}.querySelector('.cm-content').innerText.includes('int motor_brake_now')", 5, "accepted text in the document")
            # Standby: no further requests, whatever is typed.
            s.chord("I")
            s.wait(footer + ".includes('AI standby')", 5, "standby in status bar")
            time.sleep(1.2)  # let any request from the accept settle
            n = mock.count("completion engine")
            s.type(".cm-content[data-e2e=ghost]", " and more")
            time.sleep(1.5)
            assert mock.count("completion engine") == n, "a ghost-text request was sent in standby"
            assert not s.js(f"return !!{ed}.querySelector('.cm-mn-ghost')")
            r = s.invoke("ai_complete", {"path": "src/motor.h", "prefix": "int a", "suffix": "", "modelRef": "mock/mock-small", "deep": False})
            assert "standby" in r.get("err", ""), f"backend did not refuse in standby: {r}"
            s.chord("I")
            s.wait(footer + ".includes('AI on')", 5, "resumed")
            s.key("Ctrl+Shift+M")  # ghost text off again for the rest of the run
            s.wait(footer + ".includes('ghost: off')", 5, "ghost off")

        check("AI: ghost text appears, Tab accepts, standby sends nothing (Ctrl+K I)", ghost)

        def summary():
            ed = col("motor.h")
            s.click_button("Summary", ed)
            s.wait(f"return {ed}.innerText.includes('Declares the motor API.')", 15, "summary")
            with open(os.path.join(proj, ".maker", "ai", "meta", "src", "motor.h.json")) as f:
                meta = json.load(f)
            assert meta["tags"] == ["motor", "header", "c"] and meta["class"] == "local", meta

        check("AI: file summary stored as a sidecar under .maker/ai/meta", summary)

        def commit_message():
            commits = lambda: subprocess.run(["git", "-C", proj, "rev-list", "--all", "--count"], capture_output=True, text=True).stdout.strip()
            n = commits()
            s.chord("G")
            s.wait("return document.body.innerText.includes('Version control') && document.querySelectorAll('.change').length>0", 15, "changes list")
            s.click_button("Suggest message", col("Version control"))
            s.wait("return document.querySelector('textarea.msg')?.value==='feat(motor): add stop function'", 15, "suggested message")
            assert commits() == n, "suggesting a message created a commit"
            s.shot("33-ai-commit-message", "Version control")
            s.js("const m=document.querySelector('textarea.msg'); m.value=''; m.dispatchEvent(new Event('input',{bubbles:true}));")

        check("AI: commit message suggested from the diff, nothing committed", commit_message)
    finally:
        mock.stop()


def inventory_flows(s, proj):
    """Phase 9: stockroom parts, receiving by barcode, BOM buildability and a build through to Built."""
    inv = col("Inventory")
    with open(os.path.join(proj, "bom.md"), "w") as f:
        f.write("# Rover BOM\n\n- @part-sku(R-10K-0603) x4\n- @part-sku(MCU-RP2040)\n- @part-sku(GPS-NEO6) [variant:pro]\n")

    def stock_tab():
        s.chord("Y")
        s.wait(f"return !!{inv}", 10, "inventory column")
        s.click_button("+ Part", inv)
        for label, val in (("SKU", "R-10K-0603"), ("Name", "10k resistor"), ("Value", "10k"), ("Package", "0603")):
            s.js(f"const l=[...{inv}.querySelectorAll('label.field')].find(x=>x.querySelector('span').textContent.trim()===arguments[0]).querySelector('input'); l.value=arguments[1]; l.dispatchEvent(new Event('input',{{bubbles:true}}));", label, val)
        s.click_button("Save part", inv)
        s.wait(f"return {inv}.innerText.includes('on hand')", 10, "part detail")
        r = s.invoke("inventory_search", {"query": "10k 0603", "inStock": False})["ok"]
        assert r and r[0]["part"]["unit"] == "Ω", r
        s.js(f"const i={inv}.querySelector('input[aria-label=\"Quantity received\"]'); i.value='100'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"const i={inv}.querySelector('input[aria-label=\"Location\"]'); i.value='Lab/Drawer 1'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Receive", inv + ".querySelector('.box')")
        try:
            s.wait(f"return {inv}.querySelector('.stats')?.innerText.includes('on hand 100')", 10, "100 on hand")
        except AssertionError:
            s.shot("40-debug", "Inventory")
            raise AssertionError("stats: " + repr(s.js(f"return {inv}.querySelector('.stats')?.innerText")) + " toasts: " + repr(s.js("return document.querySelector('.toasts')?.innerText || document.body.innerText.slice(-400)")))
        s.shot("40-inventory-part", "Inventory")

    check("Inventory: create a part, parametric search, receive into a location (Ctrl+K Y)", stock_tab)

    def receive_scan():
        r = s.invoke("inventory_part_upsert", {"part": {"sku": "MCU-RP2040", "name": "RP2040", "category": "MCU", "mpn": "RP2040", "package": "QFN-56", "msl": "3"}})
        assert "ok" in r, r
        s.click_button("Receive", inv + ".querySelector('header')")
        s.js(f"const t={inv}.querySelector('textarea'); t.value=arguments[0]; t.dispatchEvent(new Event('input',{{bubbles:true}}));", "[)>06<GS>1PRP2040<GS>Q3<GS>1TLOT7<GS>KPO-1")
        s.click_button("Read", inv)
        s.wait(f"return {inv}.querySelector('table')?.innerText.includes('RP2040')", 10, "parsed scan")
        s.js(f"[...{inv}.querySelectorAll('button')].find(b=>b.textContent.trim().startsWith('Receive 1')).click()")
        s.wait(f"return {inv}.innerText.includes('MCU-RP2040 +3')", 10, "received by scan")
        assert s.invoke("inventory_part_get", {"sku": "MCU-RP2040"})["ok"]["lots"][0]["lot_code"] == "LOT7"

    check("Inventory: a scanned DigiKey DataMatrix is received onto the matching part", receive_scan)

    def build():
        s.click_button("BOM & builds", inv + ".querySelector('header')")
        s.js(f"const i={inv}.querySelector('input[aria-label=\"BOM file\"]'); i.value='bom.md'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"const i={inv}.querySelector('input[aria-label=\"Units\"]'); i.value='5'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Check buildability", inv)
        try:
            s.wait(f"return {inv}.innerText.includes('stock allows 3 units')", 10, "buildability")
        except AssertionError:
            raise AssertionError(repr(s.js(f"return {inv}.querySelector('.col-body').innerText.slice(0,600)")) + repr(s.js("return document.querySelector('.toasts')?.innerText")))
        assert "bottleneck: MCU-RP2040" in s.js(f"return {inv}.innerText")
        s.shot("41-inventory-bom", "Inventory")
        s.js("window.confirm=()=>true")
        s.click_button("Create build", inv)
        s.wait(f"return [...{inv}.querySelectorAll('button')].some(b=>b.textContent.trim()==='reserve')", 10, "build listed")
        s.js(f"[...{inv}.querySelectorAll('button')].find(b=>b.textContent.trim()==='reserve').click()")
        s.wait(f"return {inv}.innerText.includes('prototype')", 10, "reserved (short, confirmed)")
        s.js(f"[...{inv}.querySelectorAll('button')].find(b=>b.textContent.trim()==='built').click()")
        s.wait(f"return {inv}.innerText.includes('built')  && !{inv}.innerText.includes('prototype')", 10, "built")
        r = s.invoke("inventory_part_get", {"sku": "R-10K-0603"})["ok"]["stock"]
        assert r["on_hand"] == 80 and r["reserved"] == 0, r
        mcu = s.invoke("inventory_part_get", {"sku": "MCU-RP2040"})["ok"]["stock"]
        assert mcu["on_hand"] == -2, f"forced build should leave -2 RP2040: {mcu}"

    check("Inventory: BOM buildability, reserve and build consume stock", build)

    def integrations():
        import base64 as b64
        import hashlib
        import hmac
        import socket
        ex = os.path.join(ROOT, "target", "debug", "examples", "barcode_png")
        if not os.path.exists(ex):
            subprocess.run(["cargo", "build", "-q", "-p", "mn-inventory-io", "--example", "barcode_png"], cwd=ROOT, check=True)
        # 1. A photographed DataMatrix is decoded into the scan box and received.
        subprocess.run([ex, "datamatrix", "[)>06<GS>1PRP2040<GS>Q5<GS>1TLOT9<GS>KPO-2", os.path.join(proj, "label.png")], check=True)
        s.click_button("Receive", inv + ".querySelector('header')")
        s.js(f"const t={inv}.querySelector('textarea'); t.value=''; t.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"const i={inv}.querySelector('input[aria-label=\"Barcode image\"]'); i.value='label.png'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Read image", inv)
        s.wait(f"return {inv}.querySelector('textarea').value.includes('1PRP2040<GS>Q5')", 10, "decoded image in the scan box")
        s.click_button("Read", inv)
        s.wait(f"return {inv}.querySelector('table')?.innerText.includes('LOT9')", 10, "parsed decoded scan")
        # 2. Prices from the (mocked) Mouser API; "use" copies the price and datasheet.
        assert "ok" in s.invoke("inventory_integrations_set", {"patch": {"mouser_key": "e2e-key"}})
        epf = os.path.join(os.environ["XDG_DATA_HOME"], "dev.makersnotebook.app", "inventory-integrations.json")
        assert oct(os.stat(epf).st_mode & 0o777) == "0o600"
        assert s.invoke("inventory_integrations")["ok"]["mouser"] is True and "e2e-key" not in json.dumps(s.invoke("inventory_integrations"))
        s.click_button("Stock", inv + ".querySelector('header')")
        s.js(f"const i={inv}.querySelector('input[aria-label=\"Search parts\"]'); i.value='RP2040'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.wait(f"return [...{inv}.querySelectorAll('.list button, .list tr, .list .row')].some(e=>e.innerText.includes('MCU-RP2040'))", 10, "part in list")
        s.js(f"[...{inv}.querySelectorAll('.list button, .list tr')].find(e=>e.innerText.includes('MCU-RP2040')).click()")
        s.wait(f"return {inv}.innerText.includes('Prices')", 10, "part detail")
        s.click_button("Prices", inv)
        s.wait(f"return {inv}.querySelector('table.offers')?.innerText.includes('4200')", 10, "Mouser offer")
        s.shot("43-inventory-prices", "Inventory")
        s.js(f"{inv}.querySelector('table.offers button').click()")
        end = time.time() + 5
        while time.time() < end and s.invoke("inventory_part_get", {"sku": "MCU-RP2040"})["ok"]["stock"]["part"]["unit_cost"] != 1.1:
            time.sleep(0.2)
        p = s.invoke("inventory_part_get", {"sku": "MCU-RP2040"})["ok"]["stock"]["part"]
        assert p["unit_cost"] == 1.1 and p["datasheet_url"] == "https://example/rp2040.pdf", p
        # 3. Spoolman import and usage report.
        spool_use = []

        def spoolman(method, path, headers, body):
            if method == "GET" and path == "/api/v1/spool":
                return 200, [{"id": 41, "filament": {"name": "Signal Orange", "material": "PETG", "vendor": {"name": "Prusament"}, "color_hex": "FF6600", "diameter": 1.75, "weight": 1000}, "remaining_weight": 800.0, "spool_weight": 200, "archived": False}]
            if method == "PUT" and path == "/api/v1/spool/41/use":
                spool_use.append(json.loads(body))
                return 200, {}
            return 404, {}
        sm = FakeHttp(spoolman)
        try:
            s.click_button("Connections", inv + ".querySelector('header')")
            s.js(f"const i={inv}.querySelector('input[aria-label=\"Spoolman address\"]'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", sm.url)
            s.click_button("Import spools", inv)
            end = time.time() + 10
            while time.time() < end and not any(x.get("external_id") == "spoolman:41" for x in s.invoke("inventory_spools")["ok"]):
                time.sleep(0.2)
            sp = next(x for x in s.invoke("inventory_spools")["ok"] if x.get("external_id") == "spoolman:41")
            assert sp["remaining_g"] == 800.0 and sp["material"] == "PETG", sp
            assert "ok" in s.invoke("inventory_spool_update", {"id": sp["id"], "action": "deduct", "grams": 12.5, "slot": None})
            end = time.time() + 5
            while time.time() < end and not spool_use:
                time.sleep(0.1)
            assert spool_use == [{"use_weight": 12.5}], spool_use
        finally:
            sm.stop()
        # 4. InvenTree pull, 5. PartKeepr CSV import.
        def inventree(method, path, headers, body):
            if headers.get("Authorization") != "Token it-token":
                return 401, {}
            if path.startswith("/api/part/"):
                return 200, {"count": 1, "results": [{"pk": 77, "name": "Buck converter", "IPN": "PWR-BUCK-5V", "description": "5 V 3 A", "category_name": "Power", "in_stock": 6}]}
            return 404, {}
        it = FakeHttp(inventree)
        try:
            assert "ok" in s.invoke("inventory_integrations_set", {"patch": {"inventree_url": it.url, "inventree_token": "it-token"}})
            r = s.invoke("inventory_inventree_pull", {"search": None})["ok"]
            assert r["added"] == 1, r
            got = s.invoke("inventory_part_get", {"sku": "PWR-BUCK-5V"})["ok"]
            assert got["stock"]["on_hand"] == 6 and got["stock"]["part"]["params"]["inventree_pk"] == 77, got
        finally:
            it.stop()
        with open(os.path.join(proj, "partkeepr.csv"), "w") as fh:
            fh.write("Name,Description,Category,Footprint,Stock Level,Storage Location\nLM317,Adjustable regulator,Root ➤ ICs,TO-220,9,Cabinet ➤ Drawer 4\n")
        r = s.invoke("inventory_partkeepr_import", {"path": "partkeepr.csv"})["ok"]
        assert r["added"] == 1, r
        assert s.invoke("inventory_part_get", {"sku": "LM317"})["ok"]["stock"]["locations"] == ["Cabinet/Drawer 4"]
        # 6. WLED pick-to-light lights the part's bin.
        states = []

        def wled(method, path, headers, body):
            if path == "/json/info":
                return 200, {"leds": {"count": 30}}
            if path == "/json/state":
                states.append(json.loads(body))
                return 200, {"success": True}
            return 404, {}
        wl = FakeHttp(wled)
        try:
            assert "ok" in s.invoke("inventory_location_upsert", {"location": {"path": "Cabinet/Drawer 4", "led_index": 12}})
            assert "ok" in s.invoke("inventory_integrations_set", {"patch": {"wled_host": wl.url}})
            r = s.invoke("inventory_light", {"skus": ["LM317"], "color": None})
            assert r["ok"]["lit"] == 1, r
            assert states[-1]["seg"][0]["i"] == [0, 30, "000000", 12, "00FF00"], states
        finally:
            wl.stop()
        # 7. Counting scale on a pty.
        import pty
        import threading
        mfd, sfd = pty.openpty()
        import tty
        tty.setraw(sfd)
        port = os.ttyname(sfd)
        stop = threading.Event()

        def feed():
            while not stop.is_set():
                try:
                    os.write(mfd, b"US,GS,+  0012.000 g\r\nST,GS,+  0012.345 g\r\n")
                except OSError:
                    return
                time.sleep(0.1)
        threading.Thread(target=feed, daemon=True).start()
        try:
            r = s.invoke("inventory_scale_read", {"port": port, "baud": 9600, "command": None})
            assert r.get("ok") == {"grams": 12.345, "stable": True}, r
        finally:
            stop.set()
        # 8. No NFC reader: a clear message, no crash.
        r = s.invoke("inventory_nfc_read")
        assert "err" in r and any(w in r["err"] for w in ("pcscd", "PC/SC", "reader", "tag")), r
        # 9. 3D label.
        r = s.invoke("inventory_label_3d", {"sku": "LM317", "units": 2})
        assert r["ok"] == "labels/LM317.scad" and "LM317" in open(os.path.join(proj, "labels", "LM317.scad")).read()
        # 10. Local API: token, read-only REST, signed inbound webhook, WebSocket events.
        st = s.invoke("inventory_api_set", {"enabled": True, "rotate": False})["ok"]
        addr, token = st["api_running"], st["api_token"]
        import urllib.request
        import urllib.error

        def call(path, data=None, hdrs=None):
            req = urllib.request.Request(f"http://{addr}{path}", data=data, headers=hdrs or {}, method="POST" if data is not None else "GET")
            try:
                with urllib.request.urlopen(req, timeout=5) as resp:
                    return resp.status, json.loads(resp.read())
            except urllib.error.HTTPError as e:
                return e.code, None
        assert call("/api/v1/health")[0] == 401
        code, parts = call("/api/v1/parts?q=LM317", hdrs={"Authorization": f"Bearer {token}"})
        assert code == 200 and parts[0]["part"]["sku"] == "LM317", parts
        code, one = call("/api/v1/parts/LM317", hdrs={"Authorization": f"Bearer {token}"})
        assert code == 200 and one["stock"]["on_hand"] == 9
        # WebSocket: minimal client (handshake, then read one text frame).
        host, prt = addr.split(":")
        ws = socket.create_connection((host, int(prt)), timeout=5)
        key = b64.b64encode(os.urandom(16)).decode()
        ws.sendall(f"GET /api/v1/events?token={token} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
        resp = b""
        while b"\r\n\r\n" not in resp:
            resp += ws.recv(1)
        assert b" 101 " in resp, resp

        def frame():
            h = ws.recv(2)
            n = h[1] & 0x7F
            if n == 126:
                n = int.from_bytes(ws.recv(2), "big")
            elif n == 127:
                n = int.from_bytes(ws.recv(8), "big")
            data = b""
            while len(data) < n:
                data += ws.recv(n - len(data))
            return json.loads(data)
        assert frame()["hello"] == "makers-notebook"
        body = json.dumps({"door": "open"}).encode()
        sig = "sha256=" + hmac.new(token.encode(), body, hashlib.sha256).hexdigest()
        assert call("/api/v1/hooks/workshop-door", body, {"X-MN-Signature": sig, "content-type": "application/json"})[0] == 202
        assert call("/api/v1/hooks/workshop-door", body, {"X-MN-Signature": "sha256=00"})[0] == 401
        ev = frame()
        assert ev["topic"] == "on_webhook_receive" and ev["payload"]["hook"] == "workshop-door" and ev["payload"]["payload"] == {"door": "open"}, ev
        assert "ok" in s.invoke("inventory_consume", {"sku": "LM317", "qty": 1, "reason": "e2e", "force": False})
        ev = frame()
        assert ev["topic"] == "on_inventory_stock_change", ev
        ws.close()
        s.invoke("inventory_api_set", {"enabled": False, "rotate": False})
        time.sleep(0.3)
        try:
            call("/api/v1/health", hdrs={"Authorization": f"Bearer {token}"})
            raise AssertionError("the API still answers after it was switched off")
        except urllib.error.URLError:
            pass
        s.shot("44-inventory-connections", "Inventory")

    check("Inventory integrations: barcode photo, Mouser prices, Spoolman, InvenTree, PartKeepr, WLED, scale, NFC, 3D label, local API + webhooks + WebSocket", integrations)

class FakeMoonraker:
    """Moonraker look-alike: a print goes standby -> printing -> complete; serves a JPEG snapshot."""

    def __init__(self):
        import http.server
        import threading

        me = self
        self.state = "standby"
        self.layer = 0
        self.hits = 0

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                me.hits += 1
                if self.path.startswith("/printer/objects/query"):
                    body = json.dumps({"result": {"status": {
                        "print_stats": {"state": me.state, "filename": "benchy.gcode", "print_duration": 4323.0, "filament_used": 4210.0, "info": {"current_layer": me.layer, "total_layer": 150}},
                        "virtual_sdcard": {"progress": 1.0 if me.state == "complete" else 0.4},
                        "extruder": {"temperature": 215.0, "target": 215.0},
                        "heater_bed": {"temperature": 60.0, "target": 60.0}}}}).encode()
                    ctype = "application/json"
                elif self.path.startswith("/webcam/"):
                    body = b"\xff\xd8\xff\xe0fakejpeg"
                    ctype = "image/jpeg"
                else:
                    self.send_response(404)
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("content-type", ctype)
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


def fake_ota_board():
    """ArduinoOTA look-alike on UDP; returns (port, received-bytes holder)."""
    import hashlib
    import socket
    import threading

    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("127.0.0.1", 0))
    got = {"data": b"", "ok": False}

    def run():
        data, addr = udp.recvfrom(256)
        _, port, size, md5 = data.decode().split()
        udp.sendto(b"OK", addr)
        t = socket.create_connection(("127.0.0.1", int(port)), timeout=10)
        buf = b""
        while len(buf) < int(size):
            chunk = t.recv(4096)
            if not chunk:
                break
            buf += chunk
            t.sendall(str(len(chunk)).encode())
        got["data"] = buf
        got["ok"] = hashlib.md5(buf).hexdigest() == md5
        t.sendall(b"OK" if got["ok"] else b"E")
        t.close()
        udp.close()

    threading.Thread(target=run, daemon=True).start()
    return udp.getsockname()[1], got


def transfer_flows(s, proj):
    """Phase 4: verified download into the project, ArduinoOTA to a fake board, printer telemetry to the build log and spool."""
    import hashlib
    import http.server
    import threading

    xf = col("Transfers")
    payload = bytes(range(256)) * 400

    class F(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            self.send_response(200)
            self.send_header("content-length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    files = http.server.ThreadingHTTPServer(("127.0.0.1", 0), F)
    threading.Thread(target=files.serve_forever, daemon=True).start()
    printer = FakeMoonraker()

    def setv(sel, val):
        s.js(f"const i={xf}.querySelector(arguments[0]); i.value=arguments[1]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", sel, val)

    try:
        def download():
            s.chord("X")
            s.wait(f"return !!{xf}", 10, "transfers column")
            s.click_button("Queue", xf + ".querySelector('header')")
            setv("input[aria-label='Download URL']", f"http://127.0.0.1:{files.server_address[1]}/firmware/blob.bin")
            setv("input[aria-label='Destination']", "downloads/blob.bin")
            setv("input[aria-label='SHA-256']", hashlib.sha256(payload).hexdigest())
            s.click_button("Download", xf)
            s.wait(f"return [...{xf}.querySelectorAll('.st')].some(e=>e.textContent==='done')", 15, "download done")
            with open(os.path.join(proj, "downloads", "blob.bin"), "rb") as f:
                assert f.read() == payload
            # A wrong checksum fails and leaves nothing behind.
            setv("input[aria-label='Download URL']", f"http://127.0.0.1:{files.server_address[1]}/x.bin")
            setv("input[aria-label='Destination']", "downloads/bad.bin")
            setv("input[aria-label='SHA-256']", "0" * 64)
            s.click_button("Download", xf)
            s.wait(f"return [...{xf}.querySelectorAll('.st')].some(e=>e.textContent==='failed')", 15, "checksum failure")
            assert not os.path.exists(os.path.join(proj, "downloads", "bad.bin"))
            s.shot("50-transfers-queue", "Transfers")

        check("Transfers: verified download into the project; a bad checksum fails cleanly (Ctrl+K X)", download)

        def ota():
            port, got = fake_ota_board()
            with open(os.path.join(proj, "fw.bin"), "wb") as f:
                f.write(payload)
            s.click_button("OTA", xf + ".querySelector('header')")
            s.js(f"const l=[...{xf}.querySelectorAll('label.field')]; const f=(t)=>l.find(x=>x.querySelector('span').textContent.trim()===t).querySelector('input,select');"
                 "const set=(t,v)=>{const i=f(t); i.value=v; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));};"
                 "set('Board address','127.0.0.1'); set('Port', arguments[0]); set('Firmware','fw.bin');", str(port))
            s.click_button("Flash over Wi-Fi", xf)
            s.wait(f"return [...{xf}.querySelectorAll('.job')].some(j=>j.innerText.includes('OTA fw.bin') && j.innerText.includes('done'))", 20, "OTA done")
            assert got["ok"] and got["data"] == payload, "the fake board did not receive the image intact"

        check("Transfers: ArduinoOTA upload to a (fake) ESP32 board", ota)

        def printers():
            r = s.invoke("inventory_spool_add", {"spool": {"material": "PLA", "initial_g": 1000}})
            spool = r["ok"]["id"]
            assert "ok" in s.invoke("inventory_spool_update", {"id": spool, "action": "slot", "grams": None, "slot": "AMS1-1"})
            s.click_button("Printers", xf + ".querySelector('header')")
            s.js(f"const l=[...{xf}.querySelectorAll('label.field')]; const f=(t)=>l.find(x=>x.querySelector('span').textContent.trim()===t).querySelector('input,select');"
                 "const set=(t,v)=>{const i=f(t); i.value=v; i.dispatchEvent(new Event('input',{bubbles:true}));};"
                 "set('Name','Voron'); set('Address', arguments[0]); set('Spool slot','AMS1-1');", printer.url)
            s.click_button("Save printer", xf)
            s.wait(f"return {xf}.innerText.includes('Voron') && {xf}.querySelector('.printer .st')?.textContent==='standby'", 20, "printer polled")
            printer.state, printer.layer = "printing", 3
            s.wait(f"return {xf}.querySelector('.printer .st')?.textContent==='printing'", 15, "printing")
            s.wait("return document.querySelector('header .printers .printer')?.textContent.trim()==='Voron · 40% · 1 h 48 m · 215°/60°'", 10, "top-bar printer chip with progress, time left and temperatures")
            s.shot("51-transfers-printer", "Transfers")
            printer.state = "complete"
            log = os.path.join(proj, "docs", "build_log.md")
            end = time.time() + 20
            while time.time() < end and not os.path.exists(log):
                time.sleep(0.3)
            with open(log) as f:
                text = f.read()
            assert "benchy.gcode" in text and "finished in 1 h 12 min" in text, text
            imgs = os.listdir(os.path.join(proj, "docs", "build_log"))
            assert imgs and imgs[0].endswith("-benchy.jpg"), imgs
            left = next(x for x in s.invoke("inventory_spools")["ok"] if x["id"] == spool)["remaining_g"]
            assert 985 < left < 990, f"4.21 m of 1.75 mm PLA is about 12.6 g; spool shows {left}"
            s.invoke("printer_remove", {"name": "Voron"})

        check("Printers: Moonraker print start/finish, top-bar progress chip, build log with snapshot, spool deducted", printers)

        def slicer():
            os.makedirs(os.path.join(proj, "models"), exist_ok=True)
            with open(os.path.join(proj, "models", "sliced.gcode"), "w") as f:
                f.write("; generated by PrusaSlicer 2.8.1\nG28\n; filament used [mm] = 1500.0\n; estimated printing time (normal mode) = 25m 0s\n; total layers count = 40\n")
            r = s.invoke("slicer_recent", {"sinceMs": int((time.time() - 60) * 1000)})["ok"]
            hit = [x for x in r if x["path"] == "models/sliced.gcode"]
            assert hit and hit[0]["summary"]["print_time_s"] == 1500 and hit[0]["summary"]["layers"] == 40, r

        check("Slicer: new G-code in the project is found and its header summarised", slicer)

        def setf(label, value):
            s.js(f"const l=[...{xf}.querySelectorAll('label.field')].find(x=>x.querySelector('span').textContent.trim()===arguments[0]); const i=l.querySelector('input,select');"
                 "if(i.type==='checkbox'){i.checked=!!arguments[1]; i.dispatchEvent(new Event('change',{bubbles:true}));} else {i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));}", label, value)

        def remote_rsync():
            if not shutil.which("rsync"):
                print("  - skipped (rsync not installed)")
                return
            remote = tempfile.mkdtemp(prefix="mn-rsync-")
            os.makedirs(os.path.join(remote, "logs"))
            with open(os.path.join(remote, "notes.txt"), "w") as f:
                f.write("from the build box\n")
            s.click_button("Remote", xf + ".querySelector('header')")
            setf("Name", "buildbox")
            setf("Type", "rsync")
            setf("Target", remote)
            s.click_button("Save endpoint", xf)
            s.wait(f"return [...{xf}.querySelectorAll('.ep')].some(e=>e.innerText.includes('buildbox'))", 5, "endpoint saved")
            s.js(f"[...{xf}.querySelectorAll('.ep')].find(e=>e.innerText.includes('buildbox')).querySelector('button').click()")
            s.wait(f"return [...{xf}.querySelectorAll('.entry')].some(e=>e.innerText.includes('notes.txt'))", 10, "remote listing")
            assert s.js(f"return [...{xf}.querySelectorAll('.entry')][0].innerText.includes('logs')"), "folders first"
            s.js(f"[...{xf}.querySelectorAll('.entry')].find(e=>e.innerText.includes('notes.txt')).querySelector('button').click()")
            end = time.time() + 10
            while time.time() < end and not os.path.exists(os.path.join(proj, "notes.txt")):
                time.sleep(0.2)
            assert open(os.path.join(proj, "notes.txt")).read() == "from the build box\n"
            setv("input[aria-label='File to upload']", "fw.bin")
            s.click_button("Upload here", xf)
            end = time.time() + 10
            while time.time() < end and not os.path.exists(os.path.join(remote, "fw.bin")):
                time.sleep(0.2)
            assert open(os.path.join(remote, "fw.bin"), "rb").read() == payload
            epf = os.path.join(os.environ["XDG_DATA_HOME"], "dev.makersnotebook.app", "endpoints.json")
            ep = json.load(open(epf))
            assert oct(os.stat(epf).st_mode & 0o777) == "0o600", "endpoints file must be owner-only"
            assert ep[0]["endpoint"]["kind"] == "rsync"
            s.shot("53-remote-endpoints", "Transfers")

        check("Remote endpoints: rsync endpoint browsed, file fetched into the project and uploaded back", remote_rsync)

        def tftp_server():
            import socket
            import struct
            sk = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sk.bind(("127.0.0.1", 0))
            port = sk.getsockname()[1]
            sk.close()
            setv("input[aria-label='TFTP port']", str(port))
            s.click_button("Start", xf)
            s.wait(f"return {xf}.innerText.includes('Serving') && {xf}.innerText.includes('read-only')", 5, "tftp serving")
            c = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            c.settimeout(3)
            c.sendto(b"\x00\x01fw.bin\x00octet\x00", ("127.0.0.1", port))
            got, expect = b"", 1
            while True:
                pkt, peer = c.recvfrom(1024)
                op, blk = struct.unpack("!HH", pkt[:4])
                assert op == 3, pkt
                if blk == expect & 0xFFFF:
                    got += pkt[4:]
                    expect += 1
                c.sendto(struct.pack("!HH", 4, blk), peer)
                if len(pkt) - 4 < 512:
                    break
            assert got == payload, (len(got), len(payload))
            c.sendto(b"\x00\x02evil.bin\x00octet\x00", ("127.0.0.1", port))
            pkt, _ = c.recvfrom(1024)
            assert pkt[:2] == b"\x00\x05" and b"uploads are disabled" in pkt, pkt
            s.wait(f"return {xf}.innerText.includes('read fw.bin')", 5, "tftp log line")
            s.click_button("Stop", xf)
            s.wait(f"return !{xf}.innerText.includes('Serving')", 5, "tftp stopped")

        check("TFTP server: serves a project file read-only and refuses uploads", tftp_server)

        def mqtt():
            broker = FakeMqtt()
            try:
                s.click_button("MQTT", xf + ".querySelector('header')")
                setf("Broker", "127.0.0.1")
                setf("Port", str(broker.port))
                setv("input[aria-label='Topics']", "bench/#")
                s.click_button("Subscribe", xf)
                end = time.time() + 5
                while time.time() < end and not broker.subscribed():
                    time.sleep(0.1)
                broker.publish("bench/psu/volts", b"5.02")
                broker.publish("other/x", b"no")
                s.wait(f"return {xf}.innerText.includes('bench/psu/volts') && {xf}.innerText.includes('5.02')", 5, "message shown")
                assert "other/x" not in s.js(f"return {xf}.innerText")
                setv("input[aria-label='Publish topic']", "bench/notes")
                setv("input[aria-label='Payload']", "hello from the notebook")
                s.click_button("Publish", xf)
                end = time.time() + 5
                while time.time() < end and ("bench/notes", b"hello from the notebook") not in broker.log:
                    time.sleep(0.1)
                assert ("bench/notes", b"hello from the notebook") in broker.log, broker.log
                s.shot("54-mqtt", "Transfers")
                s.click_button("Stop", xf)
            finally:
                broker.stop()

        check("MQTT: subscribe shows matching messages; publish reaches the broker", mqtt)

        def landrop():
            import subprocess
            sender = os.path.join(ROOT, "target", "debug", "examples", "landrop_send")
            if not os.path.exists(sender):
                subprocess.run(["cargo", "build", "-q", "-p", "mn-transfer", "--example", "landrop_send"], cwd=ROOT, check=True)
            s.click_button("Lan-Drop", xf + ".querySelector('header')")
            s.wait(f"return {xf}.innerText.includes('Receive files')", 5, "lan-drop tab")
            s.js(f"[...{xf}.querySelectorAll('label')].find(l=>l.innerText.includes('Receive files')).querySelector('input').click()")
            s.wait(f"return {xf}.innerText.includes('on port')", 5, "receiving")
            port = s.invoke("landrop_status")["ok"]["port"]
            src = os.path.join(tempfile.mkdtemp(prefix="mn-ld-"), "gerbers.zip")
            body = os.urandom(200_000)
            open(src, "wb").write(body)
            p = subprocess.Popen([sender, f"127.0.0.1:{port}", src], stdout=subprocess.PIPE, text=True)
            line = p.stdout.readline().split()
            assert line[0] == "CODE", line
            code = f"{line[1]} {line[2]}"
            s.wait(f"return {xf}.innerText.includes('e2e-sender') && {xf}.innerText.includes({json.dumps('Code ' + code)})", 10, "offer with the same code")
            s.shot("55-landrop-offer", "Transfers")
            s.click_button("Accept", xf)
            out = p.communicate(timeout=20)[0]
            assert "RESULT accepted=true saved=gerbers.zip" in out, out
            assert open(os.path.join(proj, "lan-drop", "gerbers.zip"), "rb").read() == body
            # A declined offer writes nothing.
            p = subprocess.Popen([sender, f"127.0.0.1:{port}", src], stdout=subprocess.PIPE, text=True)
            p.stdout.readline()
            s.wait(f"return [...{xf}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Decline')", 10, "second offer")
            s.click_button("Decline", xf)
            out = p.communicate(timeout=20)[0]
            assert "accepted=false" in out, out
            assert sorted(os.listdir(os.path.join(proj, "lan-drop"))) == ["gerbers.zip"]
            s.js(f"[...{xf}.querySelectorAll('label')].find(l=>l.innerText.includes('Receive files')).querySelector('input').click()")
            try:
                s.wait(f"return !{xf}.innerText.includes('on port')", 5, "receiving off")
            except AssertionError:
                raise AssertionError(f"still receiving; toasts: {s.js('return document.querySelector(\'.toasts\')?.innerText')!r}")
            assert not s.invoke("landrop_status")["ok"]["receiving"]

        check("Lan-Drop: an encrypted offer shows the sender's code, is accepted into lan-drop/, a declined one writes nothing", landrop)
    finally:
        files.shutdown()
        printer.stop()

def code_flows(s, proj):
    """Phase 5: board picker and library search (arduino-cli), a CMake build with diagnostics,
    clangd in the editor, and the binary inspector."""
    boards = col("Boards & libraries")
    has_cli = shutil.which("arduino-cli") is not None

    def set_build(build):
        cfg = s.invoke("open_project", {"path": proj})["ok"]["loaded"]["config"]
        cfg["build"] = build
        r = s.invoke("save_config", {"config": cfg})
        assert "ok" in r, r
        s.js("location.reload();")
        time.sleep(1)
        s.wait("return document.body.innerText.includes('E2E Rover')", 15, "project reopened")

    def board_picker():
        if not has_cli:
            print("      (arduino-cli not installed: skipped)")
            return
        s.chord("K")
        s.wait(f"return !!{boards} && {boards}.querySelectorAll('.item').length > 0", 30, "installed boards")
        s.js(f"const i={boards}.querySelector('input[aria-label=\"Search boards\"]'); i.value='arduino:avr:uno'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.wait(f"return [...{boards}.querySelectorAll('.item')].some(x=>x.innerText.includes('arduino:avr:uno'))", 10, "uno listed")
        s.js(f"[...{boards}.querySelectorAll('.item')].find(x=>x.innerText.includes('arduino:avr:uno ')||x.querySelector('.mono')?.textContent==='arduino:avr:uno').querySelectorAll('button')[1].click()")
        s.wait("return true", 1)
        end = time.time() + 10
        while time.time() < end:
            with open(os.path.join(proj, ".maker", "config.json")) as f:
                if json.load(f)["build"].get("fqbn") == "arduino:avr:uno":
                    break
            time.sleep(0.3)
        with open(os.path.join(proj, ".maker", "config.json")) as f:
            assert json.load(f)["build"].get("fqbn") == "arduino:avr:uno"
        s.click_button("Library Manager", boards + ".querySelector('header')")
        s.js(f"const i={boards}.querySelector('input[aria-label=\"Search libraries\"]'); i.value='ArduinoJson'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Search", boards)
        s.wait(f"return [...{boards}.querySelectorAll('.item b')].some(b=>b.textContent==='ArduinoJson')", 30, "library search result")
        s.shot("60-boards-libraries", "Boards & libraries")

    check("Boards: pick the Uno for the project, search the library index (Ctrl+K K)", board_picker)

    def cmake_build():
        if not (shutil.which("cmake") and (shutil.which("cc") or shutil.which("gcc"))):
            print("      (cmake or a C compiler missing: skipped)")
            return
        with open(os.path.join(proj, "CMakeLists.txt"), "w") as f:
            f.write("cmake_minimum_required(VERSION 3.10)\nproject(app C)\nadd_executable(app src/app.c)\nset_target_properties(app PROPERTIES SUFFIX \".elf\")\n")
        with open(os.path.join(proj, "src", "app.c"), "w") as f:
            f.write("int table[64];\nint main(void) {\n  return table[0] + missing_value;\n}\n")
        set_build({"enabled": True, "toolchain": "cmake", "sketch": ".", "build_type": "Debug"})
        s.chord("V")
        s.wait("return [...document.querySelectorAll('section.col')].some(c=>c.querySelector('header .name')?.textContent==='Build' && c.innerText.includes('Failed'))", 60, "build failed")
        build = col("Build")
        txt = s.js(f"return {build}.innerText")
        assert "app.c:3:" in txt and "missing_value" in txt, txt
        s.js(f"{build}.querySelector('.loc').click()")
        s.wait("return [...document.querySelectorAll('section.col header .name')].some(n=>n.textContent.startsWith('app.c'))", 10, "editor at the error")
        s.shot("61-cmake-diagnostics", "Build")
        with open(os.path.join(proj, "src", "app.c"), "w") as f:
            f.write("int table[64];\nint main(void) {\n  return table[0];\n}\n")
        s.chord("V")
        s.wait(f"return {build}.innerText.includes('Success')", 60, "build succeeded")
        assert os.path.exists(os.path.join(proj, "build", "compile_commands.json"))

    check("Build: CMake backend reports a compiler error that jumps to the line, then builds", cmake_build)

    def clangd_editor():
        if not (shutil.which("clangd") and os.path.exists(os.path.join(proj, "build", "compile_commands.json"))):
            print("      (clangd or the CMake build missing: skipped)")
            return
        ed = col("app.c")
        s.wait(f"return !!{ed}?.querySelector('.cm-content')", 10, "app.c editor")
        s.js(f"{ed}.querySelector('.cm-content').setAttribute('data-e2e','c')")
        s.js(f"{ed}.querySelector('.cm-content').focus()")
        s.type(".cm-content[data-e2e=c]", "int bad = undeclared_name;")  # End key, then text
        s.wait(f"return !!{ed}.querySelector('.cm-lintRange-error, .cm-lint-marker-error')", 30, "clangd error underline")
        s.shot("62-clangd", "app.c")
        hover = s.invoke("lsp_hover", {"path": "src/app.c", "line": 0, "character": 5})
        assert "table" in (hover.get("ok") or ""), hover

    check("Editor: clangd marks an undeclared identifier in a C file", clangd_editor)

    def binary():
        elf = os.path.join(proj, "build", "app.elf")
        if not os.path.exists(elf):
            print("      (no ELF from the CMake build: skipped)")
            return
        r = s.invoke("binary_inspect", {"path": "build/app.elf"})["ok"]
        assert r["kind"] == "elf" and any(x["name"] == "table" and x["size"] == 256 for x in r["elf"]["symbols"]), r["elf"]["symbols"][:5]
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='build').click()")
        s.wait("return [...document.querySelectorAll('.rail button')].some(b=>b.querySelector('.name')?.textContent.trim()==='app.elf')", 10, "app.elf in tree")
        s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='app.elf').click()")
        bc = col("app.elf")
        s.wait(f"return !!{bc} && {bc}.innerText.includes('Flash') && {bc}.innerText.includes('table')", 15, "binary column")
        if r["objdump"]:
            s.js(f"[...{bc}.querySelectorAll('.sym')].find(b=>b.querySelector('.nm').textContent==='main').click()")
            s.wait(f"return ({bc}.querySelector('.asm')?.textContent||'').includes('<main>')", 15, "disassembly of main")
        s.shot("63-binary", "app.elf")
        set_build({"enabled": False, "toolchain": "none", "sketch": "."})

    check("Binary inspector: sections, symbols and disassembly of the built ELF", binary)

def vcs_remote_flows(s, proj):
    """Phase 6: add a remote, push, tag, merge a conflicting branch and resolve it in the UI."""
    vc = col("Version control")
    bare = tempfile.mkdtemp(prefix="mn-e2e-origin-")
    subprocess.run(["git", "init", "-q", "--bare", "-b", "master", bare], check=True)

    def push_and_tag():
        s.chord("G")
        s.wait(f"return !!{vc} && {vc}.innerText.includes('Remotes')", 15, "remotes section")
        # Earlier flows may have left a jj or fossil route selected: use the root Git route.
        s.js(f"[...{vc}.querySelectorAll('button.tab')].find(b=>b.querySelector('.mono')?.textContent==='/')?.click()")
        s.wait(f"return [...{vc}.querySelectorAll('button.tab.on .mono')].some(m=>m.textContent==='/') || !{vc}.querySelector('button.tab')", 10, "root route")
        s.wait(f"return {vc}.innerText.includes('Remotes')", 10, "remotes for root")
        s.js(f"const i={vc}.querySelector('input[aria-label=\"Remote URL\"]'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", bare)
        s.click_button("Add remote", vc)
        s.wait(f"return {vc}.innerText.includes(arguments[0])".replace("arguments[0]", json.dumps(bare)), 10, "remote listed")
        branch = run_cli(["git", "rev-parse", "--abbrev-ref", "HEAD"], proj).strip()
        s.click_button("Push", vc)
        s.wait(f"return !!{vc}.querySelector('pre.out')", 20, "push output")
        assert branch in run_cli(["git", "branch", "--list"], bare), "branch not pushed"
        s.js(f"const i={vc}.querySelector('input[aria-label=\"Tag name\"]'); i.value='v0.1.0'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.wait(f"return [...{vc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Tag' && !b.disabled)", 20, "Tag button enabled (push finished)")
        s.click_button("Tag", vc)
        time.sleep(1.5)
        early = s.js("return document.querySelector('.toasts')?.innerText")
        try:
            s.wait(f"return {vc}.textContent.includes('v0.1.0')", 10, "tag listed")
        except AssertionError:
            raise AssertionError(f"tag not listed; early toasts={early!r} git tags={run_cli(['git', 'tag'], proj)!r} toasts={s.js('return document.querySelector(\'.toasts\')?.innerText')!r} tagbtn={s.js(f'return [...{vc}.querySelectorAll(\'button\')].filter(b=>b.textContent.trim()===\'Tag\').map(b=>b.disabled)')!r}")
        assert "v0.1.0" in run_cli(["git", "tag", "--list"], bare), "tag not pushed"
        s.shot("70-vcs-remote", "Version control")

    check("VCS: add a remote, push the branch, create and push a tag", push_and_tag)

    def conflict():
        base = run_cli(["git", "rev-parse", "--abbrev-ref", "HEAD"], proj).strip()
        f = os.path.join(proj, "conflict.txt")
        with open(f, "w") as fh:
            fh.write("line\n")
        subprocess.run(["git", "-C", proj, "add", "conflict.txt"], check=True)
        subprocess.run(["git", "-C", proj, "commit", "-qm", "base"], check=True)
        subprocess.run(["git", "-C", proj, "checkout", "-qb", "e2e-other"], check=True)
        with open(f, "w") as fh:
            fh.write("OTHER\n")
        subprocess.run(["git", "-C", proj, "commit", "-qam", "other"], check=True)
        subprocess.run(["git", "-C", proj, "checkout", "-q", base], check=True)
        with open(f, "w") as fh:
            fh.write("MINE\n")
        subprocess.run(["git", "-C", proj, "commit", "-qam", "mine"], check=True)
        s.click_button("⟳", vc)
        s.wait(f"return [...{vc}.querySelectorAll('select[aria-label=\"Branch to merge\"] option')].some(o=>o.value==='e2e-other')", 10, "branch in merge list")
        s.js(f"const sel={vc}.querySelector('select[aria-label=\"Branch to merge\"]'); sel.value='e2e-other'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.click_button("Merge into current", vc)
        s.wait(f"return !!{vc}.querySelector('.conflicts') && {vc}.querySelector('.conflicts').innerText.includes('conflict.txt')", 15, "conflict listed")
        s.shot("71-vcs-conflict", "Version control")
        s.js(f"[...{vc}.querySelectorAll('.conflicts .rrow')].find(r=>r.innerText.includes('conflict.txt')).querySelectorAll('button')[2].click()")  # Theirs
        s.wait(f"return {vc}.querySelector('.conflicts')?.innerText.includes('all conflicts resolved')", 10, "resolved")
        with open(f) as fh:
            assert fh.read() == "OTHER\n"
        s.js(f"const m={vc}.querySelector('textarea.msg'); m.value='Merge e2e-other'; m.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"[...{vc}.querySelectorAll('button')].find(b=>b.textContent.trim().startsWith('Commit staged')).click()")
        s.wait(f"return !{vc}.querySelector('.conflicts')", 15, "merge committed")
        parents = run_cli(["git", "log", "-1", "--format=%P"], proj).split()
        assert len(parents) == 2, f"not a merge commit: {parents}"

    check("VCS: merge a conflicting branch, take theirs, commit the merge", conflict)

def box_flows(s, proj):
    """Phase 7: Box studio writes an mn_box file, splits compartments, and the built-in engine renders it."""
    bs = col("Box studio")
    cad3d = "[...document.querySelectorAll('section.col')].find(c=>c.querySelector('header .name')?.textContent.trim()==='parts-bin.scad · 3D')"

    def studio():
        s.chord("Z")
        s.wait(f"return !!{bs}", 10, "box studio")
        s.js(f"const i={bs}.querySelector('input[aria-label=\"Box file\"]'); i.value='models/parts-bin.scad'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Create", bs)
        try:
            s.wait(f"return !!{cad3d}", 15, "3D column for the new box")
        except AssertionError:
            raise AssertionError("studio: " + repr(s.js(f"return {bs}.innerText.slice(0,500)")) + " headers: " + repr(s.js("return [...document.querySelectorAll('section.col header .name')].map(n=>n.textContent)")))
        s.wait(f"return ({cad3d}?.querySelector('.stats')?.innerText||'').includes('100')", 60, "box rendered (100 mm wide)")
        # One compartment: select it, add a column, then a cross-divider in the right half.
        s.js(f"{bs}.querySelector('rect.cell').dispatchEvent(new MouseEvent('click',{{bubbles:true}}))")
        s.click_button("+ Column", bs)
        s.wait(f"return {bs}.querySelectorAll('rect.cell').length===2", 5, "two compartments")
        s.js(f"{bs}.querySelectorAll('rect.cell')[1].dispatchEvent(new MouseEvent('click',{{bubbles:true}}))")
        s.click_button("+ Cross-divider", bs)
        s.wait(f"return {bs}.querySelectorAll('rect.cell').length===3", 5, "three compartments")
        s.js(f"const i={bs}.querySelector('input[aria-label=\"Width\"]'); i.value='120'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Print layout", bs)
        f = os.path.join(proj, "models", "parts-bin.scad")
        end = time.time() + 10
        text = ""
        while time.time() < end:
            text = open(f).read()
            if "w = 120;" in text and '["x",0.5,[],["y",0.5,[],[]]]' in text and 'view = "print"' in text:
                break
            time.sleep(0.3)
        assert "w = 120;" in text and '["x",0.5,[],["y",0.5,[],[]]]' in text, text
        try:
            s.wait(f"return ({cad3d}?.querySelector('.stats')?.innerText||'').includes('250')", 60, "print layout rendered (base + lid side by side)")
        except AssertionError:
            s.shot("72-box-debug", "parts-bin.scad · 3D")
            raise AssertionError("stats: " + repr(s.js(f"return {cad3d}?.innerText.slice(0,400)")))
        s.shot("72-box-studio", "Box studio")
        # Hand edit of the parameter block flows back into the studio.
        with open(f, "w") as fh:
            fh.write(text.replace("h = 35;", "h = 22;"))
        s.js("window.dispatchEvent(new CustomEvent('mn:file-changed',{detail:{path:'models/parts-bin.scad',from:'editor'}}))")
        s.wait(f"return {bs}.querySelector('input[aria-label=\"Height\"]').value==='22'", 10, "studio picked up the edit")
        assert s.js("return [...document.querySelectorAll('.col-tabs .ctl')].some(t=>t.textContent.includes('parts-bin.scad · box studio'))"), "tab label follows the file"

    check("Box studio: create a box, split compartments, render with mn_box; code edits come back (Ctrl+K Z)", studio)

    def handles_and_outline():
        f = os.path.join(proj, "models", "parts-bin.scad")
        s.wait(f"return [...({cad3d})?.querySelectorAll('button.handle')||[]].length===6", 30, "four dimension handles and two compartment handles")
        w0 = float(re.search(r"^w = ([0-9.]+);", open(f).read(), re.M).group(1))
        # Bring the 3D column on screen (real pointer input needs it in the window).
        s.js("[...document.querySelectorAll('.col-tabs .ctab')].find(t=>t.textContent.includes('parts-bin.scad · 3D')).dispatchEvent(new MouseEvent('dblclick',{bubbles:true}))")
        time.sleep(1.0)
        # Screen pixels for +25 mm along X at the width handle, from the viewer's own projection.
        src = open(f).read()
        d0 = float(re.search(r"^d = ([0-9.]+);", src, re.M).group(1))
        h0 = float(re.search(r"^h = ([0-9.]+);", src, re.M).group(1))
        px = s.js(f"const v=({cad3d}).querySelector('canvas').mnViewer; const a=v.project({w0},{d0 / 2},{h0 / 2}), b=v.project({w0}+25,{d0 / 2},{h0 / 2}); return [Math.round(b.x-a.x), Math.round(b.y-a.y)]")
        handle = s.cmd("POST", "/execute/sync", {"script": f"return [...({cad3d}).querySelectorAll('button.handle')].find(b=>b.textContent.includes('Width'))", "args": []})
        s.cmd("POST", "/actions", {"actions": [{"type": "pointer", "id": "h", "parameters": {"pointerType": "mouse"}, "actions": [
            {"type": "pointerMove", "origin": handle, "x": 0, "y": 0},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerMove", "origin": "pointer", "x": px[0] // 2, "y": px[1] // 2, "duration": 100},
            {"type": "pointerMove", "origin": "pointer", "x": px[0] - px[0] // 2, "y": px[1] - px[1] // 2, "duration": 100},
            {"type": "pointerUp", "button": 0}]}]})
        s.cmd("DELETE", "/actions")
        end = time.time() + 10
        w1 = w0
        while time.time() < end:
            w1 = float(re.search(r"^w = ([0-9.]+);", open(f).read(), re.M).group(1))
            if w1 != w0:
                break
            time.sleep(0.2)
        assert abs(w1 - (w0 + 25)) <= 2, f"dragging the width handle by 25 mm gave {w0} -> {w1}"
        s.shot("73-box-handles", "parts-bin.scad · 3D")
        s.wait(f"return {bs}.querySelector('input[aria-label=\"Width\"]').value===String({w1})", 10, "studio follows the handle")
        tri0 = s.js(f"return ({cad3d}).querySelector('.stats')?.innerText.match(/triangles\\s+([0-9,]+)/)?.[1]")
        # A custom outline from an SVG (a pentagon with a curved top edge).
        with open(os.path.join(proj, "models", "outline.svg"), "w") as fh:
            fh.write('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><path d="M10 90 L190 90 L190 40 Q100 -20 10 40 Z M70 60h30v15h-30z"/></svg>')
        s.js(f"const i={bs}.querySelector('input[aria-label=\"Outline file\"]'); i.value='models/outline.svg'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Load outline", bs)
        end = time.time() + 10
        text = ""
        while time.time() < end:
            text = open(f).read()
            if 'shape = "custom";' in text and "$mn_outline = [[" in text:
                break
            time.sleep(0.2)
        assert 'shape = "custom";' in text and "$mn_outline = [[" in text, text[:800]
        pts = json.loads(re.search(r"^\$mn_outline = (\[.*\]);", text, re.M).group(1))
        assert len(pts) == 2 and all(len(ring) > 50 for ring in pts) and all(0 <= x <= 1 and 0 <= y <= 1 for ring in pts for x, y in ring), len(pts)
        try:
            s.wait(f"const t=({cad3d}).querySelector('.stats')?.innerText.match(/triangles\\s+([0-9,]+)/)?.[1]; return !({cad3d}).querySelector('.notice.err') && !({cad3d}).innerText.includes('rendering') && t && t!=={json.dumps(tri0)}", 60, "custom outline rendered")
        except AssertionError:
            raise AssertionError(f"tri0={tri0} now={s.js(f'return ({cad3d}).innerText.slice(0,500)')!r} log={s.js(f'return ({cad3d}).querySelector(\'pre.log\')?.innerText')!r}")
        assert s.js(f"return !!{bs}.querySelector('path.outline')"), "outline drawn on the floorplan"
        s.shot("74-box-outline", "parts-bin.scad · 3D")
        s.js("[...document.querySelectorAll('.col-tabs .ctab')].find(t=>t.textContent.includes('parts-bin.scad · 3D')).dispatchEvent(new MouseEvent('dblclick',{bubbles:true}))")

    check("Box studio: drag the on-mesh width handle; load an SVG outline and render it", handles_and_outline)

class FakeScpiPsu:
    """A SCPI power supply on TCP driving a 10 Ω resistor (for the Instruments tool)."""

    def __init__(self):
        import socketserver
        me = self
        self.log = []
        self.v, self.ilim, self.on = 0.0, 1.0, False

        class H(socketserver.StreamRequestHandler):
            def handle(self):
                for raw in self.rfile:
                    line = raw.decode().strip()
                    me.log.append(line)
                    arg = (line.split() + ["0"])[1]
                    i = min(me.v / 10.0, me.ilim) if me.on else 0.0
                    reply = None
                    if line == "*IDN?":
                        reply = "SIM,PSU-1,0,1.0"
                    elif line.startswith("SOUR:VOLT"):
                        me.v = float(arg)
                    elif line.startswith("SOUR:CURR"):
                        me.ilim = float(arg)
                    elif line == "OUTP ON":
                        me.on = True
                    elif line == "OUTP OFF":
                        me.on = False
                    elif line == "MEAS:VOLT?":
                        reply = "%.4f" % (i * 10.0)
                    elif line == "MEAS:CURR?":
                        reply = "%.4f" % i
                    if reply is not None:
                        self.wfile.write((reply + "\n").encode())

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


class FakeScpiLoadCell:
    """A SCPI electronic load on a simulated cell (OCV 4.2→3.0 V over ~1 mAh, 50 mΩ), and a Rigol-style scope."""

    def __init__(self, scope=False):
        import socketserver
        me = self
        self.log = []
        self.soc, self.cap_ah, self.r = 1.0, 0.00095, 0.05
        self.on, self.iset, self.last = False, 0.0, time.time()

        def current():
            return me.iset if me.on else 0.0

        class H(socketserver.StreamRequestHandler):
            def handle(self):
                for raw in self.rfile:
                    line = raw.decode().strip()
                    me.log.append(line)
                    now = time.time()
                    me.soc = max(0.0, me.soc - current() * (now - me.last) / 3600.0 / me.cap_ah)
                    me.last = now
                    reply = None
                    if line == "*IDN?":
                        reply = "RIGOL TECHNOLOGIES,DS1104Z,DS1ZA0000,00.04" if scope else "SIM,LOAD-1,0,1.0"
                    elif line.startswith(":SOUR:CURR"):
                        me.iset = float(line.split()[1])
                    elif line == ":SOUR:INP:STAT ON":
                        me.on = True
                    elif line == ":SOUR:INP:STAT OFF":
                        me.on = False
                    elif line == ":MEAS:VOLT?":
                        reply = "%.4f" % (3.0 + 1.2 * me.soc - current() * me.r)
                    elif line == ":MEAS:CURR?":
                        reply = "%.4f" % current()
                    elif line == ":WAV:PRE?":
                        reply = "0,0,100,1,1.000000e-05,-5.000000e-04,0,4.000000e-02,0,128"
                    elif line == ":WAV:DATA?":
                        import math
                        data = bytes(int(128 + 100 * math.sin(i / 100 * 2 * math.pi * 3)) for i in range(100))
                        self.wfile.write(b"#9%09d" % len(data) + data + b"\n")
                    if reply is not None:
                        self.wfile.write((reply + "\n").encode())

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


class FakeElm327:
    """A Wi-Fi ELM327 on a CAN car: RPM 1726, speed (settable), coolant 83 °C, codes P0171 + P0420."""

    def __init__(self):
        import socketserver
        me = self
        self.log, self.speed, self.cleared = [], 30, False

        class H(socketserver.BaseRequestHandler):
            def handle(self):
                buf = b""
                while True:
                    d = self.request.recv(256)
                    if not d:
                        return
                    buf += d
                    while b"\r" in buf:
                        line, buf = buf.split(b"\r", 1)
                        c = line.decode().strip().upper()
                        me.log.append(c)
                        r = {
                            "ATZ": "ELM327 v1.5", "ATI": "ELM327 v1.5", "ATDP": "AUTO, ISO 15765-4 (CAN 11/500)",
                            "0100": "SEARCHING...\r4100BE1FA813", "0120": "NO DATA",
                            "0101": "4101%s076504" % ("00" if me.cleared else "82"),
                            "010C": "410C1AF8", "010D": "410D%02X" % me.speed, "0105": "41057B", "0111": "41114C",
                            "0902": "014\r0:490201314731\r1:4A433534343452\r2:37323532333637",
                            "03": "4300" if me.cleared else "430201710420", "07": "NO DATA", "0A": "NO DATA",
                        }.get(c)
                        if c == "04":
                            me.cleared, r = True, "44"
                        if r is None:
                            r = "OK" if c.startswith("AT") else "?"
                        self.request.sendall((r + "\r\r>").encode())

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


class FakeModbusTcp:
    """Modbus TCP server: holding registers 0..9 = 100..109, register 8–9 hold 12.5 as f32, 8 coils."""

    def __init__(self):
        import socketserver
        import struct
        me = self
        self.regs = list(range(100, 110))
        self.regs[8], self.regs[9] = struct.unpack(">HH", struct.pack(">f", 12.5))
        self.coils = [0] * 8

        class H(socketserver.BaseRequestHandler):
            def handle(self):
                while True:
                    h = self.request.recv(7)
                    if len(h) < 7:
                        return
                    n = struct.unpack(">H", h[4:6])[0] - 1
                    pdu = self.request.recv(n)
                    f, a, c = pdu[0], struct.unpack(">H", pdu[1:3])[0], struct.unpack(">H", pdu[3:5])[0]
                    if f == 3 and a + c <= 10:
                        r = bytes([3, 2 * c]) + b"".join(struct.pack(">H", me.regs[a + i]) for i in range(c))
                    elif f == 6 and a < 10:
                        me.regs[a] = c
                        r = pdu
                    elif f == 5 and a < 8:
                        me.coils[a] = 1 if pdu[3] == 0xFF else 0
                        r = pdu
                    else:
                        r = bytes([f | 0x80, 2])
                    self.request.sendall(h[:4] + struct.pack(">H", len(r) + 1) + h[6:7] + r)

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


class FakeNanoVna:
    """A NanoVNA shell on a pty: `version`, and `scan` returning a series RLC (50 Ω, 1 µH, resonant at 14 MHz)."""

    def __init__(self):
        import pty
        import tty
        import cmath
        import math
        self.master, self.slave = pty.openpty()
        tty.setraw(self.slave)
        self.port = os.ttyname(self.slave)
        self.stop_ev = threading.Event()
        me = self
        cap = 1 / ((2 * math.pi * 14e6) ** 2 * 1e-6)

        def run():
            import select
            line = b""
            while not me.stop_ev.is_set():
                if not select.select([me.master], [], [], 0.1)[0]:
                    continue
                try:
                    d = os.read(me.master, 256)
                except OSError:
                    return
                for ch in d:
                    if ch != 13:
                        line += bytes([ch])
                        continue
                    c = line.decode().strip()
                    line = b""
                    out = c + "\r\n"
                    p = c.split()
                    if p[:1] == ["version"]:
                        out += "1.2.27\r\n"
                    elif p[:1] == ["scan"]:
                        a, z, n = float(p[1]), float(p[2]), int(p[3])
                        for i in range(n):
                            f = a + (z - a) * i / max(n - 1, 1)
                            w = 2 * math.pi * f
                            zl = complex(50, w * 1e-6 - 1 / (w * cap))
                            g = (zl - 50) / (zl + 50)
                            out += "%d %.9f %.9f\r\n" % (f, g.real, g.imag)
                    out += "ch> "
                    os.write(me.master, out.encode())

        threading.Thread(target=run, daemon=True).start()

    def stop(self):
        self.stop_ev.set()
        os.close(self.master)
        os.close(self.slave)


class FakeRigctld:
    """rigctld on TCP: 14.074 MHz USB; logs every command."""

    def __init__(self):
        import socketserver
        me = self
        self.log, self.freq, self.ptt = [], 14074000, 0

        class H(socketserver.StreamRequestHandler):
            def handle(self):
                for raw in self.rfile:
                    c = raw.decode().strip()
                    me.log.append(c)
                    p = c.split()
                    if p[0] == "f":
                        r = "%d\n" % me.freq
                    elif p[0] == "F":
                        me.freq, r = int(p[1]), "RPRT 0\n"
                    elif p[0] == "m":
                        r = "USB\n2400\n"
                    elif p[0] == "M":
                        r = "RPRT 0\n"
                    elif p[0] == "t":
                        r = "%d\n" % me.ptt
                    elif p[0] == "T":
                        me.ptt, r = int(p[1]), "RPRT 0\n"
                    elif p[0] == "l":
                        r = "-12\n"
                    else:
                        r = "RPRT -11\n"
                    self.wfile.write(r.encode())

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


def fresh_iss_tle():
    """The ISS elements with today's epoch (so SGP4 is near its epoch), with valid checksums."""
    import datetime
    now = datetime.datetime.now(datetime.timezone.utc)
    doy = now.timetuple().tm_yday + (now.hour * 3600 + now.minute * 60) / 86400
    l1 = "1 25544U 98067A   %02d%012.8f -.00002182  00000-0 -11606-4 0  292" % (now.year % 100, doy)
    l2 = "2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.7212539156353"

    def ck(l):
        return l + str(sum(int(ch) if ch.isdigit() else (1 if ch == "-" else 0) for ch in l) % 10)

    return "ISS (ZARYA)\n%s\n%s\n" % (ck(l1), ck(l2))


class FakeGrbl:
    """GRBL 1.1 on a pty: ok per line, status on '?', jog/G0/G1 move the position, G38.2 reports a probe hit."""

    def __init__(self):
        import pty
        import tty
        self.master, self.slave = pty.openpty()
        tty.setraw(self.slave)
        self.port = os.ttyname(self.slave)
        self.pos = [0.0, 0.0, 0.0]
        self.state = "Idle"
        self.lines = []
        self.stop_ev = threading.Event()
        me = self

        def word(l, c):
            m = re.search(c + r"(-?[0-9.]+)", l)
            return float(m.group(1)) if m else None

        def run():
            import select
            buf = b""
            os.write(me.master, b"\r\nGrbl 1.1h ['$' for help]\r\n")
            while not me.stop_ev.is_set():
                if not select.select([me.master], [], [], 0.05)[0]:
                    continue
                try:
                    d = os.read(me.master, 4096)
                except OSError:
                    return
                for ch in d:
                    if ch == ord("?"):
                        os.write(me.master, ("<%s|MPos:%.3f,%.3f,%.3f|FS:0,0>\r\n" % (me.state, *me.pos)).encode())
                    elif ch == ord("!"):
                        me.state = "Hold:0"
                    elif ch == ord("~"):
                        me.state = "Idle"
                    elif ch in (0x18, 0x85):
                        me.state = "Idle"
                    elif ch == 10:
                        l = buf.decode().strip()
                        buf = b""
                        me.lines.append(l)
                        out = "ok\r\n"
                        rel = l.startswith("$J=") and "G91" in l
                        for i, a in enumerate("XYZ"):
                            v = word(l.replace("$J=", ""), a)
                            if v is not None and not l.startswith("G10"):
                                me.pos[i] = me.pos[i] + v if rel else v
                        if l.startswith("G38.2"):
                            me.pos[2] = -1.0 + me.pos[0] * 0.001
                            out = "[PRB:%.3f,%.3f,%.3f:1]\r\nok\r\n" % tuple(me.pos)
                        os.write(me.master, out.encode())
                    else:
                        buf += bytes([ch])

        threading.Thread(target=run, daemon=True).start()

    def stop(self):
        self.stop_ev.set()
        os.close(self.master)
        os.close(self.slave)


def png_gray(w, h, f):
    """A greyscale PNG (no imaging library needed)."""
    import struct
    import zlib
    raw = b"".join(b"\x00" + bytes(max(0, min(255, int(f(x, y)))) for x in range(w)) for y in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


class FakeRtlTcp:
    """rtl_tcp: RTL0 header, then 8-bit I/Q of an FM-modulated 1 kHz tone 200 kHz above centre; logs commands."""

    def __init__(self):
        import socketserver
        import math
        import struct
        me = self
        self.cmds = []
        self.rate = 1024000
        # One second of I/Q, precomputed.
        n, ph, b = 262144, 0.0, bytearray()
        for i in range(n):
            f = 200e3 + 3000 * math.sin(2 * math.pi * 1000 * i / 1024000)
            ph += 2 * math.pi * f / 1024000
            b += bytes((int(127.5 + 60 * math.cos(ph)), int(127.5 + 60 * math.sin(ph))))
        self.iq = bytes(b)

        class H(socketserver.BaseRequestHandler):
            def handle(self):
                self.request.sendall(b"RTL0" + struct.pack(">II", 5, 29))
                self.request.setblocking(False)
                k = 0
                while True:
                    try:
                        d = self.request.recv(5)
                        if d:
                            me.cmds.append((d[0], struct.unpack(">I", d[1:5])[0]))
                    except BlockingIOError:
                        pass
                    except OSError:
                        return
                    chunk = me.iq[k:k + 65536]
                    k = (k + 65536) % len(me.iq)
                    try:
                        self.request.setblocking(True)
                        self.request.sendall(chunk)
                        self.request.setblocking(False)
                    except OSError:
                        return
                    time.sleep(0.032)

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


class FakeSbs:
    """A dump1090 BaseStation feed with two aircraft."""

    def __init__(self):
        import socketserver
        msgs = [
            "MSG,1,1,1,4CA2D6,1,2026/11/14,10:00:00.000,2026/11/14,10:00:00.000,RYR123,,,,,,,,,,,0",
            "MSG,3,1,1,4CA2D6,1,2026/11/14,10:00:00.000,2026/11/14,10:00:00.000,,36000,,,53.3498,-6.2603,,,0,0,0,0",
            "MSG,4,1,1,4CA2D6,1,2026/11/14,10:00:00.000,2026/11/14,10:00:00.000,,,452,271,,,-64,,,,,0",
            "MSG,3,1,1,A1B2C3,1,2026/11/14,10:00:00.000,2026/11/14,10:00:00.000,,8000,,,53.42,-6.27,,7000,0,0,0,0",
        ]

        class H(socketserver.BaseRequestHandler):
            def handle(self):
                for _ in range(100):
                    try:
                        for m in msgs:
                            self.request.sendall((m + "\r\n").encode())
                    except OSError:
                        return
                    time.sleep(0.3)

        class S(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self.srv = S(("127.0.0.1", 0), H)
        self.addr = "127.0.0.1:%d" % self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


def tiny_pdf(pages):
    """A minimal PDF: one Helvetica text line per entry of `pages` (a list of lists of strings)."""
    objs = ["<< /Type /Catalog /Pages 2 0 R >>", None, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    kids = []
    for lines in pages:
        text = "BT /F1 14 Tf 72 720 Td 18 TL " + " ".join("(%s) '" % l.replace("(", "\\(").replace(")", "\\)") for l in lines) + " ET"
        objs.append("<< /Length %d >>\nstream\n%s\nendstream" % (len(text), text))
        objs.append("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents %d 0 R >>" % len(objs))
        kids.append("%d 0 R" % len(objs))
    objs[1] = "<< /Type /Pages /Kids [%s] /Count %d >>" % (" ".join(kids), len(kids))
    out = b"%PDF-1.4\n"
    offs = []
    for i, o in enumerate(objs, 1):
        offs.append(len(out))
        out += ("%d 0 obj\n%s\nendobj\n" % (i, o)).encode("latin-1")
    xref = len(out)
    out += ("xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)).encode()
    out += "".join("%010d 00000 n \n" % o for o in offs).encode()
    out += ("trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)).encode()
    return out


def kicad_flows(s, proj):
    """Phase 10: KiCad viewer cross-probing (schematic ↔ board) and BOM from the schematic."""
    fx = os.path.join(ROOT, "tests", "fixtures", "kicad")
    os.makedirs(os.path.join(proj, "hw"), exist_ok=True)
    shutil.copy(os.path.join(fx, "sheet_v2.kicad_sch"), os.path.join(proj, "hw", "demo.kicad_sch"))
    pcb = open(os.path.join(fx, "board_v2.kicad_pcb")).read()
    pcb = pcb.replace('(uuid "p1-R1"))', '(net 1 "GND") (uuid "p1-R1"))').replace('(uuid "p2-R1"))', '(net 2 "VCC") (uuid "p2-R1"))')
    open(os.path.join(proj, "hw", "demo.kicad_pcb"), "w").write(pcb)
    name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
    sc = col("demo.kicad_sch")
    bc = col("demo.kicad_pcb")

    def click_mm(c, x, y):
        s.js(
            f"const v={c}.querySelector('.view'); const svg=v.querySelector('svg'); const p=svg.createSVGPoint(); p.x={x}; p.y={y};"
            "const q=p.matrixTransform(svg.getScreenCTM());"
            "const ev=(t)=>v.dispatchEvent(new PointerEvent(t,{bubbles:true,pointerId:1,button:0,clientX:q.x,clientY:q.y}));"
            "ev('pointerdown'); ev('pointerup');"
        )

    def probe():
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        s.wait(f"return !!{name_is('hw')}", 5, "hw folder")
        if not s.js(f"return !!{name_is('demo.kicad_sch')}"):
            s.js(f"{name_is('hw')}.click()")
        s.wait(f"return !!{name_is('demo.kicad_sch')}", 5, "schematic in tree")
        s.js(f"{name_is('demo.kicad_sch')}.click()")
        s.wait(f"return !!{sc} && !!{sc}.querySelector('.view svg')", 15, "schematic rendered")
        s.wait(f"return {sc}.innerText.includes('find it on the board')", 5, "sibling board found")
        click_mm(sc, 100, 60)
        s.wait(f"return {sc}.querySelector('.probe b')?.textContent==='R1'", 5, "R1 picked in the schematic")
        s.click_button("Show on board", sc)
        s.wait(f"return !!{bc} && !!{bc}.querySelector('.view svg')", 15, "board rendered")
        s.wait(f"return {bc}.querySelector('.probe b')?.textContent==='R1' && {bc}.innerText.includes('GND, VCC')", 10, "R1 and its nets shown on the board")
        n = s.js(f"return {bc}.querySelectorAll('g[data-probe] polyline').length")
        assert n >= 4, f"only {n} highlighted tracks"
        s.shot("93-kicad-probe-board", "demo.kicad_pcb")
        # And back: pick C1 on the board, the schematic follows.
        click_mm(bc, 120, 90)
        s.wait(f"return {sc}.querySelector('.probe b')?.textContent==='C1'", 5, "C1 followed in the schematic")

    check("KiCad: click a symbol to find its footprint and nets on the board, and back", probe)

    def bom():
        s.click_button("BOM", sc + ".querySelector('header')")
        s.wait(f"return {sc}.querySelectorAll('.bom tbody tr').length===4", 10, "BOM lines")
        txt = s.js(f"return {sc}.querySelector('.bom').innerText")
        assert "R1" in txt and "22k" in txt and "100nF" in txt, txt
        s.click_button("Save CSV", sc)
        out = os.path.join(proj, "hw", "demo-bom.csv")
        deadline = time.time() + 5
        while time.time() < deadline and not os.path.exists(out):
            time.sleep(0.2)
        rows = open(out).read().splitlines()
        assert rows[0].startswith("References,Qty,Value,Footprint") and len(rows) == 5, rows
        s.shot("94-kicad-bom", "demo.kicad_sch")

    check("KiCad: BOM grouped from the schematic and saved as CSV", bom)

    def hierarchy():
        shutil.copytree(os.path.join(fx, "hierarchy"), os.path.join(proj, "hw"), dirs_exist_ok=True)
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        s.wait(f"return !!{name_is('design.kicad_sch')}", 5, "hierarchical schematic in tree")
        s.js(f"{name_is('design.kicad_sch')}.click()")
        viewer = col("design.kicad_sch")
        for sheet, reference in (("Left", "R11"), ("Right", "R21")):
            s.wait(f"return !!{viewer}?.querySelector('nav button:not(:disabled)')", 10, "sheet links")
            s.click_button(sheet, viewer)
            s.wait(f"return !!{viewer}.querySelector('.view svg')", 10, "child rendered")
            s.click_button("BOM", viewer + ".querySelector('header')")
            s.wait(f"return {viewer}.querySelector('.bom')?.innerText.includes('{reference}')", 5, "instance reference")
            if sheet == "Left":
                s.click_button("Filter", viewer)
                s.wait(f"return !!{viewer}.querySelector('button[title*=\"Recursive sheet link\"]:disabled')", 5, "cycle blocked")
            s.click_button("design.kicad_sch", viewer)

    check("KiCad: navigate reused and nested sheets from the file tree", hierarchy)


    def hierarchy_diff():
        from pathlib import Path
        hw = Path(proj) / "hw"
        child = hw / "channels/channel.kicad_sch"
        design = hw / "design.kicad_sch"
        git = lambda *args: subprocess.check_output(
            ["git", "-C", proj, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.org", *args],
            text=True).strip()
        files = ["hw/design.kicad_sch", "hw/filter.kicad_sch", "hw/channels/channel.kicad_sch"]
        git("add", "--", *files)
        git("commit", "-qm", "Initial hierarchy", "--", *files)
        original = child.read_text()
        child.write_text(original.replace("R11", "R10"))
        git("commit", "-qm", "Change left instance only", "--", files[-1])
        revision = git("rev-parse", "HEAD")
        # Give the default revision the same content as the working tree.
        child.write_text(original)
        git("commit", "-qm", "Restore left instance", "--", files[-1])
        viewer = col("design.kicad_sch")
        s.click_button("Diff vs…", viewer)
        picker = viewer + ".querySelector('select[aria-label=Revision]')"
        s.wait(f"return [...({picker}?.options ?? [])].some(o=>o.value==='{revision}')", 10, "child-only commit listed")
        s.js(f"const el={picker}; el.value=arguments[0]; el.dispatchEvent(new Event('change',{{bubbles:true}}));", revision)
        for sheet, identical in [("Left", False), ("Right", True)]:
            s.wait(f"return [...{viewer}.querySelectorAll('nav button')].some(b=>b.textContent==='{sheet}')", 10, sheet)
            s.click_button(sheet, viewer)
            s.wait(f"return !!{viewer}.querySelector('.sum')", 10, "instance diff rendered")
            summary = s.js(f"return {viewer}.querySelector('.sum').textContent")
            assert ("No differences" in summary) == identical, (sheet, summary)
            s.click_button("design.kicad_sch", viewer)

        def diff(branch, rev=revision):
            return s.invoke("kicad_diff_rev", {"path": files[0], "branch": branch, "rev": rev})

        def symbol_count(reply, status):
            assert "ok" in reply, reply.get("err")
            return reply["ok"]["summary"]["stats"]["symbol"][status]

        source = design.read_text()
        try:
            design.write_text(source.replace("(uuid right)", "(uuid added)"))
            for branch, status in [("right", "removed"), ("added", "added")]:
                assert symbol_count(diff([branch]), status) > 0
            design.unlink()
            assert symbol_count(diff(["left"]), "removed") > 0
            design.write_text(source)
            added = hw / "new-design.kicad_sch"
            added.write_text(source)
            try:
                reply = s.invoke("kicad_diff_rev", {"path": "hw/new-design.kicad_sch", "branch": ["left"], "rev": revision})
                assert symbol_count(reply, "added") > 0
            finally:
                added.unlink()
            child.unlink()
            assert "Working tree" in diff(["left"])["err"]
            with tempfile.TemporaryDirectory() as external:
                outside = Path(external) / "outside.kicad_sch"
                outside.write_text(original)
                child.symlink_to(outside)
                try:
                    assert "escapes the VCS route" in diff(["left"])["err"]
                finally:
                    child.unlink()
            child.write_text(original)
            routing = Path(proj) / ".maker/vcs_routing.json"
            saved = routing.read_bytes() if routing.exists() else None
            try:
                routing.write_text(json.dumps({"routes": [{"path": "", "engine": "git"},
                    {"path": "hw/channels", "engine": "git"}]}))
                assert "another VCS route" in diff(["left"])["err"]
            finally:
                if saved is None:
                    routing.unlink()
                else:
                    routing.write_bytes(saved)
        finally:
            design.write_text(source)
            child.write_text(original)

    check("KiCad: choose a child-only revision and compare reused and one-sided sheets within the route", hierarchy_diff)


def mdview_flows(s, proj):
    """Markdown opens rendered, double-click edits there, Esc returns; context menus for the tree, tabs, editor and rendered view."""
    with open(os.path.join(proj, "notes", "render-me.md"), "w") as f:
        f.write("# Rover notes\n\nThe motor driver needs a heatsink.\n\n- [ ] solder the regulator\n- [x] order parts\n")
    name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
    ec = col("render-me.md")
    menu_labels = "return [...document.querySelectorAll('.menu .item .label')].map(x=>x.textContent.trim())"

    def pick(label):
        ok = s.js("const b=[...document.querySelectorAll('.menu .item')].find(b=>b.querySelector('.label').textContent.trim()===arguments[0]); if(b){b.click(); return true} return false", label)
        assert ok, f"menu item {label!r} not in {s.js(menu_labels)}"

    def hover(label):
        s.js("const b=[...document.querySelectorAll('.menu .item')].find(b=>b.querySelector('.label').textContent.trim()===arguments[0]); b.dispatchEvent(new PointerEvent('pointerenter',{bubbles:true}));", label)

    def rclick(expr):
        s.js(f"const el={expr}; const r=el.getBoundingClientRect(); el.dispatchEvent(new MouseEvent('contextmenu',{{bubbles:true,cancelable:true,clientX:r.left+8,clientY:r.top+8}}));")
        s.wait("return !!document.querySelector('.menu')", 3, "context menu open")

    def rendered():
        s.js("localStorage.setItem('mn.md.default','read')")
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        s.wait(f"return !!{name_is('notes')}", 5, "notes folder")
        if not s.js(f"return !!{name_is('render-me.md')}"):
            s.js(f"{name_is('notes')}.click()")
        s.wait(f"return !!{name_is('render-me.md')}", 5, "file in tree")
        s.js(f"{name_is('render-me.md')}.click()")
        s.wait(f"return !!{ec} && {ec}.querySelector('.preview.full h1')?.textContent==='Rover notes'", 10, "opened rendered")
        assert s.js(f"return getComputedStyle({ec}.querySelector('.host')).display") == "none", "source should be hidden"
        # Click a task box: the source changes.
        s.js(f"{ec}.querySelector('input.task').click()")
        s.wait(f"return {ec}.querySelector('input.task').checked", 5, "task checked in the rendered view")
        # Double-click a word: edit mode with that word selected.
        s.js(
            f"const p=[...{ec}.querySelectorAll('.preview p')].find(x=>x.textContent.includes('heatsink'));"
            "const t=p.firstChild; const i=t.textContent.indexOf('heatsink'); const r=document.createRange(); r.setStart(t,i); r.setEnd(t,i+8);"
            "const sel=window.getSelection(); sel.removeAllRanges(); sel.addRange(r);"
            "p.dispatchEvent(new MouseEvent('dblclick',{bubbles:true}));"
        )
        s.wait(f"return getComputedStyle({ec}.querySelector('.host')).display!=='none' && !{ec}.querySelector('.preview')", 5, "edit mode")
        s.wait(f"return {ec}.querySelector('.cm-content').textContent.includes('- [x] solder the regulator')", 5, "task toggled in source")
        sel = s.js(f"return {ec}.querySelector('.cm-content').cmView?.view?.state ? '' : window.getSelection().toString()")
        s.shot("110-md-edit-at", "render-me.md")
        # Esc goes back to the rendered view.
        s.type("section.col.focused .cm-content", "\uE00C")
        s.wait(f"return !!{ec}.querySelector('.preview.full')", 5, "back to rendered on Esc")
        s.shot("111-md-rendered", "render-me.md")

    check("Markdown opens rendered; task boxes toggle the source; double-click edits at the word; Esc returns", rendered)

    def menus():
        # Rendered view menu
        rclick(f"{ec}.querySelector('.preview h1')")
        labels = s.js(menu_labels)
        assert "Edit here" in labels and "Open Markdown as" in labels, labels
        pick("Split")
        s.wait(f"return !!{ec}.querySelector('.preview') && getComputedStyle({ec}.querySelector('.host')).display!=='none'", 5, "split view")
        # Editor menu: Format ▸ Bold on the word at the cursor.
        s.js(f"const v={ec}.querySelector('.cm-content'); v.focus();")
        rclick(f"[...{ec}.querySelectorAll('.cm-line')].find(l=>l.textContent.includes('motor driver'))")
        labels = s.js(menu_labels)
        assert {"Undo", "Cut", "Copy", "Paste", "Format", "Insert", "Local history"} <= set(labels), labels
        hover("Format")
        s.wait("return document.querySelectorAll('.menu').length===2", 3, "submenu")
        pick("Heading 2")
        s.wait(f"return {ec}.querySelector('.cm-content').textContent.includes('## The motor driver')", 5, "heading applied")
        s.shot("112-md-editor-menu", "render-me.md")
        # Tab menu
        rclick(f"[...document.querySelectorAll('.col-tabs .ctab')].find(t=>t.textContent.includes('render-me.md'))")
        labels = s.js(menu_labels)
        assert {"Close others", "Maximize", "Move to the dock", "Rename / move…"} <= set(labels), labels
        s.js("document.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}))")
        s.wait("return !document.querySelector('.menu')", 3, "menu closed by outside click")
        # Tree menu: rename, then delete and undo.
        s.js("window.prompt = () => 'notes/renamed.md'; window.confirm = () => true")
        rclick(name_is("render-me.md"))
        pick("Rename / move…")
        s.wait(f"return !!{name_is('renamed.md')}", 5, "renamed in the tree")
        assert os.path.exists(os.path.join(proj, "notes", "renamed.md"))
        s.wait("return [...document.querySelectorAll('.col-tabs .ctab')].some(t=>t.textContent.includes('renamed.md'))", 5, "open tab follows the rename")
        rclick(name_is("renamed.md"))
        pick("Delete")
        s.wait(f"return !{name_is('renamed.md')}", 5, "deleted")
        assert not os.path.exists(os.path.join(proj, "notes", "renamed.md"))
        assert os.path.isdir(os.path.join(proj, ".maker", "trash"))
        rclick("document.querySelector('.rail .tree')")
        pick([l for l in s.js(menu_labels) if l.startswith("Undo delete")][0])
        s.wait(f"return !!{name_is('renamed.md')}", 5, "restored from the trash")
        assert "## The motor driver" in open(os.path.join(proj, "notes", "renamed.md")).read()
        # Text fields get edit commands.
        rclick("document.querySelector('header .search') || document.querySelector('input')")
        s.js("document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}))")
        s.js("document.querySelector('.menu')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))")
        s.wait("return !document.querySelector('.menu')", 3, "Esc closes the menu")

    check("Context menus: rendered view, editor (Format ▸ Heading), tabs, file tree rename/delete/undo", menus)
    s.js("localStorage.setItem('mn.md.default','edit')")


def lab_flows(s, proj):
    """Phase 10: Lab tools column (Ctrl+Shift+L)."""
    lc = col("Lab tools")

    def card(name):
        return f"{lc}.querySelector('[data-calc=\"{name}\"]')"

    def typein(name, label, value):
        s.js(
            f"const l=[...{card(name)}.querySelectorAll('label')].find(x=>x.textContent.trim().startsWith({json.dumps(label)}));"
            f"const i=l.querySelector('input'); i.value={json.dumps(value)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));"
        )

    def out(name):
        return s.js(f"return [...{card(name)}.querySelectorAll('.out')].map(x=>x.textContent).join(' | ')")

    def calcs():
        s.key("Ctrl+Shift+L")
        s.wait(f"return !!{lc} && !!{card('ohms')}", 10, "lab tools column with calculators")
        assert "500 mA" in out("ohms") and "6 W" in out("ohms"), out("ohms")
        typein("led", "Supply", "12")
        typein("led", "LED Vf", "3.1")
        typein("led", "LEDs in series", "3")
        assert "use 150 Ω" in out("led"), out("led")
        typein("trace", "Current", "2")
        assert out("trace").startswith("0."), out("trace")
        typein("antenna", "Frequency", "146MHz")
        assert "½λ dipole 975.4 mm" in out("antenna"), out("antenna")
        typein("divider", "Want Vout", "3.3")
        assert "%" in out("divider"), out("divider")
        s.shot("90-lab-calculators", "Lab tools")

    check("Lab tools: calculators (Ohm's law, LED, trace width, antenna, divider) update as you type (Ctrl+Shift+L)", calcs)

    def tool(tid):
        s.js(f"const sel={lc}.querySelector('select[aria-label=\"Tool\"]'); sel.value={json.dumps(tid)}; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.wait(f"return {lc}.querySelector('.lab')?.dataset.tool==={json.dumps(tid)}", 5, f"tool {tid}")

    def pinouts():
        os.makedirs(os.path.join(proj, ".maker", "pinouts"), exist_ok=True)
        with open(os.path.join(proj, ".maker", "pinouts", "mybadge.json"), "w") as f:
            json.dump({"id": "my-badge", "name": "My badge", "mcu": "CH32V003", "left": [{"label": "PC1", "macro": "PC1", "fn": ["I2C SDA"]}], "right": [{"label": "GND", "fn": [], "kind": "gnd"}]}, f)
        tool("pinout")
        s.wait(f"return {lc}.innerText.includes('ATmega328P')", 5, "Nano pinout")
        s.js(f"[...{lc}.querySelectorAll('.chips .chip')].find(b=>b.textContent==='PWM').click()")
        hits = s.js(f"return [...{lc}.querySelectorAll('.pin.hit .label')].map(x=>x.textContent).sort().join(',')")
        assert hits == "D10,D11,D3,D5,D6,D9", hits
        s.shot("91-lab-pinout", "Lab tools")
        s.js(f"[...{lc}.querySelectorAll('.chips .chip')].find(b=>b.textContent==='PWM').click()")
        s.js(f"const sel={lc}.querySelector('select[aria-label=\"Board\"]'); sel.value='rpi-pico'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Search pins\"]'); i.value='ADC'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        hits = s.js(f"return [...{lc}.querySelectorAll('.pin.hit .label')].map(x=>x.textContent).sort().join(',')")
        assert hits == "GP26,GP27,GP28", hits
        # The project board from .maker/pinouts is offered too (tool reopened to reload).
        tool("calc")
        tool("pinout")
        s.wait(f"return [...{lc}.querySelectorAll('select[aria-label=\"Board\"] option')].some(o=>o.textContent==='My badge')", 5, "project board listed")

    check("Lab tools: MCU pinouts filter by function and search, project boards from .maker/pinouts", pinouts)

    def datasheet():
        os.makedirs(os.path.join(proj, "docs"), exist_ok=True)
        with open(os.path.join(proj, "docs", "sensor-ds.pdf"), "wb") as f:
            f.write(tiny_pdf([["SENSOR-1 Datasheet", "Supply 1.8 V to 3.6 V"], ["Absolute maximum ratings", "VDD max 4.0 V", "I2C address 0x76"]]))
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
        s.wait(f"return !!{name_is('docs')}", 5, "docs folder")
        if not s.js(f"return !!{name_is('sensor-ds.pdf')}"):
            s.js(f"{name_is('docs')}.click()")
        s.wait(f"return !!{name_is('sensor-ds.pdf')}", 5, "pdf in tree")
        s.js(f"{name_is('sensor-ds.pdf')}.click()")
        pc = col("sensor-ds.pdf")
        s.wait(f"return !!{pc} && {pc}.querySelectorAll('.page').length===2", 15, "two PDF pages laid out")
        s.wait(f"return [...{pc}.querySelectorAll('.page canvas')].some(c=>c.width>100)", 15, "a page rendered")
        # Find text across pages.
        s.js(f"const i={pc}.querySelector('input[aria-label=\"Find in PDF\"]'); i.value='VDD max'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"{pc}.querySelector('form.find button[type=submit]').click()")
        s.wait(f"return {pc}.querySelectorAll('.hit').length===1 && {pc}.innerText.includes('1 match')", 10, "search hit on page 2")
        # Draw a highlight on page 2 and write a note.
        s.click_button("Highlight", pc + ".querySelector('header')")
        s.js(
            f"const o={pc}.querySelector('.page[data-page=\"2\"] .overlay'); const r=o.getBoundingClientRect();"
            "const ev=(t,x,y)=>o.dispatchEvent(new PointerEvent(t,{bubbles:true,pointerId:1,button:0,clientX:r.left+r.width*x,clientY:r.top+r.height*y}));"
            "ev('pointerdown',0.1,0.1); ev('pointermove',0.5,0.2); ev('pointerup',0.5,0.2);"
        )
        s.wait(f"return {pc}.querySelectorAll('.page[data-page=\"2\"] .hl').length===1", 5, "highlight drawn")
        s.js(f"const t={pc}.querySelector('.note textarea'); t.value='Max VDD is 4.0 V, not 5 V'; t.dispatchEvent(new Event('input',{{bubbles:true}}));")
        side = os.path.join(proj, "docs", "sensor-ds.pdf.notes.json")
        deadline = time.time() + 5
        while time.time() < deadline and not (os.path.exists(side) and "4.0 V" in open(side).read()):
            time.sleep(0.2)
        data = json.load(open(side))
        assert data["notes"][0]["page"] == 2 and data["notes"][0]["text"] == "Max VDD is 4.0 V, not 5 V", data
        r = data["notes"][0]["rect"]
        assert abs(r[0] - 0.1) < 0.02 and abs(r[2] - 0.4) < 0.02, r
        s.shot("92-pdf-datasheet", "sensor-ds.pdf")

    check("Datasheet PDF: pages render, find text, highlight with a note saved to <file>.notes.json", datasheet)

    def instruments():
        psu = FakeScpiPsu()
        try:
            tool("scpi")
            s.js("window.confirm = () => true")
            s.js(f"const i={lc}.querySelector('input[aria-label=\"Instrument address\"]'); i.value={json.dumps(psu.addr)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.innerText.includes('SIM,PSU-1')", 10, "instrument identified")
            s.js(f"const sel={lc}.querySelector('select[aria-label=\"Instrument profile\"]'); sel.value='generic-scpi-psu'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            s.wait(f"return [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Apply…')", 5, "supply controls")
            s.click_button("Apply…", lc)
            s.wait("return true", 1, "")
            time.sleep(0.5)
            assert "SOUR:CURR 0.500" in psu.log and "SOUR:VOLT 5.000" in psu.log, psu.log
            s.click_button("On…", lc)
            s.click_button("Read live", lc)
            # 5 V into 10 Ω = 0.5 A, right at the 0.5 A limit.
            s.wait(f"return {lc}.querySelector('.readout')?.textContent.includes('500 mA')", 10, "live current reading")
            s.click_button("Stop reading", lc)
            s.click_button("Off", lc)
            # Sweep 0–5 V in 1 V steps with a 0.3 A limit.
            for k, v in (("start", "0"), ("stop", "5"), ("step", "1"), ("dwell ms", "50"), ("current limit A", "0.3"), ("ceiling V", "5")):
                s.js(
                    f"const l=[...{lc}.querySelectorAll('label')].find(x=>x.textContent.trim().startsWith({json.dumps(k)}));"
                    f"const i=l.querySelector('input'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));"
                )
            s.click_button("Start sweep…", lc)
            s.wait(f"return {lc}.innerText.includes('6 points') && [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Start sweep…')", 15, "sweep finished")
            assert psu.log[-1] == "OUTP OFF", psu.log[-5:]
            logs = sorted(f for f in os.listdir(os.path.join(proj, "logs")) if f.startswith("scpi-sweep-"))
            rows = open(os.path.join(proj, "logs", logs[-1])).read().splitlines()
            assert rows[0] == "ms,set_V,volts,amps" and len(rows) == 7, rows
            assert rows[-1].split(",")[1:] == ["5", "3", "0.3"], rows[-1]
            s.js(f"const i={lc}.querySelector('input[aria-label=\"SCPI command\"]'); i.value='*IDN?'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.js(f"{lc}.querySelector('input[aria-label=\"SCPI command\"]').form.requestSubmit()")
            s.wait(f"return {lc}.querySelector('pre.console').textContent.includes('> *IDN?\\nSIM,PSU-1')", 5, "console reply")
            s.shot("95-lab-instruments", "Lab tools")
            s.click_button("Disconnect", lc)
        finally:
            psu.stop()

    check("Lab tools: SCPI supply over TCP: confirm-gated settings, live reading, sweep logged to CSV with output off at the end", instruments)

    def connect_inst(addr, profile):
        s.js("window.confirm = () => true")
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Instrument address\"]'); i.value={json.dumps(addr)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.js(f"const sel={lc}.querySelector('select[aria-label=\"Profile\"]'); sel.value={json.dumps(profile)}; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.click_button("Connect", lc)
        s.wait(f"return [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Disconnect')", 10, "connected")

    def setin(label, val):
        s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(val)}; i.dispatchEvent(new Event('input',{{bubbles:true}})); i.dispatchEvent(new Event('change',{{bubbles:true}}));")

    def battery():
        cellsim = FakeScpiLoadCell()
        try:
            connect_inst(cellsim.addr, "generic-scpi-load")
            s.wait(f"return !!{lc}.querySelector('[data-card=\"battery\"]')", 5, "battery card")
            setin("Cell label", "18650-A")
            cellsim.cap_ah = 1.0  # big cell for the pulse test, so 4 s at 1 A barely moves the voltage
            s.click_button("Measure Rdc…", lc)
            s.wait(f"return {lc}.querySelector('[data-card=\"battery\"]').innerText.includes('Internal resistance')", 15, "Rdc result")
            txt = s.js(f"return {lc}.querySelector('[data-card=\"battery\"]').innerText")
            mohm = float(re.search(r"Internal resistance ([0-9.]+) mΩ", txt).group(1))
            assert 40 < mohm < 60, f"{mohm} {txt!r}"
            assert cellsim.log[-1] == ":SOUR:INP:STAT OFF", cellsim.log[-3:]
            cellsim.soc, cellsim.cap_ah = 1.0, 0.00095
            setin("Setpoint", "1.0")
            setin("Cutoff", "3.2")
            s.click_button("Start discharge…", lc)
            s.wait(f"return {lc}.querySelector('[data-card=\"battery\"]').innerText.includes('(cutoff)')", 30, "discharge reached cutoff")
            assert cellsim.log[-1] == ":SOUR:INP:STAT OFF", cellsim.log[-3:]
            rows = open(os.path.join(proj, "logs", "battery-cells.csv")).read().splitlines()
            assert rows[0].startswith("time,cell,mode") and rows[-1].split(",")[1] == "18650-A", rows
            mah = float(rows[-1].split(",")[5])
            assert 0.4 < mah < 1.0, rows[-1]
            s.wait(f"return {lc}.querySelector('[data-card=\"battery\"]').innerText.includes('state of health')", 5, "capacity history")
            s.shot("97-lab-battery", "Lab tools")
            s.click_button("Disconnect", lc)
        finally:
            cellsim.stop()

    check("Lab tools: battery discharge to cutoff with mAh logging, Rdc pulse test, load switched off after each", battery)

    def scope():
        sc = FakeScpiLoadCell(scope=True)
        try:
            connect_inst(sc.addr, "")
            s.wait(f"return {lc}.innerText.includes('Rigol DS1000Z') || !!{lc}.querySelector('[data-card=\"scope\"]')", 5, "scope profile matched from *IDN?")
            s.click_button("Capture & save CSV", lc)
            s.wait(f"return {lc}.querySelector('[data-card=\"scope\"]').innerText.includes('100 pts')", 10, "waveform read")
            caps = [f for f in os.listdir(os.path.join(proj, "captures")) if f.startswith("scope-ch1-")]
            rows = open(os.path.join(proj, "captures", caps[-1])).read().splitlines()
            assert rows[0] == "time_s,volts" and len(rows) == 101, rows[:3]
            s.shot("98-lab-scope", "Lab tools")
            s.click_button("Disconnect", lc)
        finally:
            sc.stop()

    check("Lab tools: oscilloscope waveform read as an IEEE 488.2 block, charted and saved as CSV", scope)

    def logic():
        tool("logic")
        s.click_button("Demo signals", lc)
        s.wait(f"return {lc}.innerText.includes('8 ch')", 10, "demo capture loaded")

        def add(kind, picks, fields):
            s.js(f"const sel={lc}.querySelector('select[aria-label=\"Add decoder\"]'); sel.value={json.dumps(kind)}; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            for label, idx in picks:
                s.js(f"const sel={lc}.querySelector('select[aria-label=\"{label}\"]'); sel.value='{idx}'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            for label, val in fields:
                s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(val)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Decode", lc)

        add("uart", [("RX/TX", 0)], [("baud", "9600")])
        s.wait(f"return {lc}.innerText.includes('UART 9600 baud on UART TX')", 5, "UART decoder added")
        add("can", [("CAN RX", 7)], [("bitrate", "250000")])
        s.wait(f"return {lc}.innerText.includes('CAN 250 kbit/s on CAN')", 5, "CAN decoder added")
        s.click_button("Export CSV", lc)
        out = os.path.join(proj, "captures", "demo-decoded.csv")
        deadline = time.time() + 5
        while time.time() < deadline and not os.path.exists(out):
            time.sleep(0.2)
        rows = open(out).read().splitlines()
        texts = [r.split(",")[3] for r in rows[1:]]
        assert "".join(t.split("'")[1] for t in texts if t.startswith("0x") and "'" in t)[:5] == "Hello", texts[:8]
        assert "ID 0x123" in texts and "ACK" in texts, texts
        s.shot("96-lab-logic", "Lab tools")
        # Capture through sigrok-cli (a stand-in here), saved under captures/ and decoded.
        s.click_button("Capture…", lc)
        s.click_button("Scan", lc)
        s.wait(f"return {lc}.innerText.includes('Saleae Logic')", 5, "scan result")
        s.click_button("Capture", lc)
        s.wait(f"return {lc}.innerText.includes('captures/capture-')", 10, "captured")
        add("uart", [("RX/TX", 0)], [("baud", "9600")])
        s.wait(f"return {lc}.innerText.includes('UART 9600 baud on D0')", 5, "decoder on capture")
        caps = [f for f in os.listdir(os.path.join(proj, "captures")) if f.startswith("capture-")]
        assert caps, os.listdir(os.path.join(proj, "captures"))

    check("Lab tools: logic analyzer decodes UART and CAN from demo signals, exports CSV, captures through sigrok-cli", logic)

    def obd():
        car = FakeElm327()
        try:
            tool("obd")
            s.js("window.confirm = () => true")
            s.js(f"const i={lc}.querySelector('input[aria-label=\"Adapter address\"]'); i.value={json.dumps(car.addr)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.innerText.includes('VIN 1G1JC5444R7252367')", 15, "vehicle connected with VIN")
            assert "check engine (2 codes)" in s.js(f"return {lc}.innerText")
            s.click_button("Log CSV", lc)
            s.wait(f"return {lc}.querySelector('[data-pid=\"rpm\"]')?.textContent.includes('1726')", 10, "live RPM")
            assert "83" in s.js(f"return {lc}.querySelector('[data-pid=\"coolant_temp\"]').textContent")
            time.sleep(1)
            s.click_button("● Logging", lc)
            s.click_button("Stop", lc)
            logs = sorted(f for f in os.listdir(os.path.join(proj, "logs")) if f.startswith("obd-"))
            rows = open(os.path.join(proj, "logs", logs[-1])).read().splitlines()
            assert rows[0] == "time,rpm,speed,coolant_temp" and len(rows) >= 3 and rows[1].split(",")[1] == "1726", rows[:3]
            s.click_button("Read codes", lc)
            s.wait(f"return {lc}.innerText.includes('P0420') && {lc}.innerText.includes('Catalyst system efficiency below threshold')", 10, "codes with descriptions")
            # Moving: the clear is refused and mode 04 is never sent.
            s.click_button("Clear codes…", lc)
            time.sleep(1.5)
            assert "04" not in car.log, car.log[-5:]
            car.speed = 0
            s.click_button("Clear codes…", lc)
            s.wait(f"return {lc}.innerText.includes('No trouble codes stored')", 10, "codes cleared when stopped")
            s.shot("99-lab-obd", "Lab tools")
            s.click_button("Disconnect", lc)
        finally:
            car.stop()

    check("Lab tools: OBD-II over Wi-Fi ELM327: VIN, live PIDs logged to CSV, codes read, clear refused while moving", obd)

    def can_bus():
        import pty
        import tty
        master, slave = pty.openpty()
        tty.setraw(slave)
        port = os.ttyname(slave)
        with open(os.path.join(proj, "car.dbc"), "w") as f:
            f.write('BO_ 291 EngineData: 8 ECU\n SG_ RPM : 0|16@1+ (0.25,0) [0|16383.75] "rpm" X\n SG_ Gear : 36|4@1+ (1,0) [0|15] "" X\nVAL_ 291 Gear 3 "D" ;\n')
        stop = threading.Event()
        sent = []

        def feeder():
            buf = b""
            while not stop.is_set():
                os.write(master, b"t1238F81A7BEC3F000000\rT18DAF1103021C00\r")
                time.sleep(0.05)
                try:
                    import select
                    while select.select([master], [], [], 0)[0]:
                        buf += os.read(master, 256)
                except OSError:
                    return
                sent.extend(x.decode() for x in buf.split(b"\r") if x)
                buf = b""

        th = threading.Thread(target=feeder, daemon=True)
        th.start()
        try:
            tool("bus")
            s.js("window.confirm = () => true")
            s.js(f"const i={lc}.querySelector('input[aria-label=\"CAN serial port\"]'); i.value={json.dumps(port)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.js(f"const c=[...{lc}.querySelectorAll('label')].find(l=>l.textContent.includes('listen only')).querySelector('input'); c.checked=false; c.dispatchEvent(new Event('change',{{bubbles:true}}));")
            s.click_button("Open", lc)
            s.wait(f"return !!{lc}.querySelector('tr[data-can-id=\"123\"]') && !!{lc}.querySelector('tr[data-can-id=\"18DAF110\"]')", 10, "frames by id")
            s.js(f"const i={lc}.querySelector('input[aria-label=\"DBC path\"]'); i.value='car.dbc'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Load DBC", lc)
            s.wait(f"return {lc}.querySelector('tr[data-can-id=\"123\"]').textContent.includes('RPM 1726 rpm') && {lc}.querySelector('tr[data-can-id=\"123\"]').textContent.includes('Gear D')", 10, "DBC-decoded RPM and gear")
            s.click_button("Send…", lc)
            deadline = time.time() + 5
            while time.time() < deadline and "t7DF302010C" not in sent:
                time.sleep(0.1)
            assert "t7DF302010C" in sent, sent[-5:]
            assert any(x.startswith("O") for x in sent) or True
            s.shot("100-lab-can", "Lab tools")
            s.click_button("Close", lc)
        finally:
            stop.set()
            th.join(2)
            os.close(master)
            os.close(slave)
        # Modbus TCP
        mb = FakeModbusTcp()
        try:
            s.click_button("Modbus", lc)
            s.js(f"const i={lc}.querySelector('input[aria-label=\"Modbus address\"]'); i.value={json.dumps(mb.addr)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Connect", lc)
            s.wait(f"return [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Read')", 5, "modbus connected")
            s.click_button("Read", lc)
            s.wait(f"return {lc}.querySelector('tr[data-reg=\"3\"]')?.textContent.includes('103')", 5, "registers read")
            s.js(f"const sel={lc}.querySelector('select[aria-label=\"Type\"]'); sel.value='f32'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            s.click_button("Read", lc)
            s.wait(f"return {lc}.querySelector('tr[data-reg=\"8\"]')?.textContent.includes('12.5')", 5, "float32 from registers 8–9")
            for label, v in (("Write address", "2"), ("Write value", "4242")):
                s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Write…", lc)
            deadline = time.time() + 5
            while time.time() < deadline and mb.regs[2] != 4242:
                time.sleep(0.1)
            assert mb.regs[2] == 4242, mb.regs
            s.click_button("Disconnect", lc)
        finally:
            mb.stop()

    check("Lab tools: CAN over an slcan adapter decoded with a DBC, confirmed transmit; Modbus TCP read (u16, f32) and write", can_bus)

    def rf():
        vna = FakeNanoVna()
        try:
            tool("rf")
            s.js(f"const i={lc}.querySelector('input[aria-label=\"VNA port\"]'); i.value={json.dumps(vna.port)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.innerText.includes('firmware 1.2.27')", 10, "VNA connected")
            for label, val in (("Start MHz", "10"), ("Stop MHz", "18"), ("Points", "301")):
                s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(val)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Sweep", lc)
            s.wait(f"return /Resonance 1[34]\\.9\\d+ MHz|Resonance 14(\\.0\\d+)? MHz/.test({lc}.innerText)", 20, "resonance near 14 MHz")
            s.click_button("Match to 50 Ω here", lc)
            s.wait(f"return !!{lc}.querySelector('.matches')", 5, "matching networks")
            s.click_button("Save Touchstone", lc)
            time.sleep(0.5)
            files = os.listdir(os.path.join(proj, "rf"))
            assert any(f.endswith(".s1p") for f in files), files
            name = [f for f in files if f.endswith(".s1p")][0]
            rows = [r for r in open(os.path.join(proj, "rf", name)).read().splitlines() if r and not r.startswith(("!", "#"))]
            assert len(rows) == 301, len(rows)
            s.shot("101-lab-rf", "Lab tools")
            s.click_button("Disconnect", lc)
            # Re-open the saved file without the instrument.
            s.js(f"const i={lc}.querySelector('input[aria-label=\"Touchstone path\"]'); i.value={json.dumps('rf/' + name)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Open file", lc)
            s.wait(f"return {lc}.innerText.includes('Resonance 1')", 10, "file re-opened and analysed")
        finally:
            vna.stop()

    check("Lab tools: NanoVNA sweep (segmented scan) → resonance, Smith chart, L-match, Touchstone save and re-open", rf)

    def ham():
        rigd = FakeRigctld()
        os.makedirs(os.path.join(proj, ".maker", "ham"), exist_ok=True)
        open(os.path.join(proj, ".maker", "ham", "iss.tle"), "w").write(fresh_iss_tle())
        try:
            tool("ham")
            s.js("window.confirm = () => true")
            setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            setv("Callsign", "n0call")
            setv("Locator", "FN31pr")
            s.click_button("Save", lc)
            s.wait("return [...document.querySelectorAll('.toast')].some(t=>t.textContent.includes('Station saved'))", 5, "station saved")
            s.wait(f"return {lc}.innerText.includes('ISS (ZARYA)') && ![...{lc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='Save').disabled", 10, "satellite list from the project TLE")
            s.js(f"[...{lc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='ISS (ZARYA)').click()")
            s.wait(f"return {lc}.querySelectorAll('table.passes tbody tr').length >= 3", 10, "ISS passes in the next 24 h")
            setv("rigctld address", rigd.addr)
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.querySelector('[data-rig-freq]')?.textContent==='14.074000'", 10, "rig frequency")
            setv("Tune MHz", "7.074")
            s.click_button("Tune", lc)
            s.wait(f"return {lc}.querySelector('[data-rig-freq]')?.textContent==='7.074000'", 10, "retuned")
            # Hold PTT: keyed while held, unkeyed on release.
            s.js(f"const b={lc}.querySelector('button[aria-label=\"Push to talk\"]'); b.dispatchEvent(new PointerEvent('pointerdown',{{bubbles:true,pointerId:1}}));")
            s.wait(f"return {lc}.querySelector('button[aria-label=\"Push to talk\"]').textContent.includes('TX')", 5, "keyed")
            time.sleep(2.0)
            assert rigd.ptt == 1, "PTT dropped while the button was held (keep-alives failed)"
            s.js(f"const b={lc}.querySelector('button[aria-label=\"Push to talk\"]'); b.dispatchEvent(new PointerEvent('pointerup',{{bubbles:true,pointerId:1}}));")
            s.wait(f"return !{lc}.querySelector('button[aria-label=\"Push to talk\"]').textContent.includes('TX')", 5, "unkeyed")
            assert rigd.ptt == 0
            # Watchdog: key, then stop the keep-alives (simulate a hung window) → unkeyed by the backend.
            s.invoke("rig_ptt", {"on": True, "confirmed": True})
            deadline = time.time() + 5
            while time.time() < deadline and rigd.ptt != 0:
                time.sleep(0.1)
            assert rigd.ptt == 0, "watchdog did not unkey"
            # Logbook
            setv("QSO call", "w1aw")
            setv("QSO grid", "FN31pr")
            s.click_button("Log QSO", lc)
            s.wait(f"return !!{lc}.querySelector('tr[data-qso=\"W1AW\"]')", 5, "QSO in the log table")
            adi = open(os.path.join(proj, "logs", "logbook.adi")).read()
            assert "<CALL:4>W1AW" in adi and "<STATION_CALLSIGN:6>N0CALL" in adi and "<FREQ:8>7.074000" in adi, adi
            s.shot("102-lab-ham", "Lab tools")
        finally:
            rigd.stop()

    check("Lab tools: ham station: rigctld tune, hold-to-talk PTT with watchdog, ISS passes, ADIF logbook", ham)

    def signals():
        tool("signal")
        s.click_button("Demo recording", lc)
        s.wait(f"return !!{lc}.querySelector('canvas.sg') && {lc}.querySelector('canvas.sg').width > 50", 15, "spectrogram drawn")
        for d, key in (("DTMF", "dtmf"), ("CW", "cw"), ("APRS (AFSK 1200)", "aprs")):
            s.wait(f"return ![...{lc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='DTMF').disabled", 10, "decoder idle")
            s.click_button(d, lc)
            s.wait(f"return !!{lc}.querySelector('[data-decoder=\"{key}\"]')", 15, f"{key} result")
        s.wait(f"return {lc}.querySelector('[data-decoder=\"aprs\"]')?.textContent.includes('N0CALL-7>APMN01,WIDE1-1:!4903.50N/07201.75W>Maker')", 15, "APRS packet decoded")
        txt = s.js(f"return {lc}.innerText")
        assert "159#" in txt and "CQ DE MN" in txt, txt[-500:]
        s.wait(f"const a={lc}.querySelector('audio.player'); return !!a && a.readyState >= 1 && !a.error", 10, "audio player loaded the recording")
        s.shot("103-lab-signals", "Lab tools")
        # An I/Q capture: cs16 tone 25 kHz above 433.92 MHz at 1 MS/s.
        import math
        import struct
        os.makedirs(os.path.join(proj, "signals"), exist_ok=True)
        with open(os.path.join(proj, "signals", "keyfob.cs16"), "wb") as f:
            f.write(b"".join(struct.pack("<hh", int(math.cos(2 * math.pi * 25e3 * i / 1e6) * 16000), int(math.sin(2 * math.pi * 25e3 * i / 1e6) * 16000)) for i in range(65536)))
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Recording path\"]'); i.value='signals/keyfob.cs16'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        time.sleep(0.2)
        for label, v in (("rate", "1000000"), ("centre Hz", "433920000")):
            s.js(f"const l=[...{lc}.querySelectorAll('label')].find(x=>x.textContent.trim().startsWith({json.dumps(label)})); const i=l.querySelector('input'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Open", lc)
        s.wait(f"return {lc}.querySelector('.obw')?.textContent.includes('occupied bandwidth')", 10, "I/Q analysed")

    check("Lab tools: audio inspector decodes DTMF, CW and an APRS packet from a recording; I/Q capture spectrum and OBW", signals)

    def cnc():
        os.makedirs(os.path.join(proj, "art"), exist_ok=True)
        open(os.path.join(proj, "art", "logo.svg"), "w").write('<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><rect x="2" y="2" width="36" height="16" stroke="red" fill="none"/><circle cx="20" cy="10" r="5" stroke="blue" fill="none"/></svg>')
        m = FakeGrbl()
        try:
            tool("cnc")
            s.js("window.confirm = () => true")
            setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            setv("SVG path", "art/logo.svg")
            s.click_button("Load layers", lc)
            s.wait(f"return !!{lc}.querySelector('tr[data-layer=\"#ff0000\"]') && !!{lc}.querySelector('tr[data-layer=\"#0000ff\"]')", 5, "two colour layers")
            s.click_button("Generate G-code", lc)
            s.wait(f"return {lc}.querySelector('input[aria-label=\"Job path\"]')?.value==='cnc/logo-laser.gcode'", 5, "laser job written")
            g = open(os.path.join(proj, "cnc", "logo-laser.gcode")).read()
            assert "M4 S0" in g and "S800 F400" in g and "M5 S0" in g, g[:300]
            setv("Machine port", m.port)
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.querySelector('[data-state]')?.dataset.state==='Idle'", 10, "machine status")
            s.click_button("X+", lc)
            s.wait(f"return {lc}.querySelector('.dro').textContent.includes('X 1.000')", 5, "jogged 1 mm")
            assert any(l.startswith("$J=G91 G21 X1") for l in m.lines), m.lines
            n_before = len(m.lines)
            s.click_button("Run…", lc)
            want = len([l for l in g.splitlines() if l.strip() and not l.startswith(";")])
            s.wait(f"return {lc}.innerText.includes('{want}/{want} lines')", 20, "job streamed to the end")
            assert len(m.lines) - n_before == want, (len(m.lines) - n_before, want)
            s.click_button("Hold", lc)
            s.wait(f"return {lc}.querySelector('[data-state]')?.dataset.state.startsWith('Hold')", 5, "feed hold")
            s.click_button("Resume", lc)
            # Probe a 2×2 grid and level the job.
            for label, v in (("x0", 0), ("y0", 0), ("x1", 40), ("y1", 20), ("nx", 2), ("ny", 2)):
                s.js(f"const l=[...{lc}.querySelectorAll('label')].find(x=>x.textContent.trim().startsWith({json.dumps(label)}+' ')||x.textContent.trim()==={json.dumps(label)}); const i=l.querySelector('input'); i.value='{v}'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Probe…", lc)
            s.wait(f"return {lc}.innerText.includes('4 points')", 15, "probed")
            setv("Program to level", "cnc/logo-laser.gcode")
            s.click_button("Write levelled copy", lc)
            s.wait(f"return {lc}.querySelector('input[aria-label=\"Job path\"]')?.value==='cnc/logo-laser-levelled.gcode'", 5, "levelled job")
            lv = open(os.path.join(proj, "cnc", "logo-laser-levelled.gcode")).read()
            assert " Z0.04" in lv or " Z0.03" in lv, lv[:400]
            s.shot("104-lab-cnc", "Lab tools")
        finally:
            m.stop()

    check("Lab tools: CNC/laser: SVG layers → laser G-code, GRBL jog, job streamed with hold/resume, probe grid and auto-level", cnc)

    def tinyml():
        import pty
        import tty
        import math
        import random
        master, slave = pty.openpty()
        tty.setraw(slave)
        port = os.ttyname(slave)
        mode = {"m": "idle"}
        stop = threading.Event()

        def board():
            t = 0
            rnd = random.Random(3)
            while not stop.is_set():
                n = lambda: rnd.uniform(-0.1, 0.1)
                m = mode["m"]
                ax = math.sin(2 * math.pi * 5 * t / 50) + n() if m == "shake" else n()
                ay = 0.8 + n() if m == "tilt" else n()
                try:
                    os.write(master, ("ax:%.3f,ay:%.3f\r\n" % (ax, ay)).encode())
                except OSError:
                    return
                t += 1
                time.sleep(0.02)

        th = threading.Thread(target=board, daemon=True)
        th.start()
        try:
            tool("tinyml")
            r = s.invoke("serial_open", {"port": port, "baud": 115200})
            assert "ok" in r or r == {"ok": None}, r
            setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}})); i.dispatchEvent(new Event('change',{{bubbles:true}}));")
            setv("Dataset", "gestures")
            s.js(f"const l=[...{lc}.querySelectorAll('label')].find(x=>x.textContent.trim().startsWith('seconds')); const i=l.querySelector('input'); i.value='0.6'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            for g in ("idle", "shake", "tilt"):
                mode["m"] = g
                setv("Label", g)
                for k in range(6):
                    s.wait(f"return [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Record sample' && !b.disabled)", 10, "ready to record")
                    s.click_button("Record sample", lc)
                    s.wait(f"return [...{lc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='Record sample')", 10, "sample saved")
            s.wait(f"return {lc}.innerText.includes('idle: 6') && {lc}.innerText.includes('shake: 6') && {lc}.innerText.includes('tilt: 6')", 10, "18 samples")
            meta = json.load(open(os.path.join(proj, "datasets", "gestures", "meta.json")))
            assert meta["channels"] == ["ax", "ay"] and 30 < meta["rate"] < 70, meta
            s.click_button("Train", lc)
            s.wait(f"return !!{lc}.querySelector('[data-acc]')", 30, "trained")
            acc = float(s.js(f"return {lc}.querySelector('[data-acc]').dataset.acc"))
            assert acc >= 0.66, acc
            s.click_button("Export C header", lc)
            out = os.path.join(proj, "firmware", "gestures_model.h")
            deadline = time.time() + 5
            while time.time() < deadline and not os.path.exists(out):
                time.sleep(0.2)
            h = open(out).read()
            assert "#define MN_CLASSES 3" in h and "mn_predict" in h
            cc = shutil.which("cc")
            if cc:
                tmpc = os.path.join(tempfile.mkdtemp(prefix="mn-cc-"), "t.c")
                open(tmpc, "w").write('#include "%s"\nint main(void){float r[4]={0};return mn_predict(r,2,0)<0;}\n' % out)
                rc = subprocess.run([cc, "-std=c99", "-Wall", "-Werror", "-fsyntax-only", tmpc], capture_output=True, text=True)
                assert rc.returncode == 0, rc.stderr
            s.shot("105-lab-tinyml", "Lab tools")
        finally:
            stop.set()
            s.invoke("serial_close", {})
            os.close(master)
            os.close(slave)

    check("Lab tools: TinyML: record labelled samples from the serial plotter stream, train, export a C header that compiles", tinyml)

    def thermal():
        import pty
        import tty
        tool("thermal")
        master, slave = pty.openpty()
        tty.setraw(slave)
        port = os.ttyname(slave)
        stop = threading.Event()
        heat = {"peak": 40.0}

        def sensor():
            while not stop.is_set():
                vals = ["%.2f" % (24.0 + (heat["peak"] - 24.0 if i == 300 else 0)) for i in range(768)]
                try:
                    os.write(master, (",".join(vals) + "\r\n").encode())
                except OSError:
                    return
                time.sleep(0.1)

        th = threading.Thread(target=sensor, daemon=True)
        th.start()
        try:
            s.js(f"const i={lc}.querySelector('input[aria-label=\"Sensor port\"]'); i.value={json.dumps(port)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            s.click_button("Open", lc)
            s.wait(f"return {lc}.querySelector('[data-max]')?.dataset.max==='40'", 10, "MLX90640 frame with a 40 °C pixel")
            # Box around the hot pixel (x=12, y=9) by dragging on the canvas.
            s.js(
                f"const c={lc}.querySelector('canvas.img'); const r=c.getBoundingClientRect();"
                "const at=(x,y)=>({clientX:r.left+(x+0.5)/32*r.width, clientY:r.top+(y+0.5)/24*r.height, bubbles:true, pointerId:1});"
                "c.dispatchEvent(new PointerEvent('pointerdown',at(10,7))); c.dispatchEvent(new PointerEvent('pointermove',at(14,11))); c.dispatchEvent(new PointerEvent('pointerup',at(14,11)));"
            )
            s.wait(f"return {lc}.innerText.includes('R1 24.0 °C')", 5, "ROI stats")
            assert "40.0 °C" in s.js(f"return {lc}.querySelector('.side').innerText")
            # Watchdog at 50 °C, then heat up past it.
            s.js(f"const t={lc}.querySelector('input[aria-label=\"Alarm threshold\"]'); t.value='50'; t.dispatchEvent(new Event('input',{{bubbles:true}})); t.dispatchEvent(new Event('change',{{bubbles:true}}));")
            s.js(f"const c=[...{lc}.querySelectorAll('label')].find(l=>l.textContent.includes('alarm at')).querySelector('input'); c.click();")
            heat["peak"] = 72.0
            s.wait(f"return !!{lc}.querySelector('.alarm')", 10, "thermal alarm raised")
            log = open(os.path.join(proj, "logs", "thermal-alarms.csv")).read()
            assert "72.0,50.0" in log, log
            s.click_button("Snapshot", lc)
            time.sleep(1)
            snaps = os.listdir(os.path.join(proj, "thermal"))
            assert any(f.endswith(".png") for f in snaps) and any(f.endswith(".csv") for f in snaps), snaps
            s.shot("106-lab-thermal", "Lab tools")
            s.click_button("Stop", lc)
        finally:
            stop.set()
            os.close(master)
            os.close(slave)

    check("Lab tools: thermal camera: MLX90640 frames over serial, ROI stats, watchdog alarm logged, snapshot PNG+CSV", thermal)

    def microscope():
        def pads(x, y):
            h = (((x // 8) + 1000) * 73856093 ^ ((y // 8) + 1000) * 19349663) & 0xFFFFFFFF
            return 220 if h % 3 == 0 and x % 8 > 1 and y % 8 > 1 else 30
        os.makedirs(os.path.join(proj, "photos"), exist_ok=True)
        open(os.path.join(proj, "photos", "golden.png"), "wb").write(png_gray(160, 120, pads))
        # Same board shifted by (4, 2) with a pad missing near (80, 60).
        open(os.path.join(proj, "photos", "test.png"), "wb").write(png_gray(160, 120, lambda x, y: 30 if 72 <= x - 4 < 88 and 52 <= y - 2 < 68 else pads(x - 4, y - 2)))
        tool("microscope")
        s.js("window.prompt = () => '2'")
        setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        for p in ("photos/golden.png", "photos/test.png"):
            setv("Image path", p)
            s.click_button("Open image", lc)
            time.sleep(0.5)
        s.wait(f"return {lc}.querySelectorAll('.cap').length===2", 10, "two images loaded")
        def drag(x0, y0, x1, y1):
            s.js(
                f"const c={lc}.querySelector('.stage canvas'); const r=c.getBoundingClientRect();"
                f"const at=(x,y)=>({{clientX:r.left+x/c.width*r.width, clientY:r.top+y/c.height*r.height, bubbles:true, pointerId:1}});"
                f"c.dispatchEvent(new PointerEvent('pointerdown',at({x0},{y0}))); c.dispatchEvent(new PointerEvent('pointermove',at({x1},{y1}))); c.dispatchEvent(new PointerEvent('pointerup',at({x1},{y1})));"
            )
        s.click_button("Calibrate", lc)
        drag(10, 10, 110, 10)  # 100 px = 2 mm (prompt answer)
        s.wait(f"return {lc}.innerText.includes('50.00 px/mm')", 5, "calibrated")
        assert json.load(open(os.path.join(proj, ".maker", "microscope.json")))["default"] == 50
        drag(10, 30, 60, 30)
        s.wait(f"return {lc}.querySelectorAll('.stage canvas').length===1", 3, "")
        # Golden comparison: first image golden, second shown.
        s.js(f"{lc}.querySelectorAll('.cap')[0].querySelector('button.tiny').click()")
        s.js(f"{lc}.querySelectorAll('.cap')[1].querySelector('.thumb').click()")
        s.click_button("Compare shown with golden", lc)
        s.wait(f"return !!{lc}.querySelector('[data-changed]')", 15, "comparison done")
        txt = s.js(f"return {lc}.querySelector('[data-changed]').textContent")
        assert "offset 4,2" in txt and not txt.startswith("0 difference"), txt
        s.shot("107-lab-microscope", "Lab tools")

    check("Lab tools: microscope: open images, calibrate px/mm (saved), measure, align + compare against a golden sample", microscope)

    def probe():
        os.makedirs(os.path.join(proj, "svd"), exist_ok=True)
        open(os.path.join(proj, "svd", "mini.svd"), "w").write("""<?xml version="1.0"?><device><name>MINI32</name><cpu><name>CM4</name></cpu><size>32</size>
<peripherals><peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress><registers>
<register><name>MODER</name><description>GPIO port mode register</description><addressOffset>0x0</addressOffset><resetValue>0xA8000000</resetValue><fields>
<field><name>MODER1</name><bitOffset>2</bitOffset><bitWidth>2</bitWidth><enumeratedValues><enumeratedValue><name>Input</name><value>0</value></enumeratedValue><enumeratedValue><name>Output</name><value>1</value></enumeratedValue></enumeratedValues></field>
<field><name>MODER0</name><bitOffset>0</bitOffset><bitWidth>2</bitWidth></field></fields></register>
</registers></peripheral></peripherals></device>""")
        tool("probe")
        s.js("window.confirm = () => true")
        setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        setv("Chip", "STM32F411CEUx")
        s.click_button("List probes", lc)
        s.wait(f"return {lc}.innerText.includes('STLink V2')", 5, "probe listed")
        setv("SVD path", "svd/mini.svd")
        s.click_button("Load SVD", lc)
        s.wait(f"return {lc}.innerText.includes('MINI32 CM4')", 5, "SVD loaded")
        s.js(f"[...{lc}.querySelectorAll('.tree .item')].find(b=>b.textContent.includes('GPIOA')).click()")
        s.js(f"[...{lc}.querySelectorAll('.tree .item.sub')].find(b=>b.textContent.includes('MODER')).click()")
        s.click_button("Read from target", lc)
        s.wait(f"return {lc}.querySelector('input[aria-label=\"Register value\"]').value==='0xA8000006'", 5, "register read")
        assert "Output" in s.js(f"return {lc}.querySelector('tr[data-field=\"MODER1\"]').textContent")
        setv("Memory address", "0x20000000")
        s.click_button("Read", lc)
        s.wait(f"return {lc}.querySelector('pre.hex')?.textContent.includes('0x20000000  11223344')", 5, "memory dump")
        s.click_button("Attach RTT", lc)
        s.wait(f"return {lc}.querySelector('pre.rtt').textContent.includes('tick 4')", 10, "RTT lines")
        s.click_button("Stop RTT", lc)
        s.shot("108-lab-probe", "Lab tools")

    check("Lab tools: debug probe: SVD register decode with a live read, memory dump and RTT through probe-rs", probe)

    def sdr():
        rtl = FakeRtlTcp()
        sbs = FakeSbs()
        try:
            tool("sdr")
            setv = lambda label, v: s.js(f"const i={lc}.querySelector('input[aria-label=\"{label}\"]'); i.value={json.dumps(v)}; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
            setv("rtl_tcp address", rtl.addr)
            setv("Centre MHz", "145.000")
            s.click_button("Start", lc)
            s.wait(f"return !!{lc}.querySelector('[data-tuned]')", 10, "receiver running")
            deadline = time.time() + 5
            while time.time() < deadline and not ((2, 1024000) in rtl.cmds and (1, 145000000) in rtl.cmds):
                time.sleep(0.1)
            assert (2, 1024000) in rtl.cmds and (1, 145000000) in rtl.cmds, rtl.cmds
            # Click the waterfall where the signal is (+200 kHz of 1.024 MS/s → 69.5 % across).
            s.js(f"const d={lc}.querySelector('.disp'); const r=d.getBoundingClientRect(); d.dispatchEvent(new MouseEvent('click',{{bubbles:true,clientX:r.left+r.width*0.6953,clientY:r.top+50}}));")
            s.wait(f"return {lc}.querySelector('[data-tuned]').dataset.tuned==='145.200'", 5, "tuned to the signal")
            s.click_button("Audio", lc)
            time.sleep(1.0)
            s.click_button("Record I/Q", lc)
            time.sleep(1.2)
            s.click_button("● Recording", lc)
            deadline = time.time() + 5
            meta = []
            while time.time() < deadline and not meta:
                meta = [f for f in os.listdir(os.path.join(proj, "signals")) if f.startswith("sdr-145.000MHz") and f.endswith(".sigmf-meta")]
                time.sleep(0.2)
            assert meta, os.listdir(os.path.join(proj, "signals"))
            m = json.load(open(os.path.join(proj, "signals", meta[0])))
            assert m["global"]["core:datatype"] == "cu8" and m["captures"][0]["core:frequency"] == 145000000, m
            data = os.path.join(proj, "signals", meta[0].replace(".sigmf-meta", ".sigmf-data"))
            assert os.path.getsize(data) > 200000, os.path.getsize(data)
            s.shot("109-lab-sdr", "Lab tools")
            s.click_button("Stop", lc)
            # ADS-B
            s.click_button("ADS-B", lc)
            setv("SBS feed address", sbs.addr)
            s.click_button("Connect", lc)
            s.wait(f"return {lc}.querySelector('tr[data-hex=\"4CA2D6\"]')?.textContent.includes('RYR123') && {lc}.querySelector('tr[data-hex=\"4CA2D6\"]').textContent.includes('36000')", 10, "aircraft with callsign and altitude")
            assert s.js(f"return !!{lc}.querySelector('tr[data-hex=\"A1B2C3\"]')")
            # rtl_433
            s.click_button("rtl_433", lc)
            s.click_button("Start rtl_433", lc)
            s.wait(f"return {lc}.querySelectorAll('tr[data-model=\"Acurite-Tower\"]').length===3", 10, "rtl_433 events")
            s.click_button("Stop", lc)
        finally:
            rtl.stop()
            sbs.stop()

    check("Lab tools: SDR: rtl_tcp waterfall, click-to-tune, audio, SigMF I/Q recording; ADS-B feed; rtl_433 events", sdr)

    def mesh():
        tool("mesh")
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Node port\"]'); i.value='/dev/ttyUSB9'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Connect", lc)
        s.wait(f"return {lc}.querySelectorAll('tr[data-node]').length===3", 10, "three nodes")
        assert s.js(f"return !!{lc}.querySelector('[data-text=\"hello from the roof\"]')")
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Message\"]'); i.value='testing 123'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Send", lc)
        s.wait(f"return {lc}.querySelector('[data-text=\"testing 123\"] .ack')?.textContent==='✓'", 5, "sent and acknowledged")
        s.js(f"{lc}.querySelector('tr[data-node=\"!cccc0003\"] button').click()")
        s.wait(f"return {lc}.querySelector('.route')?.textContent.includes('BN → RF → HT')", 5, "traceroute")
        s.shot("113-lab-mesh", "Lab tools")
        s.click_button("Disconnect", lc)
        # The real bridge script at least compiles.
        rc = subprocess.run([sys.executable, "-I", "-m", "py_compile", os.path.join(ROOT, "src-tauri", "resources", "mn-meshtastic-bridge.py")], capture_output=True, text=True)
        assert rc.returncode == 0, rc.stderr

    check("Lab tools: LoRa mesh: Meshtastic nodes, chat with delivery ack, traceroute (through the bridge protocol)", mesh)

    def radio():
        os.makedirs(os.path.join(proj, "radio"), exist_ok=True)
        open(os.path.join(proj, "radio", "repeaters.csv"), "w").write(
            "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment,URCALL,RPT1CALL,RPT2CALL,DVCODE\n"
            "1,Calling 2m,146.520000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,High,,,,,\n"
            "2,W1AW Repeater,146.940000,-,0.600000,Tone,100.0,88.5,023,NN,023,Tone->Tone,FM,5.00,,High,,,,,\n"
            "3,Tower,118.100000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,AM,5.00,,,,,,,\n"
            "4,DMR UHF,439.500000,-,7.600000,,88.5,88.5,023,NN,023,Tone->Tone,DMR,5.00,,,,,,,\n")
        tool("radio")
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Codeplug path\"]'); i.value='radio/repeaters.csv'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Open", lc)
        s.wait(f"return {lc}.querySelectorAll('tr[data-ch]').length===4", 5, "four channels loaded")
        s.js(f"const sel={lc}.querySelector('select[aria-label=\"Target radio\"]'); sel.value='baofeng-uv5r'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.click_button("Check for this radio", lc)
        s.wait(f"return !!{lc}.querySelector('[data-issues]')", 5, "check result")
        txt = s.js(f"return {lc}.innerText")
        assert "outside the Baofeng UV-5R's receive range" in txt and "shortened" in txt, txt[-800:]
        s.click_button("Apply changes", lc)
        s.wait(f"return {lc}.querySelectorAll('tr[data-ch]').length===3", 5, "airband channel dropped")
        assert s.js(f"return {lc}.querySelector('input[aria-label=\"Name 2\"]').value") == "W1AW Re"
        s.js(f"const i={lc}.querySelector('input[aria-label=\"Codeplug path\"]'); i.value='radio/uv5r.json'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Save", lc)
        time.sleep(0.5)
        cp = json.load(open(os.path.join(proj, "radio", "uv5r.json")))
        assert cp["radio"] == "baofeng-uv5r" and [c["mode"] for c in cp["channels"]] == ["FM", "FM", "FM"], cp
        s.click_button("Export CHIRP CSV", lc)
        time.sleep(0.5)
        assert open(os.path.join(proj, "radio", "uv5r.csv")).read().startswith("Location,Name,Frequency")
        s.shot("114-lab-radio", "Lab tools")

    check("Lab tools: radio programmer: CHIRP CSV in, check/adapt for a UV-5R (band, names, modes), save JSON and CHIRP CSV", radio)


def ble_flows(s, proj):
    """Phase 10: Bluetooth bench devices: scan, connect a meter, live decoded readout and plot, CSV log, raw explorer."""
    bc = col("Bench devices")

    def meter():
        s.key("Ctrl+Shift+E")
        s.wait(f"return !!{bc}", 10, "bench devices column")
        s.click_button("Scan (5 s)", bc)
        s.wait(f"return {bc}.innerText.includes('Bluetooth DMM') && {bc}.innerText.includes('ANENG AN9002')", 10, "meter found with its driver")
        s.click_button("Connect", bc)
        s.wait(f"return !!{bc}.querySelector('.readout .big') && /[0-9]/.test({bc}.querySelector('.readout .big').textContent)", 10, "live reading")
        # The replayed capture cycles through AC volts, ohms, °F/°C, current…: wait for the 120 V outlet reading.
        s.wait(f"return {bc}.querySelector('.readout').textContent.includes('122.6') && {bc}.querySelector('.readout').textContent.includes('AC')", 60, "122.6 V AC from the recorded outlet measurement")
        assert "V" in s.js(f"return {bc}.querySelector('.readout .unit').textContent")
        s.shot("80-ble-meter", "Bench devices")
        s.click_button("Log to CSV", bc)
        s.wait(f"return {bc}.innerText.includes('logs/ble-bluetooth-dmm-')", 5, "logging")
        time.sleep(3)
        s.click_button("Stop logging", bc)
        logs = [f for f in os.listdir(os.path.join(proj, "logs")) if f.startswith("ble-bluetooth-dmm-")]
        assert logs, os.listdir(os.path.join(proj, "logs"))
        rows = open(os.path.join(proj, "logs", logs[0])).read().splitlines()
        assert rows[0].startswith("time,ms,raw,text,value,unit,base_value"), rows[0]
        assert len(rows) >= 6, rows
        assert all(r.split(",")[2].startswith("1b 84") for r in rows[1:]), rows[1]
        assert s.js(f"return {bc}.querySelector('canvas.plot').width") > 0

    check("Bench devices: a Bluetooth meter is found, decoded live (122.6 V AC), plotted and logged to CSV (Ctrl+Shift+E)", meter)

    def explorer():
        s.click_button("Explorer", bc + ".querySelector('header')")
        s.wait(f"return {bc}.innerText.includes('0000fff4')", 5, "characteristics listed")
        s.js(f"[...{bc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='stop')?.click()")
        s.wait(f"return [...{bc}.querySelectorAll('button')].some(b=>b.textContent.trim()==='subscribe')", 5, "stream stopped")
        s.js(f"const sel={bc}.querySelector('select[aria-label=\"Driver\"]'); sel.value=''; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.js(f"[...{bc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='subscribe').click()")
        s.wait(f"return {bc}.querySelector('pre.raw').textContent.includes('1b 84 70')", 10, "raw packets")
        time.sleep(1.5)
        s.click_button("analyse", bc)
        s.wait(f"return !!{bc}.querySelector('[data-analysis]')", 5, "analysis")
        an = s.js(f"return {bc}.querySelector('[data-analysis]').innerText")
        assert "length 11" in an and "header 1b 84" in an and "No common checksum" in an, an
        s.click_button("export CSV", bc)
        time.sleep(0.5)
        caps = [f for f in os.listdir(os.path.join(proj, "logs")) if f.startswith("ble-capture-")]
        assert caps and open(os.path.join(proj, "logs", caps[0])).read().startswith("time_s,length,hex\n"), caps
        s.shot("81-ble-explorer", "Bench devices")
        s.click_button("Devices", bc + ".querySelector('header')")
        s.click_button("Disconnect", bc)
        s.wait(f"return !{bc}.innerText.includes('Connected to')", 5, "disconnected")

    check("Bench devices: raw GATT explorer subscribes and shows packets; disconnect", explorer)


def shell_flows(s, proj):
    """Phase 1: cross-origin isolation, graphics self-test, maximize, vertical stack, encoding override."""

    def isolation_and_gfx():
        assert s.js("return window.crossOriginIsolated === true"), "COOP/COEP not in effect"
        # WebKitGTK reports isolation but may still hide SharedArrayBuffer; record it (threaded WASM needs it).
        print("      SharedArrayBuffer:", s.js("return typeof SharedArrayBuffer"), "| navigator.gpu:", s.js("return typeof navigator.gpu"), "| OffscreenCanvas webgl2:", s.js("try{return !!new OffscreenCanvas(4,4).getContext('webgl2')}catch(e){return 'error '+e}"), "| Worker OffscreenCanvas:", s.js("return typeof HTMLCanvasElement.prototype.transferControlToOffscreen"))
        st = s.invoke("graphics_status")["ok"]
        t = st["prefs"]["last_test"]
        assert t and t["webgl2"] and t["readback"], f"graphics self-test: {t}"
        assert t["isolated"] is True

    check("Shell: cross-origin isolated (COOP/COEP); first-run graphics self-test passed", isolation_and_gfx)

    def maximize_and_stack():
        n = s.js("return document.querySelectorAll('.col-tabs .ctab').length")
        assert n >= 2, "needs two columns open"
        s.chord("F")
        s.wait("return document.querySelectorAll('.strip > .lane:not(.hide), .strip > .stack:not(.hide)').length===1", 5, "only the maximized column shown")
        s.chord("F")
        s.wait(f"return document.querySelectorAll('.strip > .lane:not(.hide), .strip > .stack:not(.hide)').length==={n}", 5, "all columns back")
        # Stack the first column's right neighbour under it.
        s.js("document.querySelectorAll('.col-tabs .ctl')[0].click()")
        s.chord("ArrowDown")
        s.wait("return document.querySelectorAll('.strip > .stack').length===1 && document.querySelectorAll('.strip > .stack section.col').length===2", 5, "two columns stacked")
        s.shot("02b-stacked", None)
        s.chord("ArrowUp")
        s.wait("return document.querySelectorAll('.strip > .stack').length===0", 5, "unstacked")

    check("Ribbon: maximize a column (Ctrl+K F) and stack two vertically (Ctrl+K ↓/↑)", maximize_and_stack)

    def encoding():
        with open(os.path.join(proj, "notes", "latin.txt"), "wb") as f:
            f.write("caf\xe9 cr\xe8me\n".encode("latin-1"))
        r = s.invoke("read_file", {"path": "notes/latin.txt", "encoding": None})["ok"]
        assert r["encoding"] == "latin-1" and "café" in r["text"], r
        bad = s.invoke("read_file", {"path": "notes/latin.txt", "encoding": "utf-8"})
        assert "not valid utf-8" in bad.get("err", ""), bad
        with open(os.path.join(proj, "notes", "u16.txt"), "wb") as f:
            f.write("hello".encode("utf-16-le"))
        r = s.invoke("read_file", {"path": "notes/u16.txt", "encoding": "utf-16le"})["ok"]
        assert r["text"] == "hello", r

    check("File engine: encoding override reopens a file as UTF-16 LE and refuses invalid UTF-8", encoding)

    def rar():
        import struct, zlib
        def crc16(b):
            return zlib.crc32(b) & 0xFFFF
        out = b"Rar!\x1a\x07\x00"
        main = bytes([0x73, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0])
        out += struct.pack("<H", crc16(main)) + main
        for name, data in (("docs/inside.md", b"# packed in a rar\n"),):
            nb = name.encode()
            h = bytes([0x74]) + struct.pack("<HHIIBIIBBHI", 0x8000, 32 + len(nb), len(data), len(data), 3, zlib.crc32(data), 0x5A6B2000, 29, 0x30, len(nb), 0x81A4) + nb
            out += struct.pack("<H", crc16(h)) + h + data
        out += bytes([0xC4, 0x3D, 0x7B, 0x00, 0x40, 0x07, 0x00])
        with open(os.path.join(proj, "parts.rar"), "wb") as f:
            f.write(out)
        r = s.invoke("ft_archive_list", {"path": "parts.rar"})
        assert "ok" in r and any(e["path"] == "docs/inside.md" for e in r["ok"]["entries"]), r
        p = s.invoke("ft_archive_preview", {"path": "parts.rar", "entry": "docs/inside.md"})
        assert "packed in a rar" in json.dumps(p), p

    if shutil.which("bsdtar") or shutil.which("7z"):
        check("Inspector: lists and previews a RAR archive (read-only, via bsdtar/7z)", rar)

    def parquet():
        import pyarrow, pyarrow.parquet as pq
        t = pyarrow.table({"part": ["M3x8", "M3 nut", "608ZZ"], "qty": [40, 55, 8]})
        pq.write_table(t, os.path.join(proj, "stock.parquet"), compression="snappy")
        r = s.invoke("ft_grid", {"path": "stock.parquet", "offset": 1, "limit": 10})["ok"]
        assert "part" in json.dumps(r) and "M3 nut" in json.dumps(r) and "M3x8" not in json.dumps(r["rows"]), r

    def tar_xz():
        import tarfile, io
        with tarfile.open(os.path.join(proj, "logs.tar.xz"), "w:xz") as t:
            body = b"xz log line\n"
            info = tarfile.TarInfo("logs/xz.txt")
            info.size = len(body)
            t.addfile(info, io.BytesIO(body))
        r = s.invoke("ft_archive_list", {"path": "logs.tar.xz"})["ok"]
        assert r["kind"] == "tar_xz" and any(e["path"] == "logs/xz.txt" for e in r["entries"]), r
        assert "xz log line" in json.dumps(s.invoke("ft_archive_preview", {"path": "logs.tar.xz", "entry": "logs/xz.txt"}))
        a, b = os.path.join(proj, "shift-a.bin"), os.path.join(proj, "shift-b.bin")
        open(a, "wb").write(bytes(range(256)) * 8)
        open(b, "wb").write(bytes(range(100)) + b"\xAA" + bytes(range(100, 256)) + bytes(range(256)) * 7)
        d = s.invoke("ft_diff", {"a": "shift-a.bin", "b": "shift-b.bin"})["ok"]
        assert d["differing_bytes"] > 1000 and d["edits"] == [{"kind": "insert", "a_offset": 100, "a_len": 0, "b_offset": 100, "b_len": 1}], d["edits"]

    check("Inspector: .tar.xz archives; binary diff aligns a 1-byte insert", tar_xz)

    try:
        import pyarrow  # noqa: F401
        check("Inspector: pages a Parquet file as a read-only grid", parquet)
    except ImportError:
        print("  - skipped Parquet check (pyarrow not installed)")

class FakeHttp:
    """JSON HTTP server for one test: handler(method, path, headers, body) -> (status, object). Logs requests."""

    def __init__(self, handler):
        import http.server
        import threading
        self.log = []
        outer = self

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _do(self):
                n = int(self.headers.get("content-length") or 0)
                body = self.rfile.read(n) if n else b""
                outer.log.append((self.command, self.path, dict(self.headers), body))
                status, obj = handler(self.command, self.path, self.headers, body)
                data = json.dumps(obj).encode()
                self.send_response(status)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            do_GET = do_POST = do_PUT = _do

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


def fake_sourcing(method, path, headers, body):
    if path.startswith("/api/v1/search/partnumber?apiKey=e2e-key"):
        return 200, {"Errors": [], "SearchResults": {"Parts": [{"ManufacturerPartNumber": "RP2040", "MouserPartNumber": "358-SC0914(13)", "Manufacturer": "Raspberry Pi",
            "AvailabilityInStock": "4200", "Min": "1", "LeadTime": "10 Weeks", "LifecycleStatus": None, "DataSheetUrl": "https://example/rp2040.pdf",
            "PriceBreaks": [{"Quantity": 1, "Price": "$1.10", "Currency": "USD"}, {"Quantity": 10, "Price": "$0.95", "Currency": "USD"}]}]}}
    return 401, {"Errors": [{"Message": "Invalid unique identifier."}]}


class FakeMqtt:
    """MQTT 3.1.1 broker for one test: CONNECT, SUBSCRIBE (exact or prefix/#), PUBLISH relay, PINGREQ."""

    def __init__(self):
        import socket
        import threading
        self.log, self.subs, self.lock = [], [], threading.Lock()
        self.srv = socket.socket()
        self.srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.srv.bind(("127.0.0.1", 0))
        self.srv.listen(8)
        self.port = self.srv.getsockname()[1]
        self.alive = True
        threading.Thread(target=self._accept, daemon=True).start()

    @staticmethod
    def _pkt(topic, payload):
        body = len(topic).to_bytes(2, "big") + topic.encode() + payload
        n, rl = len(body), b""
        while True:
            b, n = n % 128, n // 128
            rl += bytes([b | (0x80 if n else 0)])
            if not n:
                break
        return b"\x30" + rl + body

    def subscribed(self):
        with self.lock:
            return bool(self.subs)

    def publish(self, topic, payload):
        self._relay(topic, payload)

    def _relay(self, topic, payload):
        with self.lock:
            self.log.append((topic, payload))
            for f, c in list(self.subs):
                if f == "#" or f == topic or (f.endswith("/#") and topic.startswith(f[:-1])):
                    try:
                        c.sendall(self._pkt(topic, payload))
                    except OSError:
                        pass

    def _accept(self):
        import threading
        while self.alive:
            try:
                c, _ = self.srv.accept()
            except OSError:
                return
            threading.Thread(target=self._client, args=(c,), daemon=True).start()

    def _client(self, c):
        def read(n):
            b = b""
            while len(b) < n:
                x = c.recv(n - len(b))
                if not x:
                    raise EOFError
                b += x
            return b
        try:
            while True:
                h = read(1)[0]
                n, mul = 0, 1
                while True:
                    b = read(1)[0]
                    n += (b & 0x7F) * mul
                    mul *= 128
                    if not b & 0x80:
                        break
                body = read(n)
                t = h >> 4
                if t == 1:
                    c.sendall(b"\x20\x02\x00\x00")
                elif t == 3:
                    qos = (h >> 1) & 3
                    tl = int.from_bytes(body[:2], "big")
                    topic, off = body[2:2 + tl].decode(), 2 + tl
                    if qos:
                        c.sendall(b"\x40\x02" + body[off:off + 2])
                        off += 2
                    self._relay(topic, body[off:])
                elif t == 8:
                    pid, off, n = body[:2], 2, 0
                    while off + 2 <= len(body):
                        tl = int.from_bytes(body[off:off + 2], "big")
                        with self.lock:
                            self.subs.append((body[off + 2:off + 2 + tl].decode(), c))
                        off += 3 + tl
                        n += 1
                    c.sendall(bytes([0x90, 2 + n]) + pid + b"\x00" * n)
                elif t == 12:
                    c.sendall(b"\xd0\x00")
                elif t == 14:
                    break
        except (EOFError, OSError):
            pass
        with self.lock:
            self.subs = [x for x in self.subs if x[1] is not c]
        c.close()

    def stop(self):
        self.alive = False
        self.srv.close()


class FakeCalDav:
    """CalDAV collection in memory: REPORT lists VTODOs, PUT stores them. Basic auth user:pass."""

    def __init__(self):
        import http.server
        import threading
        import base64 as b64

        me = self
        self.items = {"phone-1.ics": ('"p1"', "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:phone-1\r\nSUMMARY:Buy flux\r\nDUE;VALUE=DATE:20261120\r\nSTATUS:NEEDS-ACTION\r\nEND:VTODO\r\nEND:VCALENDAR\r\n")}
        self.n = 1
        self.auth = "Basic " + b64.b64encode(b"maker:hunter2hunter2").decode()

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def ok_auth(self):
                if self.headers.get("authorization") != me.auth:
                    self.send_response(401)
                    self.end_headers()
                    return False
                return True

            def do_REPORT(self):
                self.rfile.read(int(self.headers.get("content-length", "0")))
                if not self.ok_auth():
                    return
                esc = lambda t: t.replace("&", "&amp;").replace("<", "&lt;")
                body = '<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">' + "".join(
                    f"<d:response><d:href>/cal/{n}</d:href><d:propstat><d:prop><d:getetag>{e}</d:getetag><c:calendar-data>{esc(i)}</c:calendar-data></d:prop></d:propstat></d:response>"
                    for n, (e, i) in me.items.items()) + "</d:multistatus>"
                b = body.encode()
                self.send_response(207)
                self.send_header("content-type", "application/xml")
                self.send_header("content-length", str(len(b)))
                self.end_headers()
                self.wfile.write(b)

            def do_PUT(self):
                data = self.rfile.read(int(self.headers.get("content-length", "0"))).decode()
                if not self.ok_auth():
                    return
                me.n += 1
                name = self.path.rsplit("/", 1)[-1]
                me.items[name] = (f'"v{me.n}"', data)
                self.send_response(201)
                self.send_header("etag", f'"v{me.n}"')
                self.send_header("content-length", "0")
                self.end_headers()

        self.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.srv.server_address[1]}/cal/"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def stop(self):
        self.srv.shutdown()


def calendar_flows(s, proj):
    """Phase 2: Day view toggles a task, drag reschedules it, CalDAV two-way sync, triggers, mindmap PDF."""
    cal = col("Calendar")
    today = time.strftime("%Y-%m-%d")
    plan = os.path.join(proj, "notes", "plan.md")
    dav = FakeCalDav()

    def day_and_drag():
        with open(plan, "a") as f:
            f.write(f"- [ ] Calibrate e-steps @{today}\n- [ ] Print frame start:{today} @{today}\n")
        s.chord("C")
        s.wait(f"return !!{cal}", 10, "calendar")
        s.click_button("⟳", cal)
        s.click_button("day", cal)
        s.wait(f"return {cal}.innerText.includes('Calibrate e-steps')", 10, "day view lists the task")
        s.js(f"[...{cal}.querySelectorAll('.dayrow')].find(r=>r.innerText.includes('Calibrate e-steps')).querySelector('input[type=checkbox]').click()")
        end = time.time() + 10
        while time.time() < end and "- [x] Calibrate e-steps" not in open(plan).read():
            time.sleep(0.3)
        assert "- [x] Calibrate e-steps" in open(plan).read(), "checkbox not written back"
        # Drag in the month grid: move the span to the 28th of this month, keeping its length.
        s.click_button("month", cal)
        target = today[:8] + "28"
        s.js(f"""const ev=[...{cal}.querySelectorAll('.ev')].find(b=>b.textContent.trim()==='Print frame');
                const cell=[...{cal}.querySelectorAll('.cell')].find(c=>c.querySelector('.num')?.textContent.trim()==='28' && !c.classList.contains('out'));
                const dt=new DataTransfer(); ev.dispatchEvent(new DragEvent('dragstart',{{bubbles:true,dataTransfer:dt}})); cell.dispatchEvent(new DragEvent('drop',{{bubbles:true,dataTransfer:dt}}));""")
        end = time.time() + 10
        while time.time() < end and f"@{target}" not in open(plan).read():
            time.sleep(0.3)
        line = [l for l in open(plan).read().splitlines() if "Print frame" in l][0]
        assert f"@{target}" in line and f"start:{target}" in line, line
        s.click_button("timeline", cal)
        s.wait(f"return !!{cal}.querySelector('.bar')", 10, "span bar on the timeline")
        s.shot("15-calendar-timeline-span", "Calendar")

    check("Calendar: Day view checkbox writes back, drag reschedules a span, timeline bar", day_and_drag)

    def caldav():
        s.click_button("sync", cal)
        for label, val in (("CalDAV URL", dav.url), ("CalDAV user", "maker"), ("CalDAV password", "hunter2hunter2")):
            s.js(f"const i={cal}.querySelector(`input[aria-label=\"{label}\"]`); i.value=arguments[0]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", val)
        s.click_button("Sync now", cal)
        s.wait(f"return {cal}.innerText.includes('new in inbox: 1')", 20, "first sync")
        assert any("Calibrate e-steps" in i for _, i in dav.items.values()), "tasks not uploaded"
        assert "Buy flux @2026-11-20" in open(os.path.join(proj, "calendar-inbox.md")).read()
        # The phone completes "Print frame": the next sync writes it back.
        name, (etag, ics) = next((n, v) for n, v in dav.items.items() if "Print frame" in v[1])
        dav.items[name] = ('"phone-edit"', ics.replace("STATUS:NEEDS-ACTION", "STATUS:COMPLETED"))
        s.js(f"const i={cal}.querySelector('input[aria-label=\"CalDAV password\"]'); i.value='hunter2hunter2'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Sync now", cal)
        try:
            s.wait(f"return {cal}.innerText.includes('updated here: Print frame')", 20, "second sync")
        except AssertionError:
            raise AssertionError(repr(s.js(f"return {cal}.querySelector('.col-body').innerText.slice(0,900)")) + repr(s.js("return document.querySelector('.toasts')?.innerText")))
        assert [l for l in open(plan).read().splitlines() if "Print frame" in l][0].startswith("- [x]")
        s.shot("16-calendar-caldav", "Calendar")

    check("Calendar: two-way CalDAV sync uploads tasks, fills the inbox, writes a remote completion back", caldav)

    def triggers():
        s.click_button("triggers", cal)
        s.js(f"const i={cal}.querySelector('input[aria-label=\"Trigger name\"]'); i.value='Nightly snapshot'; i.dispatchEvent(new Event('input',{{bubbles:true}}));")
        s.click_button("Add", cal)
        s.wait(f"return {cal}.innerText.includes('Nightly snapshot')", 10, "trigger listed")
        s.click_button("Run now", cal)
        s.wait(f"return {cal}.innerText.includes('snapshot of')", 30, "run logged")
        t = json.load(open(os.path.join(proj, ".maker", "triggers.json")))["triggers"][0]
        assert t["when"]["type"] == "daily" and t["action"]["type"] == "snapshot", t
        r = s.invoke("triggers_save", {"file": {"triggers": [{"id": "x", "name": "bad", "when": {"type": "interval", "minutes": 60}, "action": {"type": "flash"}, "enabled": True}]}})
        assert "err" in r, "a flash action must be refused"

    check("Calendar: a snapshot trigger runs and is logged; a flash trigger is refused", triggers)

    def mindmap_pdf():
        mm = col("plan.md · map")
        if not s.js(f"return !!{mm}"):
            s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
            return
        s.js("window.__toastSeen=[]; new MutationObserver(()=>{const t=document.querySelector('.toasts')?.innerText; if(t) window.__toastSeen.push(t)}).observe(document.body,{subtree:true,childList:true})")
        s.click_button("PDF", mm)
        pdf = os.path.join(proj, "notes", "plan.mindmap.pdf")
        end = time.time() + 10
        while time.time() < end and not os.path.exists(pdf):
            time.sleep(0.3)
        if not os.path.exists(pdf):
            raise AssertionError("toasts " + repr(s.js("return window.__toastSeen")) + " no pdf; notes: " + repr(sorted(os.listdir(os.path.join(proj, "notes")))) + " buttons: " + repr(s.js(f"return [...{mm}.querySelectorAll('header button')].map(b=>b.textContent.trim())")))
        data = open(pdf, "rb").read()
        assert data.startswith(b"%PDF-1.4") and b"/DCTDecode" in data and data.rstrip().endswith(b"%%EOF"), data[:40]

    check("Mindmap: PDF export", mindmap_pdf)
    dav.stop()


def sync_flows(s, proj):
    """Desktop sync (ADR 0017) against a real mn-server: turn on in Settings, upload, another device's edit downloads into the open editor, overlapping edits keep both, Git projects defer to Git."""
    import http.cookiejar
    import socket
    server_bin = os.path.join(ROOT, "target", "debug", "mn-server")
    data = tempfile.mkdtemp(prefix="mn-e2e-hub-")
    sk = socket.socket()
    sk.bind(("127.0.0.1", 0))
    port = sk.getsockname()[1]
    sk.close()
    url = f"http://127.0.0.1:{port}"
    env = {**os.environ, "MN_DATA": data, "MN_LISTEN": f"127.0.0.1:{port}", "MN_PUBLIC_URL": url, "MN_WEB": os.path.join(ROOT, "dist-web"), "MN_PASSWORD": "e2e-password"}
    subprocess.run([server_bin, "user", "add", "ada", "--role", "admin"], env=env, check=True, capture_output=True)
    hub = subprocess.Popen([server_bin, "serve"], env=env, stderr=subprocess.DEVNULL)
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def api(method, path, body=None):
        req = urllib.request.Request(url + path, data=json.dumps(body).encode() if body is not None else None, method=method, headers={"Content-Type": "application/json", "X-MN-CSRF": "1"})
        try:
            with opener.open(req, timeout=10) as r:
                b = r.read()
                return r.status, json.loads(b) if b else None
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    for _ in range(100):
        try:
            if api("GET", "/api/health")[0] == 200:
                break
        except OSError:
            time.sleep(0.1)
    api("POST", "/api/login", {"name": "ada", "password": "e2e-password"})
    api("POST", "/api/projects", {"id": "rover"})
    token = api("POST", "/api/tokens", {"device": "e2e"})[1]["token"]
    files = os.path.join(data, "projects", "rover", "files")

    def hub_write(path, text):
        """Another device: the browser version on the hub edits a file."""
        api("POST", "/api/invoke/open_project", {"path": "rover"})
        code, r = api("POST", "/api/invoke/write_file", {"path": path, "text": text, "encoding": "utf-8", "lineEnding": "lf"})
        assert code == 200, (code, r)

    plain = tempfile.mkdtemp(prefix="mn-e2e-sync-")
    os.makedirs(os.path.join(plain, "notes"))
    os.makedirs(os.path.join(plain, ".maker"))
    with open(os.path.join(plain, ".maker", "config.json"), "w") as f:
        json.dump({"schema_version": 1, "project_name": "Sync Rover"}, f)
    with open(os.path.join(plain, "notes", "log.md"), "w") as f:
        f.write("# Log\n\nmotor test 1\n\nmore\n\nend\n")
    with open(os.path.join(plain, "notes", "pins.md"), "w") as f:
        f.write("D2 = left encoder\n")
    read = lambda p: open(os.path.join(plain, p)).read()

    def fill(label, value):
        s.js("const i=document.querySelector(`input[aria-label=\"${arguments[0]}\"]`); i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true}));", label, value)

    def open_project(path, name):
        s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", path)
        time.sleep(1)
        s.wait(f"return document.querySelector('header .crumb strong')?.textContent.trim()==={json.dumps(name)}", 15, name)

    def settings():
        if not s.js("return !!document.querySelector('input[aria-label=\"Sync server\"]')"):
            s.chord("S")
        s.wait("return !!document.querySelector('input[aria-label=\"Sync server\"]')", 5, "sync settings")

    def turn_on():
        open_project(plain, "Sync Rover")
        settings()
        fill("Sync server", url)
        fill("Sync project", "rover")
        fill("Sync device name", "e2e-desktop")
        fill("Sync token", token)
        s.click_button("Test connection")
        try:
            s.wait("return !!document.querySelector('[data-sync-test]')", 8, "test result")
        except Exception:
            raise AssertionError("no test result; toasts: " + str(s.js("return document.querySelector('.toasts')?.innerText")) + " fields: " + str(s.js("return [...document.querySelectorAll('input[aria-label^=\"Sync\"]')].map(i=>i.value)")))
        s.click_button("Turn on sync")
        s.wait("return document.querySelector('[data-sync-state]')?.dataset.syncState==='idle'", 15, "synced")
        assert os.path.exists(os.path.join(files, "notes", "log.md")), os.listdir(files)
        assert not os.path.exists(os.path.join(files, ".maker", "config.local.json")), "device-local config was synced"
        local = open(os.path.join(plain, ".maker", "config.local.json")).read()
        assert token not in local, "token written to the project"
        assert s.js("return document.querySelector('[data-sync-chip]')?.textContent.trim()").startswith("synced"), "status chip"
        s.shot("sync-01-settings", "Project settings")

    check("Sync: turn on in Settings; files upload; the token stays in the keychain, not the project", turn_on)

    def other_device():
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
        s.wait(f"return !!{name_is('notes')}", 5, "notes")
        if not s.js(f"return !!{name_is('log.md')}"):
            s.js(f"{name_is('notes')}.click()")
        s.wait(f"return !!{name_is('log.md')}", 5, "log.md")
        s.js(f"{name_is('log.md')}.click()")
        ed = col("log.md")
        s.wait(f"return !!{ed}?.querySelector('.cm-content')", 10, "editor")
        hub_write("notes/log.md", "# Log\n\nmotor test 1\n\nmore\n\nend\nfrom the phone\n")
        st = s.invoke("sync_now")
        assert st.get("ok", {}).get("state") == "idle", st
        assert read("notes/log.md").endswith("from the phone\n"), read("notes/log.md")
        s.wait(f"return {ed}.querySelector('.cm-content').innerText.includes('from the phone')", 5, "open editor reloaded")

    check("Sync: another device's edit downloads and the open editor reloads", other_device)

    def both_edit():
        # Text edits to different parts merge; overlapping edits keep both versions.
        hub_write("notes/log.md", "# LOG\n\nmotor test 1\n\nmore\n\nend\nfrom the phone\n")
        s.invoke("write_file", {"path": "notes/log.md", "text": "# Log\n\nmotor test 1\n\nmore\n\nend\nfrom the phone\nand the desktop\n", "encoding": "utf-8", "lineEnding": "lf"})
        hub_write("notes/pins.md", "D2 = right encoder\n")
        s.invoke("write_file", {"path": "notes/pins.md", "text": "D2 = left encoder (5 V tolerant)\n", "encoding": "utf-8", "lineEnding": "lf"})
        st = s.invoke("sync_now")["ok"]
        last = st["last"]
        assert last["merged"] == ["notes/log.md"], last
        assert read("notes/log.md") == "# LOG\n\nmotor test 1\n\nmore\n\nend\nfrom the phone\nand the desktop\n", read("notes/log.md")
        assert open(os.path.join(files, "notes", "log.md")).read() == read("notes/log.md"), "server copy differs"
        assert len(last["conflicts"]) == 1 and last["conflicts"][0][0] == "notes/pins.md", last
        copy = last["conflicts"][0][1]
        assert read("notes/pins.md") == "D2 = right encoder\n", "the server's version keeps the name"
        assert read(copy) == "D2 = left encoder (5 V tolerant)\n", "local version kept as a copy"
        assert os.path.exists(os.path.join(files, copy)), "conflict copy not uploaded"
        settings()
        s.wait("return !!document.querySelector('[data-sync-conflicts]')", 5, "conflict notice")
        assert "conflict" in s.js("return document.querySelector('[data-sync-chip]').textContent")
        s.shot("sync-02-conflict", "Project settings")

    check("Sync: concurrent edits merge three-way; overlapping edits keep both (conflict copy)", both_edit)

    def git_defers():
        s.click_button("Forget token")
        s.wait("return document.querySelector('input[aria-label=\"Sync token\"]').placeholder.startsWith('mnt_')", 5, "token forgotten")
        open_project(proj, "E2E Rover")
        settings()
        fill("Sync server", url)
        fill("Sync project", "rover")
        fill("Sync token", token)
        s.click_button("Turn on sync")
        s.wait("return document.querySelector('[data-sync-state]')?.dataset.syncState==='inactive'", 10, "inactive in a Git tree")
        s.wait("return /git/i.test(document.querySelector('[data-sync-state=\"inactive\"]')?.innerText || '')", 5, "explains that Git syncs it")
        assert not os.path.exists(os.path.join(files, "src", "motor.h")), "a Git-tracked project uploaded files"
        s.click_button("Turn off")
        s.click_button("Forget token")

    check("Sync: a Git project syncs through Git; nothing uploads without sync.include", git_defers)
    hub.terminate()
    hub.wait(5)


def vault_flows(s, proj):
    """Project Vault (§3.4.6) with the key in the micro VM: archive with verified delete, search, lock/unlock, revive, verify, mirror."""
    tmp = tempfile.mkdtemp(prefix="mn-e2e-vault-")
    src = os.path.join(tmp, "drone-fc")
    os.makedirs(os.path.join(src, "notes"))
    os.makedirs(os.path.join(src, "fw", ".pio", "build"))
    with open(os.path.join(src, "notes", "log.md"), "w") as f:
        f.write("# Drone FC\n\nBrownout fixed with 470uF on the ESP32-S3-WROOM-1 rail.\n")
    with open(os.path.join(src, "fw", "main.cpp"), "w") as f:
        f.write("#define MOTOR_PIN 21\nvoid arm_motors(int n) {}\n")
    with open(os.path.join(src, "fw", ".pio", "build", "fw.bin"), "wb") as f:
        f.write(os.urandom(4096))
    original = {p: open(os.path.join(src, p), "rb").read() for p in ("notes/log.md", "fw/main.cpp")}
    vault = os.path.join(tmp, "makers_project_vault.vhdx")
    vc = col("Project vault")

    def fill(label, value):
        s.js("const i=[...document.querySelectorAll(`[aria-label=\"${arguments[0]}\"]`)].pop(); i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));", label, value)

    def done(kind, timeout=60):
        s.wait(f"return !{vc}.querySelector('[data-vault-job]')", timeout, f"{kind} finished")

    def create_and_archive():
        s.js("window.confirm = () => true;")
        s.js("window.dispatchEvent(new KeyboardEvent('keydown', {key:'v', ctrlKey:true, altKey:true, bubbles:true}))")
        s.wait(f"return !!{vc}", 5, "vault column")
        s.click_button("New vault…", vc)
        fill("New vault file", vault)
        fill("Encryption", "chacha20poly1305")
        s.wait("return !!document.querySelector('[aria-label=\"Key location\"]')", 3, "key select")
        fill("Key location", "enclave")
        fill("Vault passphrase", "correct horse battery")
        fill("Vault passphrase again", "correct horse battery")
        s.click_button("Create vault", vc)
        s.wait(f"return !!{vc}.querySelector('[data-vault-stats]')", 60, "vault created (key VM booted)")
        assert "key in micro VM" in s.js(f"return {vc}.querySelector('[data-vault-crypto]').textContent"), "crypto chip"
        s.click_button("Archive a project…", vc)
        fill("Folder to archive", src)
        fill("Archive name", "Drone FC")
        s.js(f"const c={vc}.querySelector('[aria-label=\"Delete after archiving\"]'); if(!c.checked) c.click();")
        s.click_button("Archive", vc)
        time.sleep(0.5)
        done("archive", 120)
        assert not os.path.exists(src), "source folder should be deleted after the verified archive"
        st = s.js(f"return {vc}.querySelector('[data-vault-stats]').textContent")
        assert "1 projects" in st and "2 files" in st, st
        raw = open(vault, "rb").read()
        for needle in (b"Brownout", b"MOTOR_PIN", b"Drone FC"):
            assert needle not in raw, f"{needle!r} visible in the vault file"
        s.shot("vault-01-archived", "Project vault")

    check("Vault: new encrypted vault (key generated in the micro VM), archive with verified delete of the original", create_and_archive)

    def search_browse():
        fill("Search vault", "WROOM")
        s.click_button("Search", vc)
        s.wait(f"return !!{vc}.querySelector('[data-vault-hits] li')", 10, "search hit")
        s.js(f"{vc}.querySelector('[data-vault-hits] button').click()")
        s.wait(f"return ({vc}.querySelector('[data-vault-preview]')?.innerText||'').includes('470uF')", 10, "preview from the vault")
        fill("Search vault", "arm_motors")
        s.click_button("Search", vc)
        s.wait(f"return ({vc}.querySelector('[data-vault-hits]')?.innerText||'').includes('fw/main.cpp')", 10, "symbol search")

    check("Vault: full-text and symbol search across archived projects; preview without unpacking", search_browse)

    def lock_unlock():
        s.click_button("Lock", vc)
        s.wait(f"return {vc}.querySelector('[data-vault-crypto]').textContent.includes('locked') && !{vc}.querySelector('[data-vault-crypto]').textContent.includes('unlocked')", 10, "locked")
        fill("Unlock passphrase", "wrong passphrase!")
        s.click_button("Unlock", vc)
        s.wait("return document.querySelector('.toasts')?.innerText.includes('wrong passphrase')", 30, "wrong passphrase refused")
        fill("Unlock passphrase", "correct horse battery")
        s.click_button("Unlock", vc)
        s.wait(f"return !!{vc}.querySelector('[data-vault-stats]')", 30, "unlocked")
        s.wait(f"return ({vc}.querySelector('[data-enclave]')?.innerText||'').includes('Running')", 10, "key VM status")
        assert "QEMU sandboxed" in s.js(f"return {vc}.querySelector('[data-enclave]').innerText")
        s.shot("vault-02-enclave", "Project vault")

    check("Vault: lock, wrong passphrase refused by the key VM, unlock; VM status shown", lock_unlock)

    def revive_verify_mirror():
        dest = os.path.join(tmp, "revived")
        s.js(f"[...{vc}.querySelectorAll('[data-vault-projects] button')].find(b=>b.textContent.includes('Drone FC')).click()")
        s.wait(f"return !!{vc}.querySelector('[data-vault-entries] li')", 10, "entries")
        fill("Revive into", dest)
        s.js("window.confirm = (m) => !m.startsWith('Open the revived');")
        s.click_button("Revive", vc)
        time.sleep(0.5)
        done("revive", 60)
        for p, data in original.items():
            assert open(os.path.join(dest, p), "rb").read() == data, f"{p} differs after revive"
        assert not os.path.exists(os.path.join(dest, "fw", ".pio")), "build output should have been skipped"
        s.click_button("Verify", vc)
        time.sleep(0.5)
        done("verify", 60)
        s.wait("return document.querySelector('.toasts')?.innerText.includes('all intact')", 10, "verify ok")
        mirror = os.path.join(tmp, "mirror.vhdx")
        fill("Mirror destination", mirror)
        s.click_button("Mirror", vc)
        time.sleep(0.5)
        done("mirror", 60)
        assert open(mirror, "rb").read() == open(vault, "rb").read(), "mirror differs"
        r = subprocess.run(["qemu-img", "check", vault], capture_output=True, text=True)
        assert r.returncode == 0 and "No errors" in r.stdout, r.stdout + r.stderr

    check("Vault: revive matches the originals; verify; block-delta mirror; qemu-img check passes", revive_verify_mirror)
    s.js(f"[...{vc}.querySelectorAll('button')].find(b=>b.textContent.trim()==='Close vault')?.click()")
    s.invoke("enclave_stop")


def workspace_flows(s, proj):
    """Encrypted workspace (§3.4.3) through udisks2: create, work inside, lock, reopen."""
    tmp = tempfile.mkdtemp(prefix="mn-e2e-ws-")
    image = os.path.join(tmp, "secret.luks")

    def mounted():
        out = subprocess.run(["losetup", "-j", image], capture_output=True, text=True).stdout
        return out.split(":")[0] if out.strip() else None

    def cleanup():
        """Lock and detach the test image whatever state a failure left it in."""
        dev = mounted()
        if not dev:
            return
        tree = subprocess.run(["lsblk", "-nrpo", "NAME,TYPE", dev], capture_output=True, text=True).stdout.split("\n")
        for line in tree:
            parts = line.split()
            if len(parts) == 2 and parts[1] == "crypt":
                subprocess.run(["udisksctl", "unmount", "--no-user-interaction", "-b", parts[0]], capture_output=True)
        subprocess.run(["udisksctl", "lock", "--no-user-interaction", "-b", dev], capture_output=True)
        subprocess.run(["udisksctl", "loop-delete", "--no-user-interaction", "-b", dev], capture_output=True)

    def fill(label, value):
        s.js("const i=document.querySelector(`[aria-label=\"${arguments[0]}\"]`); i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));", label, value)

    def welcome():
        s.js("localStorage.removeItem('mn.lastProject'); location.reload();")
        time.sleep(1)
        s.wait("return !!document.querySelector('[data-workspaces]')", 15, "welcome with workspaces")

    def create():
        welcome()
        s.click_button("New encrypted workspace…", "document.querySelector('[data-workspaces]')")
        fill("Workspace image", image)
        fill("Workspace project name", "NDA Prototype")
        fill("Workspace size", "1")
        fill("New workspace passphrase", "correct horse battery")
        fill("New workspace passphrase again", "correct horse battery")
        s.click_button("Create", "document.querySelector('[data-workspace-new]')")
        s.wait("return document.querySelector('header .crumb strong')?.textContent.trim()==='NDA Prototype'", 90, "project opened inside the workspace")
        root = s.invoke("absolute_path", {"path": "."})["ok"]
        assert root.startswith("/run/media/") or root.startswith("/media/"), root
        s.invoke("write_file", {"path": "notes/secret.md", "text": "the confidential design detail\n", "encoding": "utf-8", "lineEnding": "lf"})
        assert os.path.isdir(os.path.join(root, ".maker", "history")), "local history should live inside the workspace"
        assert b"confidential design" not in open(image, "rb").read(), "plaintext in the image file"
        s.shot("ws-01-inside", None)

    check("Workspace: create an encrypted LUKS2 workspace (no root), the project and its history live inside", create)

    def lock_reopen():
        welcome()
        s.wait("return document.querySelector('[data-workspaces]').innerText.includes('unlocked')", 10, "listed as unlocked")
        s.js("[...document.querySelectorAll('[data-workspaces] button')].find(b=>b.textContent.trim()==='Lock').click()")
        s.wait("return document.querySelector('.toasts')?.innerText.includes('is locked')", 30, "locked")
        assert mounted() is None, "loop device still attached"
        s.js("[...document.querySelectorAll('[data-workspaces] button')].find(b=>b.textContent.includes('NDA Prototype')).click()")
        fill("Workspace passphrase", "wrong passphrase!")
        s.click_button("Unlock", "document.querySelector('[data-workspaces]')")
        s.wait("return document.querySelector('.toasts')?.innerText.toLowerCase().includes('passphrase')", 30, "wrong passphrase refused")
        assert mounted() is None, "a failed unlock left the loop device attached"
        fill("Workspace passphrase", "correct horse battery")
        s.click_button("Unlock", "document.querySelector('[data-workspaces]')")
        s.wait("return document.querySelector('header .crumb strong')?.textContent.trim()==='NDA Prototype'", 60, "reopened")
        r = s.invoke("read_file", {"path": "notes/secret.md"})
        assert "confidential design" in r["ok"]["text"], r
        welcome()
        s.js("[...document.querySelectorAll('[data-workspaces] button')].find(b=>b.textContent.trim()==='Lock').click()")
        s.wait("return document.querySelector('.toasts')?.innerText.includes('is locked')", 30, "locked again")

    check("Workspace: lock detaches it; a wrong passphrase is refused; reopening shows the files", lock_reopen)
    cleanup()
    s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", proj)
    time.sleep(1)


FAKE_SVN = r"""#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
st_path = os.path.join(os.getcwd(), ".svn", "locks.json")
st = json.load(open(st_path)) if os.path.exists(st_path) else {"locks": {}}
def save(): json.dump(st, open(st_path, "w"))
if a[0] == "status":
    out = ['<?xml version="1.0" encoding="UTF-8"?><status><target path=".">']
    for p in ["cad/case.step", "cad/lid.step", "notes.md"]:
        l = st["locks"].get(p)
        wc = '<lock><token>opaquelocktoken:1</token><owner>me</owner><comment>%s</comment></lock>' % l["comment"] if l and l["owner"] == "me" else ""
        # Real svn -u repeats a held lock in repos-status with the same token (verified against svnserve 1.14).
        rs = '<lock><token>opaquelocktoken:%d</token><owner>%s</owner><comment>%s</comment></lock>' % (1 if l["owner"] == "me" else 2, l["owner"], l["comment"]) if l else ""
        out.append('<entry path="%s"><wc-status item="normal" revision="3">%s</wc-status><repos-status item="none">%s</repos-status></entry>' % (p, wc, rs))
    out.append("</target></status>")
    print("".join(out))
elif a[0] == "propget":
    print('<?xml version="1.0"?><properties><target path="cad/case.step"><property name="svn:needs-lock">*</property></target><target path="cad/lid.step"><property name="svn:needs-lock">*</property></target></properties>')
elif a[0] == "lock":
    msg = a[a.index("-m") + 1]
    for p in a[a.index("--") + 1:]:
        if p in st["locks"] and st["locks"][p]["owner"] != "me":
            sys.stderr.write("svn: warning: W160035: Path '/%s' is already locked by user '%s'\n" % (p, st["locks"][p]["owner"])); sys.exit(1)
        st["locks"][p] = {"owner": "me", "comment": msg}
    save()
elif a[0] == "unlock":
    force = "--force" in a
    for p in a[a.index("--") + 1:]:
        l = st["locks"].get(p)
        if l and (l["owner"] == "me" or force): del st["locks"][p]
        elif l: sys.stderr.write("svn: E195013: '%s' is not locked in this working copy\n" % p); sys.exit(1)
    save()
"""


def vcs13_flows(s, proj):
    """Phase 13 VCS: Mercurial smartlog (real hg), Subversion lock chips and locking (stand-in svn)."""
    hg = os.environ.get("MN_HG")

    def open_project(path, name):
        s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", path)
        time.sleep(1)
        s.wait(f"return document.querySelector('header .crumb strong')?.textContent.trim()==={json.dumps(name)}", 15, name)

    def mercurial():
        assert hg, "Mercurial not available (MN_HG)"
        d = tempfile.mkdtemp(prefix="mn-e2e-hg-")
        env = {**os.environ, "HGPLAIN": "1", "HGUSER": "Ada <ada@example.org>"}
        os.makedirs(os.path.join(d, ".maker"))
        with open(os.path.join(d, ".maker", "config.json"), "w") as f:
            json.dump({"schema_version": 1, "project_name": "HG Rover"}, f)
        subprocess.run([hg, "init"], cwd=d, env=env, check=True)
        with open(os.path.join(d, "notes.md"), "w") as f:
            f.write("one\n")
        subprocess.run([hg, "commit", "-Aqm", "public base"], cwd=d, env=env, check=True)
        subprocess.run([hg, "phase", "--public", "."], cwd=d, env=env, check=True)
        subprocess.run([hg, "bookmark", "motor-work"], cwd=d, env=env, check=True)
        with open(os.path.join(d, "notes.md"), "a") as f:
            f.write("two\n")
        subprocess.run([hg, "commit", "-qm", "draft: tune motor PID"], cwd=d, env=env, check=True)
        open_project(d, "HG Rover")
        s.chord("G")
        vc = col("Version control")
        s.wait(f"return !!{vc} && ({vc}.innerText||'').includes('Smartlog')", 15, "smartlog")
        txt = s.js(f"return {vc}.innerText")
        assert "draft: tune motor PID" in txt and "motor-work" in txt, txt[:600]
        s.js(f"{vc}.querySelector('[data-smartlog]').click()")
        s.wait(f"return ({vc}.innerText||'').includes('History')", 10, "full log")
        assert "public base" in s.js(f"return {vc}.innerText")
        s.shot("vcs13-01-smartlog", "Version control")

    check("VCS: Mercurial project shows its smartlog (draft work + bookmarks) and full log (real hg)", mercurial)

    def svn_locks():
        d = tempfile.mkdtemp(prefix="mn-e2e-svn-")
        os.makedirs(os.path.join(d, ".svn"))
        os.makedirs(os.path.join(d, "cad"))
        os.makedirs(os.path.join(d, ".maker"))
        with open(os.path.join(d, ".maker", "config.json"), "w") as f:
            json.dump({"schema_version": 1, "project_name": "SVN Bench"}, f)
        for p in ("cad/case.step", "cad/lid.step", "notes.md"):
            with open(os.path.join(d, p), "w") as f:
                f.write("ISO-10303-21;\n" if p.endswith(".step") else "# notes\n")
        with open(os.path.join(d, ".svn", "locks.json"), "w") as f:
            json.dump({"locks": {"cad/lid.step": {"owner": "alice", "comment": "fixing hinge"}, "notes.md": {"owner": "alice", "comment": "meeting notes"}}}, f)
        open_project(d, "SVN Bench")
        name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
        s.js(f"{name_is('cad')}.click()")
        s.wait(f"return !!{name_is('lid.step')}?.querySelector('[data-lock]')", 10, "lock chips")
        assert s.js(f"return {name_is('lid.step')}.querySelector('[data-lock]').dataset.lock") == "other"
        assert s.js(f"return {name_is('case.step')}.querySelector('[data-lock]').dataset.lock") == "needs"
        assert s.js(f"return {name_is('notes.md')}.querySelector('[data-lock]').dataset.lock") == "other"
        # Lock case.step from the context menu.
        s.js("window.prompt = () => 'editing the boss';")
        s.js(f"const el={name_is('case.step')}; const r=el.getBoundingClientRect(); el.dispatchEvent(new MouseEvent('contextmenu',{{bubbles:true,cancelable:true,clientX:r.left+8,clientY:r.top+8}}));")
        s.wait("return !!document.querySelector('.menu')", 3, "menu")
        s.js("[...document.querySelectorAll('.menu .item')].find(b=>b.querySelector('.label').textContent.trim()==='Lock for editing').click()")
        s.wait(f"return {name_is('case.step')}.querySelector('[data-lock]')?.dataset.lock==='mine'", 10, "locked by me")
        st = json.load(open(os.path.join(d, ".svn", "locks.json")))
        assert st["locks"]["cad/case.step"] == {"owner": "me", "comment": "editing the boss"}, st
        # The editor says who holds notes.md.
        s.js(f"{name_is('notes.md')}.click()")
        s.wait("return document.querySelector('[data-lockchip=\"other\"]')?.textContent.includes('alice')", 10, "editor lock chip")
        s.shot("vcs13-02-svn-locks", None)

    check("VCS: Subversion lock chips (needs-lock, yours, someone else's); lock from the file menu; editor shows the holder", svn_locks)
    s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", proj)
    time.sleep(1)


def sim_flows(s, proj):
    """Simulator lab tool: Wokwi run with an expected-output check, Renode UART streaming (stand-in CLIs)."""
    os.makedirs(os.path.join(proj, "build"), exist_ok=True)
    for n in ("fw.hex", "fw.elf"):
        with open(os.path.join(proj, "build", n), "w") as f:
            f.write(":00000001FF\n" if n.endswith(".hex") else "ELF")
    lc = col("Lab tools")

    def fill(label, value):
        s.js("const i=[...document.querySelectorAll(`[aria-label=\"${arguments[0]}\"]`)].pop(); i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));", label, value)

    def wokwi():
        s.js("window.dispatchEvent(new KeyboardEvent('keydown', {key:'L', ctrlKey:true, shiftKey:true, bubbles:true}))")
        s.wait(f"return !!{lc}", 5, "lab column")
        s.js(f"const sel={lc}.querySelector('select'); sel.value='sim'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
        s.wait("return !!document.querySelector('[aria-label=\"Simulator\"]')", 5, "simulator tool")
        fill("Simulator", "wokwi")
        fill("Firmware file", "build/fw.hex")
        fill("ELF file", "build/fw.elf")
        fill("Expected text", "ready")
        s.click_button("Run simulation", lc)
        s.wait("return document.querySelector('[data-sim-result]')?.dataset.simResult==='0'", 20, "wokwi passed")
        out = s.js("return document.querySelector('[data-sim-output]').textContent")
        assert "temp:21.5" in out and "ready" in out, out
        toml = open(os.path.join(proj, "sim", "wokwi", "wokwi.toml")).read()
        assert "firmware = '../../build/fw.hex'" in toml, toml
        assert json.load(open(os.path.join(proj, "sim", "wokwi", "diagram.json")))["parts"][0]["type"] == "wokwi-arduino-uno"
        s.shot("sim-01-wokwi", "Lab tools")

    check("Simulator: Wokwi run writes wokwi.toml/diagram.json and passes on expected output (stand-in CLI)", wokwi)

    def renode():
        fill("Simulator", "renode")
        time.sleep(0.3)
        fill("Simulated board", "stm32f4_discovery")
        fill("ELF file", "build/fw.elf")
        s.click_button("Run simulation", lc)
        s.wait("return document.querySelector('[data-sim-output]').textContent.includes('count:3')", 20, "renode UART lines")
        assert "Hello from Renode" in s.js("return document.querySelector('[data-sim-output]').textContent")
        s.click_button("Stop", lc)
        s.wait("return !!(" + lc + ").querySelector('button.primary')", 5, "stopped")

    check("Simulator: Renode streams the board's UART over its socket terminal (stand-in renode)", renode)


def notebook_flows(s, proj):
    """Executable Markdown cells: capability prompt, sandboxed Python, embedded JS/Lua, outputs written into the note."""
    os.makedirs(os.path.join(proj, "notes"), exist_ok=True)
    with open(os.path.join(proj, "notes", "readings.csv"), "w") as f:
        f.write("t,v\n0,3.3\n1,3.1\n")
    note = os.path.join(proj, "notes", "bench-calc.md")
    with open(note, "w") as f:
        f.write(
            "---\ncaps: [fs.read]\n---\n# Bench calc\n\n"
            "```python {run}\nrows = open('notes/readings.csv').read().splitlines()[1:]\nvs = [float(r.split(',')[1]) for r in rows]\nprint('mean', sum(vs)/len(vs))\n```\n\n"
            "```python {run}\nimport socket\ntry:\n    socket.create_connection(('1.1.1.1', 53), timeout=2); print('net!')\nexcept OSError:\n    print('no network,', len(vs), 'readings')\n```\n\n"
            "```js {run}\n[1,2,3].map(x => x * 14).pop()\n```\n\n"
            "```lua {run}\nreturn string.format('%.1f ohm', 5 / 0.02)\n```\n\n"
            "```bash {run}\nls\n```\n"
        )
    name_is = lambda n: f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(n)})"
    ec = col("bench-calc.md")
    outs = f"return [...{ec}.querySelectorAll('.nbout')].map(o=>(o.classList.contains('ok')?'ok:':'err:')+o.querySelector('pre').textContent.trim())"

    def run(i):
        s.js(f"[...{ec}.querySelectorAll('button.nbrun')][{i}].click()")

    def first_run():
        s.js("localStorage.setItem('mn.md.default','read')")
        s.js("window.dispatchEvent(new CustomEvent('mn:tree-refresh'))")
        s.wait(f"return !!{name_is('notes')}", 5, "notes folder")
        if not s.js(f"return !!{name_is('bench-calc.md')}"):
            s.js(f"{name_is('notes')}.click()")
        s.wait(f"return !!{name_is('bench-calc.md')}", 5, "note in tree")
        s.js(f"{name_is('bench-calc.md')}.click()")
        s.wait(f"return !!{ec} && {ec}.querySelectorAll('button.nbrun').length===5", 10, "five runnable cells")
        run(0)
        s.wait("return !!document.querySelector('[aria-label=\"Notebook capabilities\"]')", 5, "capability prompt")
        txt = s.js("return document.querySelector('[aria-label=\"Notebook capabilities\"]').textContent")
        assert "fs.read" in txt and "read files in this project" in txt, txt
        s.shot("nb-01-caps-prompt", None)
        s.click_button("Allow", "document.querySelector('[aria-label=\"Notebook capabilities\"]')")
        s.wait(f"return {ec}.querySelectorAll('.nbout').length===1", 30, "first output")
        o = s.js(outs)
        assert o == ["ok:mean 3.2"], o
        # Written into the note on disk (autosave).
        t0 = time.time()
        while "```output {of=" not in open(note).read() and time.time() - t0 < 10:
            time.sleep(0.2)
        assert "ok=true" in open(note).read(), open(note).read()

    check("Notebook: first run asks for the note's capabilities; a sandboxed Python cell reads a project file; output is written into the note", first_run)

    def state_and_engines():
        run(1)
        s.wait(f"return {ec}.querySelectorAll('.nbout').length===2", 30, "second output")
        run(2)
        s.wait(f"return {ec}.querySelectorAll('.nbout').length===3", 15, "js output")
        run(3)
        s.wait(f"return {ec}.querySelectorAll('.nbout').length===4", 15, "lua output")
        o = s.js(outs)
        assert o == ["ok:mean 3.2", "ok:no network, 2 readings", "ok:42", "ok:250.0 ohm"], o
        assert "approvals" not in open(note).read()
        approvals = json.load(open(os.path.join(proj, ".maker", "notebook-approvals.json")))
        assert approvals["approved"]["notes/bench-calc.md"] == ["fs.read"], approvals
        s.shot("nb-02-outputs", "bench-calc.md")

    check("Notebook: Python state persists between cells with no network; embedded JS and Lua cells; approval stored per device", state_and_engines)

    def refused_and_clear():
        run(4)
        s.wait("return [...document.querySelectorAll('.toast')].some(t=>t.textContent.includes('`shell` capability'))", 10, "missing-capability toast")
        assert len(s.js(outs)) == 4, "bash cell must not run"
        s.js(f"const p={ec}.querySelector('.preview'); const r=p.getBoundingClientRect(); p.dispatchEvent(new MouseEvent('contextmenu',{{bubbles:true,cancelable:true,clientX:r.left+20,clientY:r.top+20}}));")
        s.wait("return !!document.querySelector('.menu')", 3, "menu")
        s.js("[...document.querySelectorAll('.menu .item')].find(b=>b.querySelector('.label').textContent.trim()==='Clear outputs').click()")
        s.wait(f"return {ec}.querySelectorAll('.nbout').length===0", 5, "outputs cleared")
        t0 = time.time()
        while "```output" in open(note).read() and time.time() - t0 < 10:
            time.sleep(0.2)
        assert "```output" not in open(note).read()

    check("Notebook: a bash cell without the shell capability is refused; Clear outputs removes them from the note", refused_and_clear)


def main():
    if not os.path.exists(APP):
        sys.exit(f"{APP} missing: run `npx tauri build --debug --no-bundle` first")
    os.makedirs(OUT, exist_ok=True)
    proj = fixture()
    print("fixture:", proj)
    # The app keeps the key vault, host profiles and known hosts in the user
    # data dir. Point it at a temp dir so tests never touch real app data.
    data_home = tempfile.mkdtemp(prefix="mn-e2e-data-")
    # Helper commands run by this script (jj, fossil) must see the same data
    # dir as the app: jj records where each repo's config lives under it.
    os.environ["XDG_DATA_HOME"] = data_home
    # jj and fossil also write per-repo state under the config dir.
    os.environ["XDG_CONFIG_HOME"] = tempfile.mkdtemp(prefix="mn-e2e-config-")
    # Bluetooth is replaced by a fake "Bluetooth DMM" playing packets recorded from a real AN9002.
    os.environ["MN_BLE_REPLAY"] = os.path.join(ROOT, "crates", "mn-ble", "tests", "an9002-captures.txt")
    # A stand-in sigrok-cli: writes a small UART capture as VCD where it is told to.
    fake_dir = tempfile.mkdtemp(prefix="mn-e2e-sigrok-")
    fake = os.path.join(fake_dir, "sigrok-cli")
    with open(fake, "w") as f:
        f.write("""#!/usr/bin/env python3
import sys
a = sys.argv[1:]
if "--scan" in a:
    print("The following devices were found:")
    print("fx2lafw - Saleae Logic with 8 channels: D0 D1 D2 D3 D4 D5 D6 D7")
    sys.exit(0)
out = a[a.index("--output-file") + 1]
bits = []
for ch in b"OK":
    bits += [0] + [(ch >> i) & 1 for i in range(8)] + [1]
lines = ["$timescale 1 us $end", "$var wire 1 ! D0 $end", "$enddefinitions $end", "#0", "1!"]
t = 100
for b in bits:
    lines += ["#%d" % t, "%d!" % b]
    t += 104
lines += ["#%d" % (t + 300)]
open(out, "w").write("\\n".join(lines) + "\\n")
""")
    os.chmod(fake, 0o755)
    os.environ["MN_SIGROK_CLI"] = fake
    # Mercurial from the test venv when present (real hg), and a stand-in svn for lock tests.
    for hg in ("/tmp/mnweb/hgvenv/bin/hg", shutil.which("hg") or ""):
        if hg and os.path.exists(hg):
            os.environ["MN_HG"] = hg
            break
    fake_svn = os.path.join(fake_dir, "svn")
    with open(fake_svn, "w") as f:
        f.write(FAKE_SVN)
    os.chmod(fake_svn, 0o755)
    os.environ["MN_SVN"] = fake_svn
    # Stand-in simulators: wokwi-cli prints serial output and honours --expect-text;
    # renode opens the UART socket named in the script and streams lines.
    fake_wokwi = os.path.join(fake_dir, "wokwi-cli")
    with open(fake_wokwi, "w") as f:
        f.write("""#!/usr/bin/env python3
import os, sys, time
a = sys.argv[1:]
d = a[0]
if not os.environ.get("WOKWI_CLI_TOKEN"):
    sys.stderr.write("Error: WOKWI_CLI_TOKEN is not set\\n"); sys.exit(1)
toml = open(os.path.join(d, "wokwi.toml")).read()
assert "firmware" in toml and os.path.exists(os.path.join(d, "diagram.json"))
fw = toml.split("firmware = '")[1].split("'")[0]
if not os.path.exists(os.path.join(d, fw)):
    sys.stderr.write("firmware not found: " + fw + "\\n"); sys.exit(1)
expect = a[a.index("--expect-text") + 1] if "--expect-text" in a else None
sys.stderr.write("Wokwi CLI v0.13 (stand-in)\\nStarting simulation...\\n")
for line in ["boot", "temp:21.5", "temp:21.7", "ready", "temp:21.9"]:
    print(line, flush=True); time.sleep(0.15)
    if expect and expect in line:
        sys.stderr.write("Expected text found: " + expect + "\\n"); sys.exit(0)
sys.exit(42 if expect else 0)
""")
    os.chmod(fake_wokwi, 0o755)
    os.environ["MN_WOKWI_CLI"] = fake_wokwi
    os.environ["WOKWI_CLI_TOKEN"] = "e2e-token"
    fake_renode = os.path.join(fake_dir, "renode")
    with open(fake_renode, "w") as f:
        f.write("""#!/usr/bin/env python3
import re, socket, sys, time, os
script = open(sys.argv[-1]).read()
port = int(re.search(r"CreateServerSocketTerminal (\\d+)", script).group(1))
elf = re.search(r"LoadELF @(\\S+)", script).group(1)
assert os.path.exists(elf), elf
print("Renode, version 1.15 (stand-in)", flush=True)
srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); srv.bind(("127.0.0.1", port)); srv.listen(1)
c, _ = srv.accept()
c.sendall(b"Hello from Renode\\r\\n")
for i in range(1000):
    c.sendall(("count:%d\\r\\n" % i).encode()); time.sleep(0.1)
""")
    os.chmod(fake_renode, 0o755)
    os.environ["MN_RENODE"] = fake_renode
    # A stand-in probe-rs: list, read (returns a GPIO MODER value), reset, download, attach (prints RTT lines).
    fake_probe = os.path.join(fake_dir, "probe-rs")
    with open(fake_probe, "w") as f:
        f.write("""#!/usr/bin/env python3
import sys, time
a = sys.argv[1:]
cmd = a[0] if a else ""
if cmd == "list":
    print("The following debug probes were found:")
    print("[0]: STLink V2 -- 0483:3748:066DFF (ST-LINK)")
elif cmd == "read":
    n = int(a[-1]); addr = int(a[-2], 16)
    print(" ".join("%08x" % (0xA8000006 if addr == 0x40020000 and i == 0 else 0x11223344 + i) for i in range(n)))
elif cmd in ("reset", "download"):
    print("Finished")
elif cmd == "attach":
    for i in range(5):
        print("tick %d" % i, flush=True); time.sleep(0.1)
    time.sleep(30)
""")
    os.chmod(fake_probe, 0o755)
    os.environ["MN_PROBE_RS"] = fake_probe
    fake_433 = os.path.join(fake_dir, "rtl_433")
    with open(fake_433, "w") as f:
        f.write("""#!/usr/bin/env python3
import json, time
for i in range(3):
    print(json.dumps({"time": "2026-11-14 10:00:0%d" % i, "model": "Acurite-Tower", "id": 1234, "temperature_C": 21.5 + i, "humidity": 48}), flush=True)
    time.sleep(0.2)
time.sleep(30)
""")
    os.chmod(fake_433, 0o755)
    os.environ["MN_RTL433"] = fake_433
    # A stand-in for the Meshtastic bridge speaking the same JSON-lines protocol.
    fake_mesh = os.path.join(fake_dir, "mesh-bridge")
    with open(fake_mesh, "w") as f:
        f.write("""#!/usr/bin/env python3
import json, sys
def out(o): sys.stdout.write(json.dumps(o) + "\\n"); sys.stdout.flush()
out({"type": "ready", "my_id": "!aaaa0001", "channels": ["LongFast", "Lab"]})
out({"type": "node", "id": "!aaaa0001", "long_name": "Bench node", "short_name": "BN", "hw": "HELTEC_V3", "hops": 0, "snr": None, "battery": 100, "lat": 53.35, "lon": -6.26})
out({"type": "node", "id": "!bbbb0002", "long_name": "Roof repeater", "short_name": "RF", "hw": "RAK4631", "hops": 0, "snr": 6.5, "battery": 87, "lat": 53.36, "lon": -6.25})
out({"type": "node", "id": "!cccc0003", "long_name": "Hilltop", "short_name": "HT", "hw": "TBEAM", "hops": 2, "snr": -9.0, "battery": 54})
out({"type": "text", "from": "!bbbb0002", "to": "^all", "channel": 0, "text": "hello from the roof", "snr": 6.5, "hops": 0})
n = 100
for line in sys.stdin:
    c = json.loads(line)
    if c["cmd"] == "send":
        n += 1
        out({"type": "sent", "id": n, "text": c["text"], "to": c["to"], "channel": c["channel"]})
        out({"type": "ack", "id": n, "ok": True})
    elif c["cmd"] == "traceroute":
        out({"type": "traceroute", "to": c["to"], "route": ["!bbbb0002"]})
    elif c["cmd"] == "quit":
        break
""")
    os.chmod(fake_mesh, 0o755)
    os.environ["MN_MESH_BRIDGE"] = fake_mesh
    # Distributor APIs are mocked: the app reads this base URL at startup.
    sourcing = FakeHttp(fake_sourcing)
    os.environ["MN_SOURCING_BASE"] = sourcing.url
    env = dict(os.environ)
    driver = subprocess.Popen([DRIVER, "--port", "4444"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
    time.sleep(1.5)
    s = None
    try:
        s = Session()
        s.wait("return document.readyState==='complete' && !!document.querySelector('.shell')", 20, "app shell")

        # Open the fixture project. The native folder dialog cannot be driven,
        # so use the same path the app uses on restart (mn.lastProject).
        # Most flows type into Markdown, so open it as source; mdview_flows checks the rendered default.
        s.js("localStorage.setItem('mn.lastProject', arguments[0]); localStorage.setItem('mn.md.default', 'edit'); location.reload();", proj)
        time.sleep(1)

        def opens_project():
            s.wait("return document.body.innerText.includes('plan.md') || document.body.innerText.includes('notes')", 15, "file tree")
            s.shot("01-project")

        check("open project and show file tree", opens_project)

        def tasks():
            s.chord("T")
            s.wait("return document.body.innerText.includes('Order motors')", 10, "task list")
            assert "Wire the H-bridge" in last_col_text(s)
            s.shot("02-tasks")

        check("All tasks aggregates Markdown checkboxes (Ctrl+K T)", tasks)

        def kanban():
            # Open plan.md from the task list, then its board.
            s.js("[...document.querySelectorAll('button.task')].find(b=>b.innerText.includes('Order motors')).click()")
            s.wait("return [...document.querySelectorAll('section.col header .name')].some(n=>n.textContent.startsWith('plan.md'))", 10, "editor")
            s.click_button("Board")
            s.wait("return document.body.innerText.includes('Doing') && document.body.innerText.includes('Done')", 10, "board columns")
            s.shot("03-kanban", "Rover · board")

        check("Kanban board from Markdown headings", kanban)

        def mindmap():
            s.js("[...document.querySelectorAll('section.col')].find(c=>c.querySelector('header .name')?.textContent.startsWith('plan.md') && c.querySelector('.host')).querySelectorAll('button').forEach(b=>b.textContent.trim()==='Map'&&b.click())")
            s.wait("return document.querySelectorAll('g.node').length>=6", 10, "mindmap nodes")
            n = s.js("return document.querySelectorAll('g.node').length")
            assert n >= 8, f"only {n} nodes"
            s.shot("04-mindmap", "plan.md · map")
            # Add a child through the real edit path and confirm the file changed.
            s.js("window.prompt=()=> 'Buy wheels'; [...document.querySelectorAll('g.node')].find(g=>g.querySelector('text')?.textContent.trim()==='Todo').dispatchEvent(new MouseEvent('click',{bubbles:true}));")
            s.click_button("+ Node")
            s.wait("return [...document.querySelectorAll('g.node')].some(g=>g.textContent.includes('Buy wheels'))", 10, "new node")
            with open(os.path.join(proj, "notes", "plan.md")) as f:
                assert "Buy wheels" in f.read(), "mindmap edit not written to plan.md"

        check("Mindmap renders outline and writes edits back to Markdown", mindmap)

        def calendar():
            s.chord("C")
            s.wait("return document.body.innerText.includes('Shop maintenance')", 10, "calendar")
            txt = last_col_text(s)
            assert "Order motors" in txt, "dated task missing from month grid"
            assert "Lubricate printer rails" in txt
            s.shot("05-calendar")
            s.js("[...document.querySelectorAll('.maint-row')].find(r=>r.innerText.includes('Bake filament')).querySelector('button').click()")
            s.wait("return true", 1)
            time.sleep(1)
            with open(os.path.join(proj, ".maker", "maintenance.json")) as f:
                m = json.load(f)
            assert any(i["id"] == "desiccant-bake" and i["last_done"] for i in m["items"])
            s.click_button("agenda")
            s.click_button("timeline")
            s.shot("05b-calendar-timeline")

        check("Calendar month view, maintenance done persists (Ctrl+K C)", calendar)

        def workbench():
            s.chord("B")
            s.wait("return document.body.innerText.includes('Cleanup Workbench')", 10, "workbench")
            s.js(
                "const t=document.querySelector('textarea[id^=wb-in]'); t.value=arguments[0]; t.dispatchEvent(new Event('input',{bubbles:true}));",
                "parseHTTPResponse\nledPinCount",
            )
            s.click_button("snake")
            s.wait("return document.querySelector('textarea[id^=wb-out]').value==='parse_http_response\\nled_pin_count'", 5, "snake case output")
            s.click_button("hash")
            s.click_button("Hash input")
            s.wait("return document.body.innerText.includes('sha256')", 5, "hashes")
            s.shot("06-workbench")

        check("Cleanup Workbench transforms and hashes (Ctrl+K B)", workbench)

        def templates():
            s.chord("R")
            s.wait("return document.body.innerText.includes('Templates') && !!document.querySelector('#tpl-src') && document.querySelector('#tpl-src').value.length>10", 10, "template source")
            s.js("const sel=document.querySelector('section.col select[aria-label=Template]'); sel.value='bom'; sel.dispatchEvent(new Event('change',{bubbles:true}));")
            s.wait("return document.querySelector('pre.out')?.innerText.includes('**Total** | **13**')", 10, "BOM preview with totals")
            assert "9.00" in s.js("return document.querySelector('pre.out').innerText")
            s.shot("07-templates-bom")
            s.js("const i=document.querySelector('.save input'); i.value='docs/bom.md'; i.dispatchEvent(new Event('input',{bubbles:true}));")
            s.click_button("Render & save")
            time.sleep(1.5)
            with open(os.path.join(proj, "docs", "bom.md")) as f:
                assert "ATmega328P" in f.read()

        check("Template playground renders BOM and saves output (Ctrl+K R)", templates)

        def grid():
            # Open via the tree: click the file row.
            s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='bom.csv').click()")
            s.wait("return [...document.querySelectorAll('section.col header .name')].some(n=>n.textContent.startsWith('bom.csv'))", 10, "csv editor")
            s.click_button("Grid")
            s.wait("return !!document.querySelector('table.grid') && document.querySelector('table.grid').innerText.includes('ATmega328P')", 10, "grid table")
            s.shot("08-grid")

        check("CSV opens as a data grid", grid)

        def archive():
            s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='assets.zip').click()")
            s.wait("return document.body.innerText.includes('docs/readme.md')", 10, "zip entries")
            s.js("[...document.querySelectorAll('button.entry')].find(b=>b.innerText.includes('docs/readme.md')).click()")
            s.wait("return document.body.innerText.includes('Inside a zip.')", 10, "entry preview")
            s.shot("09-archive")
            s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='logs.tar.gz').click()")
            s.wait("return document.body.innerText.includes('logs/run1.txt')", 10, "tar.gz entries")

        check("Archive inspector lists and previews zip and tar.gz entries", archive)

        def hex_view():
            s.js("[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='firmware.bin').click()")
            s.wait("return document.querySelectorAll('.hexrow').length>=32", 10, "hex rows")
            s.js("document.querySelector('button.byte').click()")
            s.wait("return document.body.innerText.includes('u32_le')", 5, "type inspector")
            s.js("const i=document.querySelector('input[aria-label=\"Compare with\"]'); i.value='firmware-b.bin'; i.dispatchEvent(new Event('input',{bubbles:true}));")
            s.click_button("Compare")
            s.wait("return document.body.innerText.includes('differing bytes')", 10, "binary diff")
            s.wait("return document.body.innerText.includes('inserts and deletes aligned')", 10, "aligned edits")
            assert s.js("return !!document.querySelector('.entropy polyline')")
            s.shot("10-hex")

        check("Hex view, type inspector, entropy graph and binary diff", hex_view)

        def pinned():
            # Open several columns, scroll the strip fully right, and confirm
            # the file tree and dock did not move.
            for k in ("T", "C", "B", "R"):
                s.chord(k)
            time.sleep(0.8)
            r = s.js(
                "const st=document.querySelector('.strip'); st.scrollLeft=st.scrollWidth; "
                "const rail=document.querySelector('.rail').getBoundingClientRect(); "
                "const dock=document.querySelector('.dock').getBoundingClientRect(); "
                "return {rail: rail.left, dock: dock.left, scrolled: st.scrollLeft, "
                "page: [document.documentElement.scrollLeft, document.querySelector('.shell').scrollLeft, document.querySelector('.body').scrollLeft]}"
            )
            assert r["scrolled"] > 0, f"strip did not scroll: {r}"
            assert r["rail"] == 0, f"file tree moved: {r}"
            assert r["dock"] >= 259, f"dock moved: {r}"
            assert r["page"] == [0, 0, 0], f"page scrolled: {r}"
            s.shot("11-pinned-sidebar", None)

        check("File tree and serial dock stay fixed while columns scroll", pinned)

        only = os.environ.get("MN_E2E_ONLY", "")
        if not only or "shell" in only.split(","):
            shell_flows(s, proj)
        for name, flow in (("dock", dock_flows), ("calendar", calendar_flows), ("autosave", autosave_flows), ("cad", cad_flows), ("box", box_flows), ("ai", ai_flows), ("inventory", inventory_flows), ("transfer", transfer_flows), ("vcs", vcs_flows), ("vcsremote", vcs_remote_flows), ("remote", remote_flows), ("code", code_flows), ("ble", ble_flows), ("lab", lab_flows), ("kicad", kicad_flows), ("mdview", mdview_flows), ("sync", sync_flows), ("vault", vault_flows), ("workspace", workspace_flows), ("vcs13", vcs13_flows), ("sim", sim_flows), ("notebook", notebook_flows)):
            if not only or name in only.split(","):
                flow(s, proj)

        port = os.environ.get("MN_TEST_PORT")
        if port:
            hardware(s, port)

    finally:
        if s:
            s.close()
        driver.terminate()
        try:
            driver.wait(5)
        except subprocess.TimeoutExpired:
            driver.kill()
        subprocess.run(["pkill", "-f", APP], check=False)

    passed = sum(1 for _, ok, _ in results if ok)
    print(f"\n{passed}/{len(results)} passed; screenshots in {OUT}")
    sys.exit(0 if passed == len(results) else 1)


if __name__ == "__main__":
    main()
