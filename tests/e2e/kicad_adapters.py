"""Exercise the desktop hierarchy revision picker against real jj and Fossil checkouts."""
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

import run


def exercise(session, project, engine, env):
    shutil.copytree(Path(run.ROOT) / "tests/fixtures/kicad/hierarchy", project)
    (project / ".maker").mkdir()
    (project / ".maker/vcs_routing.json").write_text(json.dumps(
        {"routes": [{"path": "", "engine": engine}]}))

    def cli(*args):
        return subprocess.check_output([engine, *args], cwd=project, env=env, text=True).strip()

    if engine == "jj":
        cli("git", "init")
        cli("config", "set", "--repo", "user.name", "Fixture")
        cli("config", "set", "--repo", "user.email", "fixture@example.org")
    else:
        repo = str(project.parent / "fixture.fossil")
        cli("init", repo)
        cli("open", repo, "--keep")
        cli("add", "design.kicad_sch", "filter.kicad_sch", "channels")
    child = project / "channels/channel.kicad_sch"
    original = child.read_text()
    commit = ["commit", "--hash", "-m"] if engine == "fossil" else ["commit", "-m"]
    cli(*commit, "Initial hierarchy")
    child.write_text(original.replace("R11", "R10"))
    result = cli(*commit, "Change left instance only")
    revision = (cli("log", "-r", "@-", "--no-graph", "-T", "commit_id") if engine == "jj"
                else result.split("New_Version: ", 1)[1].split()[0])
    assert re.fullmatch(r"[0-9a-f]{40,64}", revision), revision
    child.write_text(original)
    cli(*commit, "Restore left instance")

    session.js("localStorage.setItem('mn.lastProject', arguments[0]); location.reload()", str(project))
    file = "[...document.querySelectorAll('.rail button')].find(b=>b.querySelector('.name')?.textContent.trim()==='design.kicad_sch')"
    session.wait(f"return !!{file}", 30, "schematic in tree")
    session.js(f"{file}.click()")
    viewer = run.col("design.kicad_sch")
    session.wait(f"return !!{viewer}?.querySelector('.view svg')")
    session.click_button("Diff vs…", viewer)
    picker = viewer + ".querySelector('select[aria-label=Revision]')"
    session.wait(f"return {picker} && !{picker}.disabled && [...{picker}.options].some(o=>o.value==='{revision}')")
    session.js(f"const el={picker}; el.value=arguments[0]; el.dispatchEvent(new Event('change',{{bubbles:true}}))", revision)
    for sheet, identical in [("Left", False), ("Right", True)]:
        session.wait(f"return !{picker}.disabled")
        session.click_button(sheet, viewer)
        session.wait(f"return !{picker}.disabled && !!{viewer}.querySelector('.sum')")
        summary = session.js(f"return {viewer}.querySelector('.sum').textContent")
        assert ("No differences" in summary) == identical, (engine, sheet, summary)
        session.click_button("design.kicad_sch", viewer)

    def counts(path, branch):
        reply = session.invoke("kicad_diff_rev", {"path": path, "branch": [branch], "rev": revision})
        assert "ok" in reply, reply
        return reply["ok"]["summary"]["stats"]["symbol"]

    design = project / "design.kicad_sch"
    source = design.read_text()
    design.write_text(source.replace("(uuid right)", "(uuid added)"))
    assert counts(design.name, "right")["removed"] > 0
    assert counts(design.name, "added")["added"] > 0
    design.unlink()
    assert counts(design.name, "left")["removed"] > 0
    (project / "new.kicad_sch").write_text(source)
    assert counts("new.kicad_sch", "left")["added"] > 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp) / "home"
        home.mkdir()
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=tmp + "/config",
                   XDG_DATA_HOME=tmp + "/data", XDG_STATE_HOME=tmp + "/state",
                   XDG_CACHE_HOME=tmp + "/cache")
        run.BASE = "http://127.0.0.1:4486"
        driver = subprocess.Popen([run.DRIVER, "--port", "4486", "--native-port", "4487"], env=env)
        try:
            time.sleep(1)
            session = run.Session()
            try:
                for engine in ("jj", "fossil"):
                    exercise(session, Path(tmp) / engine, engine, env)
                    print("PASS", engine, flush=True)
            finally:
                session.close()
        finally:
            driver.terminate()
            driver.wait(timeout=10)
