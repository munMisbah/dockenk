#!/usr/bin/env python3
"""Uji konfirmasi keluar pada TUI nyata dengan API/CLI Compose fixture lokal, tanpa daemon Docker."""

import argparse
import fcntl
import http.server
import json
import os
import pathlib
import pty
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time


def activate_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    binary = str(pathlib.Path(parser.parse_args().binary).resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="donk-exit-confirm-") as name:
        directory = pathlib.Path(name)
        (directory / "compose.yaml").write_text("services: {}\n")
        (directory / "bin").mkdir()
        executable = directory / "bin/docker"
        executable.write_text(f"#!{sys.executable}\n" + r'''
import os
import pathlib
import sys
import time
if "compose" not in sys.argv or "up" not in sys.argv:
    raise SystemExit(64)
directory = pathlib.Path(os.environ["DONK_EXIT_FIXTURE"])
(directory / "pid").write_text(str(os.getpid()))
print("Compose fixture is running", flush=True)
count = 0
while True:
    count += 1
    (directory / "heartbeat.tmp").write_text(str(count))
    os.replace(directory / "heartbeat.tmp", directory / "heartbeat")
    time.sleep(0.02)
''')
        executable.chmod(0o700)
        stop = threading.Event()
        container_id = "f" * 64
        summary = {
            "Id": container_id, "Names": ["/exitfixture-worker"], "Image": "fixture:latest",
            "ImageID": "sha256:" + "a" * 64, "State": "running", "Status": "Up", "Created": 0,
            "Ports": [], "Labels": {
                "com.docker.compose.project": "exitfixture",
                "com.docker.compose.service": "worker",
                "com.docker.compose.project.working_dir": name,
                "com.docker.compose.project.config_files": str(directory / "compose.yaml"),
            },
        }

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_GET(self):
                path = self.path.split("?", 1)[0]
                if path.endswith("/events"):
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Transfer-Encoding", "chunked")
                    self.end_headers()
                    self.wfile.flush()
                    stop.wait()
                    return
                if path.endswith("/version"):
                    data = {"Version": "exit-fixture", "ApiVersion": "1.47", "MinAPIVersion": "1.24"}
                elif path.endswith("/containers/json"):
                    data = [summary]
                elif path.endswith("/images/json") or path.endswith("/networks"):
                    data = []
                elif path.endswith("/volumes"):
                    data = {"Volumes": [], "Warnings": []}
                elif path.endswith("/system/df"):
                    data = {"LayersSize": 0, "Images": [], "Containers": [], "Volumes": [], "BuildCache": []}
                elif path.endswith(f"/containers/{container_id}/json"):
                    data = {"Id": container_id, "Name": "/exitfixture-worker", "State": {"Running": True, "Status": "running"}, "Config": {"Env": []}, "Mounts": [], "NetworkSettings": {}}
                elif path.endswith("/stats") or path.endswith("/logs"):
                    data = None
                else:
                    self.send_error(404)
                    return
                body = b"" if data is None else json.dumps(data).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                try:
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        server.daemon_threads = True
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        thread.start()
        master, slave = pty.openpty()
        original = termios.tcgetattr(slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 120, 0, 0))
        environment = os.environ.copy()
        environment.update(TERM="xterm-256color", DONK_EXIT_FIXTURE=name, PATH=str(directory / "bin") + os.pathsep + environment.get("PATH", ""))
        process = subprocess.Popen(
            [binary, "--no-config", "--icons", "ascii", "--colors", "none", "--host", f"http://127.0.0.1:{server.server_port}"],
            stdin=slave, stdout=slave, stderr=slave, env=environment, preexec_fn=activate_terminal,
        )
        output = bytearray()
        size = (36, 120)

        def read_for(seconds):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                if select.select([master], [], [], min(0.02, max(0, deadline - time.monotonic())))[0]:
                    output.extend(os.read(master, 65536))

        def until(predicate, description, seconds=5):
            deadline = time.monotonic() + seconds
            while not predicate():
                if process.poll() is not None:
                    raise AssertionError(f"TUI exited during {description}: {process.returncode}")
                if time.monotonic() >= deadline:
                    raise AssertionError(f"Timed out waiting for {description}")
                read_for(0.02)

        def redraw(rows=None, columns=None):
            nonlocal size
            if rows is None:
                size = (40, 160) if size == (36, 120) else (36, 120)
            else:
                size = rows, columns
            read_for(0.02)
            output.clear()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
            process.send_signal(signal.SIGWINCH)
            until(lambda: b"\x1b[2J" in output, "full terminal redraw")
            read_for(0.08)
            return bytes(output)

        def prompt(chord=b"q"):
            os.write(master, chord)
            deadline = time.monotonic() + 5
            while b"incomplete" not in redraw():
                if time.monotonic() >= deadline:
                    raise AssertionError("Quit confirmation warning did not render")

        def heartbeat():
            return int((directory / "heartbeat").read_text())

        def work_continues(pid):
            before = heartbeat()
            until(lambda: heartbeat() >= before + 5, "Compose work continuing after Cancel")
            assert int((directory / "pid").read_text()) == pid, "Cancel must not restart the task"

        def running(pid):
            try:
                state = pathlib.Path(f"/proc/{pid}/stat").read_text().split(")", 1)[1].split()[0]
            except FileNotFoundError:
                return False
            return state != "Z"

        try:
            until(lambda: b"\x1b[?2004h" in output, "TUI startup")
            deadline = time.monotonic() + 5
            while b"exitfixture" not in redraw():
                if time.monotonic() >= deadline:
                    raise AssertionError("Compose fixture project did not render")
            os.write(master, b"1\x1b[Hc\r")
            until(lambda: (directory / "heartbeat").exists(), "Compose fixture startup")
            pid = int((directory / "pid").read_text())
            prompt()
            os.write(master, b"\r")
            work_continues(pid)
            assert b"incomplete" not in redraw(), "default Enter must dismiss via Cancel"
            print("PASS exit confirmation: default Enter cancels while the same Compose process keeps working")

            prompt(b"\x11")
            os.write(master, b"\x1b")
            work_continues(pid)
            assert b"incomplete" not in redraw(), "Esc must cancel"
            print("PASS exit confirmation: Ctrl+Q prompts and Esc preserves running work")

            prompt()
            small = redraw(7, 35)
            assert b"Resize" in small
            os.write(master, b"\ty\r")
            work_continues(pid)
            assert process.poll() is None
            os.write(master, b"\x1b")
            read_for(0.06)
            assert b"incomplete" not in redraw(36, 120)
            print("PASS exit confirmation: undersized terminal blocks confirmation and still allows Cancel")

            prompt()
            os.write(master, b"\t\r")
            deadline = time.monotonic() + 5
            while process.poll() is None:
                if time.monotonic() >= deadline:
                    raise AssertionError("confirmed quit did not finish")
                read_for(0.02)
            while select.select([master], [], [], 0)[0]:
                output.extend(os.read(master, 65536))
            assert process.returncode == 0
            deadline = time.monotonic() + 3
            while running(pid) and time.monotonic() < deadline:
                time.sleep(0.02)
            assert not running(pid), "confirmed quit must stop the Compose fixture child"
            assert termios.tcgetattr(slave) == original
            for sequence in [b"\x1b[?1049l", b"\x1b[?2004l", b"\x1b[?1000l", b"\x1b[?25h"]:
                assert sequence in output, "confirmed quit must restore terminal modes"
            print("PASS exit confirmation: explicit Quit stops the child and restores the terminal")
        finally:
            # A private session owns both the TUI and its fixture child.
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.wait(timeout=5)
            elif (directory / "pid").exists():
                pid = int((directory / "pid").read_text())
                try:
                    if os.getpgid(pid) == process.pid:
                        os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            os.close(master)
            os.close(slave)
            stop.set()
            server.shutdown()
            server.server_close()
            thread.join(timeout=1)


if __name__ == "__main__":
    main()
