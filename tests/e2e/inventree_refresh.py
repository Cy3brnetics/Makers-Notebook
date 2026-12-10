"""Run a freshly built desktop binary on a display. Uses three one-minute worker ticks."""
import json
import os
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import ExitStack, closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit


def site(stack, name):
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def handle_request(self):
            requests.append((self.command, urlsplit(self.path).path, self.headers.get("Authorization")))
            self.send_response(503 if name == "failing" else 200)
            self.end_headers()
            self.wfile.write(json.dumps([{
                "pk": 1, "IPN": name, "name": name, "in_stock": 7 if len(requests) == 1 else 11,
            }]).encode())

        def __getattr__(self, key):
            if key.startswith("do_"):
                return self.handle_request
            raise AttributeError(key)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    stack.callback(server.server_close)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return f"http://127.0.0.1:{server.server_port}", requests


def main(binary):
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        env = os.environ.copy()
        for key in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
            env[key] = str(Path(tmp, key))
            Path(env[key]).mkdir()
        data = Path(env["XDG_DATA_HOME"], "dev.makersnotebook.app")
        data.mkdir()
        db = data / "inventory/inventory.db"
        sites = {name: site(stack, name) for name in ("healthy", "failing", "disabled")}
        schedule = {sites[name][0]: 1 for name in ("healthy", "failing")}
        config = {"inventree_sites": {url: name for name, (url, _) in sites.items()},
                  "refresh_minutes": {str(db): schedule}}
        settings = data / "inventory-integrations.json"

        def save():
            staging = settings.with_suffix(".tmp")
            staging.write_text(json.dumps(config))
            staging.replace(settings)

        save()
        app = subprocess.Popen([binary], cwd=tmp, env=env, start_new_session=True)
        try:
            def wait(check):
                deadline = time.monotonic() + 85
                while time.monotonic() < deadline:
                    assert app.poll() is None, f"desktop exited with {app.returncode}"
                    if check():
                        return
                    time.sleep(0.1)
                raise AssertionError(f"worker timed out: {sites}")

            def imported():
                if not db.exists():
                    return False
                with closing(sqlite3.connect(db)) as connection:
                    return connection.execute(
                        "SELECT sku, quantity FROM parts JOIN lots ON parts.id = lots.part_id"
                    ).fetchall() == [("healthy", 7)]

            wait(lambda: sites["healthy"][1] and sites["failing"][1] and imported())
            wait(lambda: len(sites["healthy"][1]) == 2 and len(sites["failing"][1]) == 2)
            del schedule[sites["healthy"][0]]
            save()
            wait(lambda: len(sites["failing"][1]) >= 3)
            # Let sibling requests from this tick reach their independent listeners.
            time.sleep(1)
            assert imported(), "refresh overwrote local stock on mismatch"
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
            app.wait(timeout=10)
        for name, count in (("healthy", 2), ("failing", 3), ("disabled", 0)):
            actual = sites[name][1]
            assert actual == [("GET", "/api/part/", f"Token {name}")] * count, actual
        print("PASS: healthy imported 7, preserved 7 on remote mismatch, then disabled. Failing returned 503 three times, disabled received 0 requests, 0 writes")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
