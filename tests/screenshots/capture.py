"""Capture README/wiki screenshots from the real desktop app.

Builds a demo project ("Line Follower"), opens the app through tauri-driver,
makes its window fullscreen with niri's IPC (falling back to WebDriver),
then visits each view and saves PNGs to docs/images/.

    npx tauri build --debug --no-bundle && cargo build -p mn-server
    python3 -I tests/screenshots/capture.py
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "e2e"))
import run  # noqa: E402  (the e2e harness: Session, http, APP, DRIVER)

ROOT = run.ROOT
OUT = os.path.join(ROOT, "docs", "images")


def demo_project():
    d = os.path.join(tempfile.mkdtemp(prefix="mn-shots-"), "line-follower")
    w = lambda p, t: (os.makedirs(os.path.dirname(os.path.join(d, p)), exist_ok=True), open(os.path.join(d, p), "w").write(t))
    w(".maker/config.json", json.dumps({"schema_version": 1, "project_name": "Line Follower", "build": {"enabled": True, "toolchain": "arduino-cli", "fqbn": "arduino:avr:uno", "sketch": "firmware/line_follower"}, "serial": {"baud": 115200}}, indent=2))
    w("notes/build-log.md", """# Line Follower: build log

A two-wheel robot that follows a black tape line using five IR sensors and a PID loop.

## Status

- [x] Chassis printed (PETG, 0.2 mm layers)
- [x] Motor driver wired (TB6612FNG)
- [ ] Tune the PID gains on the test track
- [ ] Add the ultrasonic bumper

## PID tuning

| Run | Kp  | Ki   | Kd  | Lap time | Notes                 |
| --- | --- | ---- | --- | -------- | --------------------- |
| 1   | 0.8 | 0    | 2.0 | 14.2 s   | oscillates on curves  |
| 2   | 0.6 | 0.01 | 3.5 | 11.8 s   | smooth, slight overshoot |
| 3   | 0.6 | 0.02 | 4.0 | 11.1 s   | **best so far**       |

> Lower Kp with more Kd fixed the wobble on the S-bend. See [[wiring]] for the sensor pinout.

```cpp
float error = position - 2000;            // centre of five sensors
float turn  = Kp * error + Kd * (error - last);
setMotors(base + turn, base - turn);
```
""")
    w("notes/wiring.md", "# Wiring\n\n- IR array → A0–A4\n- TB6612 PWMA → D5, PWMB → D6\n- STBY → D8\n")
    w("notes/plan.md", """# Line Follower plan

## Todo

- [ ] Tune PID on the S-bend #firmware !1
- [ ] Ultrasonic bumper #hardware
- [ ] Battery voltage monitor @2026-11-20 #firmware

## Doing

- [ ] Print the sensor bracket v2 #print
  - [x] Model the bracket
  - [ ] Print in PETG

## Done

- [x] Chassis v1 #print
- [x] Motor driver wiring #hardware
""")
    w("firmware/line_follower/line_follower.ino", """#include <Arduino.h>

const float Kp = 0.6, Ki = 0.02, Kd = 4.0;
float last = 0, integral = 0;

void setMotors(int left, int right) {
  analogWrite(5, constrain(left, 0, 255));
  analogWrite(6, constrain(right, 0, 255));
}

void setup() {
  Serial.begin(115200);
  pinMode(8, OUTPUT);
  digitalWrite(8, HIGH);  // driver standby off
}

void loop() {
  long position = readLine();          // 0..4000
  float error = position - 2000;
  integral += error;
  float turn = Kp * error + Ki * integral + Kd * (error - last);
  last = error;
  setMotors(150 + turn, 150 - turn);
  Serial.print("error:"); Serial.print(error);
  Serial.print(",turn:"); Serial.println(turn);
}
""")
    w("cad/chassis.scad", """// Chassis length
length = 140; // [100:200]
// Chassis width
width = 90; // [60:140]
// Plate thickness
thickness = 4; // [2:0.5:8]
// Motor mount spacing
motor_gap = 70; // [40:120]

module plate() {
  difference() {
    hull() for (x = [-1, 1], y = [-1, 1])
      translate([x * (length / 2 - 10), y * (width / 2 - 10), 0]) cylinder(r = 10, h = thickness, $fn = 48);
    for (x = [-40, 0, 40]) translate([x, 0, -1]) cylinder(d = 14, h = thickness + 2, $fn = 32);
  }
}

module motor_mount(side) {
  translate([-20, side * motor_gap / 2, thickness]) difference() {
    cube([40, 6, 24], center = false);
    translate([20, -1, 14]) rotate([-90, 0, 0]) cylinder(d = 8, h = 8, $fn = 32);
  }
}

