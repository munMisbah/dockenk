#!/usr/bin/env python3
"""Uji inventori read-only pada binary TUI di PTY Linux nyata dengan API Docker fixture lokal."""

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
import termios
import threading
import time

from terminal_test_support import Screen, activate_terminal


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    binary = str(pathlib.Path(parser.parse_args().binary).resolve(strict=True))
    phase = "initial"
    stop = threading.Event()
    requests = []
    first_id, second_id = "1" * 64, "2" * 64

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            requests.append(("GET", self.path))
            path = self.path.split("?", 1)[0]
            current = phase
            if path.endswith("/events"):
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Transfer-Encoding", "chunked")
                self.end_headers()
                self.wfile.flush()
                stop.wait()
                return
            status = 200
            if path.endswith("/version"):
                data = {"Version": "inventory-fixture", "ApiVersion": "1.47", "MinAPIVersion": "1.24"}
            elif path.endswith("/containers/json") or path.endswith("/images/json"):
                data = []
            elif path.endswith("/system/df"):
                data = {}
            elif path.endswith("/networks"):
                if current == "denied":
                    status, data = 403, {"message": "fixture denied networks"}
                elif current == "empty":
                    data = []
                else:
                    data = [{"Id": first_id, "Name": "fixture_net_A", "Driver": "bridge", "Scope": "local", "EnableIPv6": True,
                             "IPAM": {"Config": [{"Subnet": "172.29.0.0/24", "Gateway": "172.29.0.1"}, {"Subnet": "fd55::/64"}]}}]
                    if current not in ("removed", "partial"):
                        data.append({"Id": second_id, "Name": "fixture_net_0" if current == "renamed" else "fixture_net_Z", "Driver": "bridge"})
            elif path.endswith("/volumes"):
                data = {"Volumes": [{"Name": "fixture_volume", "Driver": "local", "Scope": "local",
                        "Mountpoint": "/var/lib/docker/volumes/" + "long-segment/" * 15 + "fixture_volume/_data", "Labels": {}, "Options": {}}], "Warnings": []}
                if current in ("partial", "empty"):
                    data["Volumes"] = []
                    data["Warnings"] = ["fixture_partial"] if current == "partial" else []
            else:
                self.send_error(404)
                return
            body = json.dumps(data).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def rejected(self):
            requests.append((self.command, self.path))
            self.send_error(405)

        do_POST = do_DELETE = do_PUT = do_PATCH = rejected

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
    thread.start()
    master, slave = pty.openpty()
    original = termios.tcgetattr(slave)
    size = (36, 120)
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", *size, 0, 0))
    process = subprocess.Popen([binary, "--no-config", "--colors", "none", "--icons", "ascii", "--host", f"http://127.0.0.1:{server.server_port}"],
                               stdin=slave, stdout=slave, stderr=slave, preexec_fn=activate_terminal,
                               env={**os.environ, "TERM": "xterm-256color"})
    output = bytearray()
    screen = Screen(*size)

    def read_for(duration):
        deadline = time.monotonic() + duration
        while time.monotonic() < deadline:
            if select.select([master], [], [], min(0.02, max(0, deadline - time.monotonic())))[0]:
                data = os.read(master, 65536)
                output.extend(data)
                screen.feed(data)

    def until(token, timeout=5):
        deadline = time.monotonic() + timeout
        while not (token in output if token.startswith(b"\x1b") else token.decode() in screen.text()):
            if process.poll() is not None:
                raise AssertionError(f"TUI exited before {token!r}: {process.returncode}")
            if time.monotonic() >= deadline:
                raise AssertionError(f"missing rendered token {token!r}; last screen:\n{screen.text()}")
            read_for(0.02)

    def resize(rows, columns):
        nonlocal size
        size = rows, columns
        screen.resize(rows, columns)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
        os.kill(process.pid, signal.SIGWINCH)

    def redraw():
        output.clear()
        resize(*( (40, 160) if size == (36, 120) else (36, 120) ))
        until(b"\x1b[2J")
        read_for(0.1)

    def send(keys):
        os.write(master, keys)
        read_for(0.1)

    try:
        until(b"inventory-fixture")
        send(b"5]")
        redraw()
        until(b"fixture_net_A")
        until(b"fixture_net_Z")
        assert not any(method != "GET" for method, _ in requests)
        print("PASS resource inventory: global networks appear with no selected container", flush=True)

        send(b"\x1b[H\r")
        redraw()
        until(b"Network details")
        until(b"172.29.0.0/24")
        until(b"fd55::/64")
        send(b"\x1bOP")
        redraw()
        until(b"Help")
        send(b"\x1b")
        redraw()
        until(b"Network details")
        send(b"\x1b")
        send(b"\x1b[F\r")
        phase = "renamed"
        send(b"\x1b[15~")
        redraw()
        until(b"fixture_net_0")
        until(second_id.encode())
        phase = "removed"
        send(b"\x1b[15~")
        redraw()
        until(b"Resource no longer in latest inventory")
        print("PASS resource inventory: stable-ID details, IPAM, Help return, and removal during refresh", flush=True)

        send(b"\x1b")
        send(b"]")
        send(b"\r")
        redraw()
        until(b"Volume details")
        until(b"Mountpoint")
        resize(36, 120)
        read_for(0.1)
        for _ in range(100):
            os.write(master, b"\x1b[C")
        read_for(0.1)
        redraw()
        until(b"/_data")
        output.clear()
        resize(9, 39)
        until(b"40x10")
        send(b"dy\r")
        assert process.poll() is None
        send(b"\x1b")
        redraw()
        until(b"fixture_volume")
        print("PASS resource inventory: long volume paths and undersized-detail guard", flush=True)

        send(b"[")
        phase = "denied"
        send(b"\x1b[15~")
        redraw()
        until(b"cached")
        until(b"fixture_net_A")
        send(b"]")
        phase = "partial"
        send(b"\x1b[15~")
        redraw()
        until(b"Partial:")
        assert "(no volumes)" not in screen.text()
        phase = "empty"
        send(b"\x1b[15~")
        redraw()
        until(b"(no volumes)")
        assert all(method == "GET" for method, _ in requests), requests
        print("PASS resource inventory: endpoint errors retain cache; partial and empty inventories are distinct; GET-only", flush=True)

        send(b"q")
        deadline = time.monotonic() + 5
        while process.poll() is None:
            if time.monotonic() >= deadline:
                raise AssertionError("TUI did not exit cleanly")
            read_for(0.02)
        while select.select([master], [], [], 0)[0]:
            output.extend(os.read(master, 65536))
        assert process.returncode == 0
        assert termios.tcgetattr(slave) == original
        assert b"\x1b[?1049l" in output and b"\x1b[?2004l" in output
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=5)
        os.close(master)
        os.close(slave)
        stop.set()
        server.shutdown()
        server.server_close()
        thread.join(timeout=1)


if __name__ == "__main__":
    main()
