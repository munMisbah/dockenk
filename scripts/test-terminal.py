#!/usr/bin/env python3
"""Uji lifecycle terminal donk pada PTY Linux terisolasi, tanpa dependency Python tambahan."""

import argparse
import fcntl
import os
import pathlib
import pty
import select
import signal
import struct
import subprocess
import termios
import time


def activate_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def check_terminal(binary, trigger):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 120, 0, 0))
    original = termios.tcgetattr(slave)
    environment = os.environ.copy()
    environment["TERM"] = "xterm-256color"
    process = subprocess.Popen(
        [binary, "--no-config", "--colors", "none", "--icons", "ascii"],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        env=environment,
        preexec_fn=activate_terminal,
    )
    output = bytearray()

    def read_output(wait):
        if select.select([master], [], [], wait)[0]:
            output.extend(os.read(master, 65536))

    try:
        deadline = time.monotonic() + 5
        while (
            termios.tcgetattr(slave)[3] & (termios.ICANON | termios.ECHO)
            or b"\x1b[?1049h" not in output
            or b"\x1b[?2004h" not in output
        ):
            if process.poll() is not None:
                raise AssertionError(f"{trigger}: donk exited before entering the TUI")
            if time.monotonic() >= deadline:
                raise AssertionError(f"{trigger}: raw mode/alternate screen/paste did not activate")
            read_output(0.02)

        for rows, columns in [(24, 80), (36, 120)]:
            fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
            read_output(0.05)

        if trigger in ("q", "Ctrl+Q"):
            os.write(master, b"q" if trigger == "q" else b"\x11")
            accepted_codes = {0}
        else:
            number = getattr(signal, trigger)
            process.send_signal(number)
            accepted_codes = {0, 128 + number}

        deadline = time.monotonic() + 5
        while process.poll() is None:
            if time.monotonic() >= deadline:
                raise AssertionError(f"{trigger}: donk did not exit")
            read_output(0.02)
        while select.select([master], [], [], 0)[0]:
            read_output(0)

        if process.returncode not in accepted_codes:
            raise AssertionError(f"{trigger}: unexpected exit status {process.returncode}")
        if termios.tcgetattr(slave) != original:
            raise AssertionError(f"{trigger}: termios was not restored")
        for sequence, mode in [
            (b"\x1b[?1049l", "alternate screen"),
            (b"\x1b[?2004l", "bracketed paste"),
            (b"\x1b[?1000l", "mouse capture"),
            (b"\x1b[?25h", "cursor visibility"),
        ]:
            if sequence not in output:
                raise AssertionError(f"{trigger}: {mode} was not restored")
        print(f"PASS {trigger}: exit after resize restores terminal modes")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=5)
        os.close(master)
        os.close(slave)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, help="Path binary donk yang sudah dibangun")
    args = parser.parse_args()
    binary = str(pathlib.Path(args.binary).resolve(strict=True))
    rejected = subprocess.run(
        [binary, "--no-config"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=5,
        check=False,
    )
    if rejected.returncode == 0 or b"tty" not in rejected.stderr.lower():
        raise AssertionError("Non-TTY startup must fail with a TTY diagnostic")
    if b"\x1b" in rejected.stdout + rejected.stderr:
        raise AssertionError("Non-TTY startup emitted terminal escape sequences")
    print("PASS non-TTY: clean rejection without escape sequences")
    for trigger in ["q", "Ctrl+Q", "SIGINT", "SIGTERM", "SIGHUP"]:
        check_terminal(binary, trigger)


if __name__ == "__main__":
    main()
