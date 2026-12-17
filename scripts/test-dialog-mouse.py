#!/usr/bin/env python3
"""Uji klik Compose/Pull Image pada PTY nyata, dengan API/CLI fixture lokal terisolasi."""

import argparse
import http.server
import json
import os
import pathlib
import sys
import tempfile
import threading
from urllib.parse import parse_qs, urlsplit

from terminal_test_support import TerminalApp


COMPOSE_TITLE = "Compose: mousefixture"
PULL_TITLE = "Pull Docker Image"


class Fixture:
    def __init__(self, root):
        self.root = root
        self.pulls = []
        self.requests = []
        self.log_payload = b""
        self.log_content_type = "application/vnd.docker.raw-stream"
        self.stop = threading.Event()
        (root / "compose.yaml").write_text("services: {}\n")
        (root / "bin").mkdir()
        executable = root / "bin" / "docker"
        executable.write_text(f"#!{sys.executable}\n" + '''import json
import os
import pathlib
import sys
root = pathlib.Path(os.environ["DONK_MOUSE_FIXTURE"])
with (root / "compose-calls.jsonl").open("a") as stream:
    stream.write(json.dumps({"argv": sys.argv[1:], "cwd": os.getcwd()}) + "\\n")
print("Fixture Compose operation completed", flush=True)
''')
        executable.chmod(0o700)
        fixture = self
        container_id = "f" * 64
        summary = {
            "Id": container_id, "Names": ["/mousefixture-worker"], "Image": "fixture:latest",
            "ImageID": "sha256:" + "a" * 64, "State": "running", "Status": "Up", "Created": 0,
            "Ports": [], "Labels": {
                "com.docker.compose.project": "mousefixture",
                "com.docker.compose.service": "worker",
                "com.docker.compose.project.working_dir": str(root),
                "com.docker.compose.project.config_files": str(root / "compose.yaml"),
            },
        }

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def respond(self, data, status=200, raw=False):
                body = data if raw else json.dumps(data).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                try:
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def do_GET(self):
                fixture.requests.append(("GET", self.path))
                path = urlsplit(self.path).path
                if path.endswith("/events"):
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Transfer-Encoding", "chunked")
                    self.end_headers()
                    self.wfile.flush()
                    fixture.stop.wait()
                    return
                if path.endswith("/version"):
                    data = {"Version": "mouse-fixture", "ApiVersion": "1.47", "MinAPIVersion": "1.24"}
                elif path.endswith("/containers/json"):
                    data = [summary]
                elif path.endswith("/images/json"):
                    data = [{
                        "Id": "sha256:" + f"{index + 1:064x}", "ParentId": "",
                        "RepoTags": [reference], "RepoDigests": [], "Created": 0,
                        "Size": 1024, "SharedSize": -1, "Labels": {}, "Containers": 0,
                    } for index, reference in enumerate(fixture.pulls)]
                elif path.endswith("/networks"):
                    data = []
                elif path.endswith("/volumes"):
                    data = {"Volumes": [], "Warnings": []}
                elif path.endswith("/system/df"):
                    data = {"LayersSize": 0, "Images": [], "Containers": [], "Volumes": [], "BuildCache": []}
                elif path.endswith(f"/containers/{container_id}/json"):
                    data = {"Id": container_id, "Name": "/mousefixture-worker", "State": {"Running": True, "Status": "running"}, "Config": {"Env": ["ALPHA=one", "BETA=two"]}, "Mounts": [], "NetworkSettings": {}}
                elif path.endswith("/stats"):
                    self.respond(b"", raw=True)
                    return
                elif path.endswith("/logs"):
                    self.send_response(200)
                    self.send_header("Content-Type", fixture.log_content_type)
                    self.send_header("Content-Length", str(len(fixture.log_payload)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    try:
                        self.wfile.write(fixture.log_payload)
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                    return
                else:
                    self.send_error(404)
                    return
                self.respond(data)

            def do_POST(self):
                fixture.requests.append(("POST", self.path))
                url = urlsplit(self.path)
                if url.path.endswith("/images/prune"):
                    fixture.prunes.append("images")
                    self.respond({"SpaceReclaimed": 1024})
                    return
                if url.path.endswith("/containers/prune"):
                    fixture.prunes.append("containers")
                    self.respond({"SpaceReclaimed": 0})
                    return
                if url.path.endswith("/networks/prune"):
                    fixture.prunes.append("networks")
                    self.respond({"SpaceReclaimed": 0})
                    return
                if not url.path.endswith("/images/create"):
                    self.send_error(405)
                    return
                parameters = parse_qs(url.query)
                image, tag = parameters["fromImage"][0], parameters.get("tag", [""])[0]
                fixture.pulls.append(image + (":" + tag if tag else ""))
                self.respond(b'{"status":"Pull complete","id":"owned-layer","progressDetail":{"current":1,"total":1}}\n', raw=True)

        self.prunes = []
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=1)

    def launch(self, binary, colors="none"):
        environment = dict(os.environ)
        environment.update(TERM="xterm-256color", HOME=str(self.root / "home"), XDG_CONFIG_HOME=str(self.root / "config"), DONK_MOUSE_FIXTURE=str(self.root), PATH=str(self.root / "bin") + os.pathsep + environment.get("PATH", ""))
        return TerminalApp(binary, ["--no-config", "--icons", "ascii", "--colors", colors, "--host", f"http://127.0.0.1:{self.server.server_port}"], environment)

    def commands(self):
        path = self.root / "compose-calls.jsonl"
        if not path.exists():
            return []
        return [json.loads(line) for line in path.read_text().splitlines(keepends=True) if line.endswith("\n")]

    def expect_command(self, app, count, suffix):
        app.wait_for(lambda: len(self.commands()) >= count, "Compose child operation")
        commands = self.commands()
        assert len(commands) == count, "A click executed more than once"
        call = commands[-1]
        assert call["argv"] == ["--host", f"tcp://127.0.0.1:{self.server.server_port}", "--tls=false", "compose", "-p", "mousefixture", "--project-directory", str(self.root), "-f", str(self.root / "compose.yaml"), *suffix], call
        assert call["cwd"] == str(self.root), call


def open_compose(app):
    app.send(b"1c")
    app.until(COMPOSE_TITLE.encode())


def closed(app, title):
    app.wait_for(lambda: title not in app.screen.text(), f"{title} to close")


def compose_mouse(app, fixture):
    for count, (label, suffix) in enumerate((("up -d", ["up", "-d"]), ("restart", ["restart"]), ("pull", ["pull"]), ("build", ["build"])), 1):
        open_compose(app)
        app.click_text(label)
        app.wait_for(lambda: any("> " + label in line for line in app.screen.text().splitlines()), "selected Compose row")
        assert len(fixture.commands()) == count - 1, "Selecting a row executed the stack"
        if count == 1:
            app.click_text("[ Close ]")
            closed(app, COMPOSE_TITLE)
            assert not fixture.commands(), "Close executed the stack"
            open_compose(app)
            app.click_text(label)
        app.click_text("[ Run ]")
        closed(app, COMPOSE_TITLE)
        fixture.expect_command(app, count, suffix)
    print("PASS Compose mouse: selection/Close do not execute; Run dispatches up, restart, pull, and build once with the captured target", flush=True)
    for cancel in ("keyboard", "mouse", None):
        open_compose(app)
        app.click_text("down")
        app.click_text("[ Run ]")
        app.until(b"Confirm Compose Down")
        assert len(fixture.commands()) == 4, "Down bypassed confirmation"
        if cancel == "keyboard":
            app.send(b"\r")
        elif cancel == "mouse":
            app.click_text("[ Cancel ]")
        else:
            app.click_text("[ Down ]")
        closed(app, "Confirm Compose Down")
        if cancel is not None:
            assert len(fixture.commands()) == 4, "Cancel executed down"
    fixture.expect_command(app, 5, ["down"])
    print("PASS Compose down: Enter defaults to Cancel; mouse Cancel preserves work; explicit Down never adds -v", flush=True)


def pull_mouse(app, fixture):
    app.send(b"p")
    app.until(PULL_TITLE.encode())
    app.click_text("[ Pull ]")
    app.until(b"Image reference cannot be empty")
    assert not fixture.pulls
    assert PULL_TITLE in app.screen.text()
    app.send(b"cancelme:1")
    app.click_text("[ Cancel ]")
    closed(app, PULL_TITLE)
    assert not fixture.pulls
    app.send(b"p")
    app.until(b"cancelme:1")
    app.send(b"\x15caf\xc3\xa9:1")
    app.until("café:1".encode())
    x, y = app.locate("café:1")
    app.click(x + 3, y)
    app.send(b"\x1b[3~")
    app.until(b"caf:1")
    app.click_text("[ Pull ]")
    closed(app, PULL_TITLE)
    app.wait_for(lambda: fixture.pulls == ["caf:1"], "UTF-8 edited pull reference")
    app.send(b"4z")
    app.until(b"caf:1")
    app.send(b"z")
    print("PASS Pull mouse: empty/Cancel send no request; UTF-8 caret editing pulls the intended image and refreshes Images", flush=True)
    app.send(b"p")
    app.until(PULL_TITLE.encode())
    app.send(b"alpine:old")
    app.until(b"alpine:old")
    x, y = app.locate("alpine:old")
    app.click(x + 7, y)
    app.click(x + 10, y, modifiers=4)
    app.send(b"3.23")
    app.until(b"alpine:3.23")
    app.click_text("[ Pull ]")
    closed(app, PULL_TITLE)
    app.wait_for(lambda: len(fixture.pulls) == 2, "Shift-click replacement pull")
    assert fixture.pulls[-1] == "alpine:3.23", fixture.pulls
    print("PASS Pull mouse: Shift-click selects a range and typing replaces only the selected tag", flush=True)
    app.send(b"p")
    app.until(PULL_TITLE.encode())
    reference = "registry.example.org/" + "namespace" * 7 + "/image:1"
    app.send(reference.encode())
    app.until(b"image:1")
    x, y = app.locate("image:1")
    app.click(x + 5, y)
    app.send(b"v2")
    app.until(b"imagev2:1")
    app.click_text("[ Pull ]")
    closed(app, PULL_TITLE)
    app.wait_for(lambda: len(fixture.pulls) == 3, "overflow-window edited pull")
    assert fixture.pulls[-1] == reference.replace("/image:", "/imagev2:"), fixture.pulls
    print("PASS Pull mouse: cursor mapping follows the scrolled input window and overflow gutters", flush=True)


def mouse_parity(app):
    x, y = app.locate("Explorer")
    app.click(x, y)
    app.until(b"[ZOOM: z to restore]")
    app.click(x, y)
    app.wait_for(
        lambda: "[ZOOM: z to restore]" not in app.screen.text(),
        "header click restored the Bento layout",
    )
    app.click_text("[p] Pull")
    app.until(PULL_TITLE.encode())
    app.send(b"\x1b")
    closed(app, PULL_TITLE)
    app.click_text("Filter")
    app.until(b"Filter: ")
    app.send(b"zzz")
    app.until(b"(no containers)")
    app.send(b"\x1b")
    app.wait_for(
        lambda: "Filter: " not in app.screen.text() and "(no containers)" not in app.screen.text(),
        "explorer filter cleared",
    )
    app.send(b"3")
    app.until(b"Live Logs & Inspector")
    app.send(b"\x06")
    app.until(b"Filter: ")
    app.send(b"\x1b")
    app.wait_for(lambda: "Filter: " not in app.screen.text(), "filter editor closed")
    app.send(b"]")
    app.until(b"BETA=two")
    app.send(b"y")
    app.wait_for(
        lambda: b"\x1b]52;c;QUxQSEE9b25l\x07" in app.output,
        "OSC 52 clipboard payload",
    )
    print(
        "PASS parity: card-header click toggles zoom; helper [p] Pull opens the dialog; filter chip opens the editor; Env y copies via OSC 52",
        flush=True,
    )


def prune_menu(app, fixture):
    app.send(b"P")
    app.until(b"Prune (P)")
    app.click_text("Networks")
    app.wait_for(
        lambda: any("> Networks" in line for line in app.screen.text().splitlines()),
        "selected prune scope",
    )
    assert not fixture.prunes, "Selecting a prune scope executed it"
    app.click_text("[ Run ]")
    app.until(b"Prune Unused Networks")
    app.send(b"\r")
    closed(app, "Prune Unused Networks")
    assert not fixture.prunes, "Default Enter executed the prune"
    app.send(b"P")
    app.until(b"Prune (P)")
    app.send(b"\r")
    app.until(b"Prune Images")
    app.send(b"\t")
    app.send(b"\r")
    closed(app, "Prune Images")
    app.wait_for(lambda: fixture.prunes == ["images"], "targeted prune request")
    print(
        "PASS prune: menu selection does not execute; default Enter cancels; explicit confirm prunes only Images",
        flush=True,
    )


def minimum_sizes(app, fixture):
    open_compose(app)
    old_run = app.locate("[ Run ]")
    app.resize(9, 39)
    app.until(b"40x10")
    app.send(b"\r ")
    app.click(*old_run)
    assert len(fixture.commands()) == 5, "Invisible Compose menu accepted an action"
    app.send(b"\x1b")
    app.resize(10, 40)
    app.read_for(0.1)
    open_compose(app)
    app.click_text("[ Run ]")
    fixture.expect_command(app, 6, ["up", "-d"])
    closed(app, COMPOSE_TITLE)
    app.resize(36, 120)
    app.read_for(0.1)
    app.send(b"p")
    app.until(PULL_TITLE.encode())
    app.send(b"guarded:1")
    old_pull = app.locate("[ Pull ]")
    for rows, columns in ((6, 40), (7, 39)):
        app.resize(rows, columns)
        app.until(b"40x7")
        app.send(b"\r")
        app.click(*old_pull)
        assert len(fixture.pulls) == 3, "Invisible Pull dialog accepted a request"
    app.send(b"\x1b")
    app.resize(7, 40)
    app.read_for(0.1)
    app.send(b"p")
    app.until(PULL_TITLE.encode())
    app.until(b"guarded:1")
    app.click_text("[ Pull ]")
    closed(app, PULL_TITLE)
    app.wait_for(lambda: len(fixture.pulls) == 4, "Pull at exactly 40x7")
    assert fixture.pulls[-1] == "guarded:1", fixture.pulls
    print("PASS dialog limits: hidden actions and old coordinates are rejected; Compose 40x10 and Pull 40x7 accept visible buttons", flush=True)
    app.resize(36, 120)
    app.read_for(0.1)


def log_highlight(binary, fixture):
    line = b'2026-12-18T10:00:00.000000000Z INFO user=alice "note": "hi" count=42 url=https://x.test/a\n'
    fixture.log_payload = b"\x01\x00\x00\x00" + len(line).to_bytes(4, "big") + line
    with fixture.launch(binary, colors="truecolor") as app:
        app.wait_for(lambda: b"alice" in app.output, "highlighted log text")
        for label, sgr in (
            ("key", b"\x1b[38;2;139;197;255"),
            ("number", b"\x1b[38;2;242;204;143"),
            ("string", b"\x1b[38;2;145;213;165"),
        ):
            assert sgr in app.output, f"log highlight missing {label} color"
        app.quit()
    print(
        "PASS log highlight: keys, numbers, and strings render distinct truecolor tokens on a real PTY",
        flush=True,
    )

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    binary = str(pathlib.Path(parser.parse_args().binary).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="donk-dialog-mouse-") as directory:
        with Fixture(pathlib.Path(directory)) as fixture:
            log_highlight(binary, fixture)
            with fixture.launch(binary) as app:
                app.until(b"mousefixture")
                compose_mouse(app, fixture)
                pull_mouse(app, fixture)
                mouse_parity(app)
                prune_menu(app, fixture)
                minimum_sizes(app, fixture)
                assert all(method == "GET" or (method == "POST" and (urlsplit(path).path.endswith("/images/create") or urlsplit(path).path.endswith("/images/prune"))) for method, path in fixture.requests), fixture.requests
                app.quit()


if __name__ == "__main__":
    main()