plate();
motor_mount(1);
motor_mount(-1);
translate([length / 2 - 18, -30, thickness]) cube([10, 60, 12]);  // sensor bar mount
""")
    w("bom.csv", "ref,qty,part,mpn,unit_cost\nU1,1,Arduino Uno R3,A000066,23.00\nU2,1,Motor driver,TB6612FNG,4.50\nM1,2,N20 gear motor 300rpm,N20-300,3.20\nS1,1,5-channel IR array,TCRT5000x5,6.80\nB1,1,2S LiPo 1000mAh,2S-1000,12.00\n")
    git = lambda *a: subprocess.run(["git", *a], cwd=d, check=True, capture_output=True, env={**os.environ, "GIT_AUTHOR_NAME": "Gabe", "GIT_AUTHOR_EMAIL": "gabe@example.org", "GIT_COMMITTER_NAME": "Gabe", "GIT_COMMITTER_EMAIL": "gabe@example.org"})
    git("init", "-q", "-b", "main")
    git("add", "notes", ".maker/config.json")
    git("commit", "-qm", "Start the build log")
    git("add", "cad")
    git("commit", "-qm", "Chassis v1 in OpenSCAD")
    git("checkout", "-qb", "pid-tuning")
    git("add", "firmware")
    git("commit", "-qm", "PID loop with plotter output")
    git("checkout", "-q", "main")
    git("add", "bom.csv")
    git("commit", "-qm", "Bill of materials")
    git("merge", "-q", "--no-ff", "pid-tuning", "-m", "Merge PID tuning")
    with open(os.path.join(d, "notes", "build-log.md"), "a") as f:
        f.write("\nRun 4 tomorrow: try Kd = 4.5.\n")
    return d


def fullscreen(s):
    """niri: fullscreen the app's window by id. Otherwise ask WebDriver."""
    pid_app = None
    for _ in range(40):
        try:
            wins = json.loads(subprocess.run(["niri", "msg", "--json", "windows"], capture_output=True, text=True).stdout or "[]")
        except FileNotFoundError:
            wins = []
        for w in wins:
            if "Maker" in (w.get("title") or "") or "makers" in (w.get("app_id") or "").lower():
                pid_app = w["id"]
        if pid_app is not None:
            subprocess.run(["niri", "msg", "action", "fullscreen-window", "--id", str(pid_app)], check=False)
            time.sleep(1.5)
            return f"niri window {pid_app}"
        time.sleep(0.25)
    try:
        s.cmd("POST", "/window/fullscreen", {})
        return "webdriver"
    except Exception as e:  # noqa: BLE001
        return f"not fullscreen ({e})"


def main():
    os.makedirs(OUT, exist_ok=True)
    proj = demo_project()
    print("demo project:", proj)
    data_home = tempfile.mkdtemp(prefix="mn-shots-data-")
    os.environ["XDG_DATA_HOME"] = data_home
    os.environ["XDG_CONFIG_HOME"] = tempfile.mkdtemp(prefix="mn-shots-config-")
    # A stand-in Renode that streams the robot's PID telemetry, so the serial plotter has data.
    fake = os.path.join(tempfile.mkdtemp(prefix="mn-shots-bin-"), "renode")
    with open(fake, "w") as f:
        f.write(r"""#!/usr/bin/env python3
import math, re, socket, sys, time
port = int(re.search(r"CreateServerSocketTerminal (\d+)", open(sys.argv[-1]).read()).group(1))
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("127.0.0.1", port)); s.listen(1)
c, _ = s.accept()
t = 0.0
while True:
    e = 600 * math.sin(t) * math.exp(-0.05 * (t % 20)) + 40 * math.sin(7 * t)
    c.sendall(("error:%.1f,turn:%.1f\r\n" % (e, 0.6 * e)).encode()); t += 0.08; time.sleep(0.03)
""")
    os.chmod(fake, 0o755)
    os.environ["MN_RENODE"] = fake
    os.makedirs(os.path.join(proj, "build"), exist_ok=True)
    open(os.path.join(proj, "build", "line_follower.elf"), "w").write("ELF")

    driver = subprocess.Popen([run.DRIVER, "--port", "4444"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=dict(os.environ))
    time.sleep(1.5)
    s = None
    shots = []
    try:
        s = run.Session()
        s.wait("return document.readyState==='complete' && !!document.querySelector('.shell')", 20, "shell")
        print("window:", fullscreen(s))
        s.js("localStorage.setItem('mn.gfx.tested','1'); localStorage.setItem('mn.md.default','read');")

        def shot(name, settle=1.0, strip_start=False):
            time.sleep(settle)
            # Let toasts fade so they don't cover the view.
            end = time.time() + 8
            while time.time() < end and s.js("return (document.querySelector('.toasts')?.innerText||'').trim().length"):
                time.sleep(0.3)
            if strip_start:
                s.js("const st=document.querySelector('.strip'); if(st) st.scrollLeft=0;")
                time.sleep(0.5)
            import base64
            png = base64.b64decode(s.cmd("GET", "/screenshot"))
            with open(os.path.join(OUT, f"{name}.png"), "wb") as f:
                f.write(png)
            shots.append(name)
            print("saved", name)

        def step(name, fn):
            try:
                fn()
            except Exception as e:  # noqa: BLE001 - keep capturing the rest
                print(f"skipped {name}: {e}")

        def close_all(dock=False):
            for _ in range(12):
                if not s.js("return document.querySelectorAll('section.col').length"):
                    break
                s.chord("W")
                time.sleep(0.25)
            hide = "[...document.querySelectorAll('.dock button')].find(b=>b.title.startsWith('Hide the dock'))"
            if not dock:
                s.js(f"{hide}?.click()")
            time.sleep(0.3)

        def col_button(colname, label):
            c = run.col(colname)
            s.wait(f"return [...({c})?.querySelectorAll('button')||[]].some(b=>b.textContent.trim()==={json.dumps(label)})", 10, f"{label} in {colname}")
            s.js(f"[...({c}).querySelectorAll('button')].find(b=>b.textContent.trim()==={json.dumps(label)}).click()")

        def open_file(path):
            parts = path.split("/")
            for i, p in enumerate(parts):
                sel = f"[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==={json.dumps(p)})"
                s.wait(f"return !!{sel}", 8, p)
                if i < len(parts) - 1 and s.js(f"return {sel}.querySelector('.icon')?.textContent==='▸'"):
                    s.js(f"{sel}.click()")
                    time.sleep(0.3)
                elif i == len(parts) - 1:
                    s.js(f"{sel}.click()")

        # 1. Welcome (no project).
        s.js("localStorage.removeItem('mn.lastProject'); location.reload();")
        time.sleep(1.5)
        step("welcome", lambda: (s.wait("return !!document.querySelector('[data-workspaces]')", 10, "welcome"), shot("welcome")))

        # Open the demo project.
        s.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload();", proj)
        time.sleep(2)
        s.wait("return document.querySelector('header .crumb strong')?.textContent.trim()==='Line Follower'", 15, "project")
        time.sleep(1)
        s.js("[...document.querySelectorAll('.dock button')].find(b=>b.title.startsWith('Hide the dock'))?.click()")

        def notes():
            open_file("notes/build-log.md")
            s.wait("return !!document.querySelector('.preview.full h1')", 10, "rendered note")
            shot("notes")
        step("notes", notes)

        def kanban():
            close_all()
            open_file("notes/plan.md")
            col_button("plan.md", "Board")
            s.wait("return document.body.innerText.includes('Tune PID on the S-bend') && !!document.querySelector('.kanban, [class*=board]')", 10, "board")
            s.js("const c=[...document.querySelectorAll('section.col')]; if(c.length>1) c[0].querySelector('.col-close')?.click();")
            shot("kanban")
        step("kanban", kanban)

        def mindmap():
            close_all()
            open_file("notes/plan.md")
            col_button("plan.md", "Map")
            time.sleep(1)
            s.js("const c=[...document.querySelectorAll('section.col')]; if(c.length>1) c[0].querySelector('.col-close')?.click();")
            shot("mindmap", 1.5)
        step("mindmap", mindmap)

        def cad():
            close_all()
            open_file("cad/chassis.scad")
            col_button("chassis.scad", "3D")
            s.wait("return document.body.innerText.includes('Manifold') || document.body.innerText.includes(' ms ')", 60, "render")
            shot("cad", 3, strip_start=True)
        step("cad", cad)

        def code():
            close_all()
            open_file("firmware/line_follower/line_follower.ino")
            s.wait("return !!document.querySelector('section.col .cm-content')", 10, "editor")
            shot("code")
        step("code", code)

        def tasks():
            close_all()
            s.chord("T")
            s.wait("return document.body.innerText.includes('Ultrasonic bumper')", 10, "tasks")
            s.chord("C")
            shot("tasks-calendar", 1.5)
        step("tasks-calendar", tasks)

        def vcs():
            close_all()
            s.chord("G")
            s.wait("return document.body.innerText.includes('Merge PID tuning')", 15, "history")
            shot("version-control", 1.5)
        step("version-control", vcs)

        def plotter():
            close_all(dock=True)
            s.chord("M")
            s.key("Ctrl+Shift+L")
            lc = run.col("Lab tools")
            s.wait(f"return !!{lc}", 5, "lab")
            s.js(f"const sel={lc}.querySelector('select'); sel.value='sim'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            s.wait("return !!document.querySelector('[aria-label=\"Simulator\"]')", 5, "sim")
            fill = lambda label, v: s.js("const i=[...document.querySelectorAll(`[aria-label=\"${arguments[0]}\"]`)].pop(); i.value=arguments[1]; i.dispatchEvent(new Event('input',{bubbles:true})); i.dispatchEvent(new Event('change',{bubbles:true}));", label, v)
            fill("Simulator", "renode")
            time.sleep(0.3)
            fill("Simulated board", "arduino_nano_33_ble")
            fill("Firmware file", "build/line_follower.elf")
            fill("ELF file", "build/line_follower.elf")
            run.Session.click_button(s, "Run simulation", lc)
            s.js("const d=document.querySelector('.dock'); if(!d || getComputedStyle(d).display==='none') [...document.querySelectorAll('footer .dockbtn')].find(b=>b.textContent.includes('dock'))?.click();")
            time.sleep(0.5)
            s.js("[...document.querySelectorAll('.dock .tab .tl')].find(b=>b.textContent.trim().startsWith('Serial'))?.click()")
            s.wait("return (document.querySelector('[data-sim-output]')?.textContent||'').includes('turn:')", 20, "telemetry")
            shot("simulator-plotter", 4)
            run.Session.click_button(s, "Stop", lc)
        step("simulator-plotter", plotter)

        def calculators():
            close_all()
            s.key("Ctrl+Shift+L")
            lc = run.col("Lab tools")
            s.wait(f"return !!{lc}", 5, "lab")
            s.js(f"const sel={lc}.querySelector('select'); sel.value='calc'; sel.dispatchEvent(new Event('change',{{bubbles:true}}));")
            shot("lab-calculators", 1.5)
        step("lab-calculators", calculators)

        def vault():
            close_all()
            # A small vault with two archived projects, made with the app's own commands.
            vp = os.path.join(tempfile.mkdtemp(prefix="mn-shots-vault-"), "makers_project_vault.vhdx")
            s.key("Ctrl+Alt+V")
            vc = run.col("Project vault")
            s.wait(f"return !!{vc}", 5, "vault")
            r = s.cmd("POST", "/execute/async", {"script": "const [p, done]=arguments; window.__TAURI_INTERNALS__.invoke('pvault_create',{path:p, opts:{size_gb:64, layout:'packed', compression:'zstd', level:3, dedup:true, encryption:'none', key:'passphrase'}, passphrase:null}).then(v=>done({ok:v}),e=>done({err:String(e)}));", "args": [vp]})
            assert "ok" in r, r
            for src, name, note in [(proj, "Line Follower", "v1 robot, PID tuned"), (os.path.join(ROOT, "crates", "mn-vhdx"), "VHDX library", "reference code")]:
                s.cmd("POST", "/execute/async", {"script": "const [a,b,c,done]=arguments; window.__TAURI_INTERNALS__.invoke('pvault_archive',{src:a,name:b,dropRebuildable:true,note:c,removeSource:false}).then(v=>done(v),e=>done(String(e)));", "args": [src, name, note]})
                time.sleep(2)
            s.js(f"{vc}.querySelector('.col-close')?.click()")
            s.key("Ctrl+Alt+V")
            vc = run.col("Project vault")
            s.wait(f"return ({vc}?.innerText||'').includes('VHDX library')", 15, "projects")
            s.js(f"[...{vc}.querySelectorAll('[data-vault-projects] button')].find(b=>b.textContent.includes('Line Follower')).click()")
            time.sleep(0.6)
            fill = lambda v: s.js(f"const i={vc}.querySelector('[aria-label=\"Search vault\"]'); i.value=arguments[0]; i.dispatchEvent(new Event('input',{{bubbles:true}}));", v)
            fill("TB6612")
            run.Session.click_button(s, "Search", vc)
            shot("project-vault", 1.5)
        step("project-vault", vault)

        def settings():
            close_all()
            s.chord("S")
            shot("settings", 1.2)
        step("settings", settings)
    finally:
        if s:
            s.close()
        driver.terminate()
        subprocess.run(["pkill", "-f", run.APP], check=False)
    print(f"\n{len(shots)} screenshots in {OUT}: {', '.join(shots)}")


if __name__ == "__main__":
    main()
