"""Observe the real TUI through a private Linux PTY; never modify application state."""

import codecs
import fcntl
import os
import pty
import re
import select
import signal
import struct
import subprocess
import termios
import time
import unicodedata


class Screen:
    """Observe crossterm cursor/erase output, including incremental redraws."""
    CSI = re.compile(r"\x1b\[([0-?]*)([ -/]*)([@-~])")

    def __init__(self, rows, columns):
        self.decoder = codecs.getincrementaldecoder("utf-8")()
        self.pending = ""
        self.row = self.column = 0
        self.saved = (0, 0)
        self.resize(rows, columns)

    def resize(self, rows, columns):
        self.rows, self.columns = rows, columns
        old = getattr(self, "cells", [])
        self.cells = [(old[row][:columns] + [" "] * columns)[:columns] if row < len(old) else [" "] * columns for row in range(rows)]
        self.row = min(self.row, rows - 1)
        self.column = min(self.column, columns - 1)
        self.saved = (min(self.saved[0], rows - 1), min(self.saved[1], columns - 1))

    def text(self):
        return "\n".join("".join(row) for row in self.cells)

    def feed(self, data):
        data = self.pending + self.decoder.decode(data)
        cursor = 0
        while cursor < len(data):
            if data[cursor] == "\x1b":
                if len(data) - cursor < 2:
                    break
                if data[cursor + 1] == "]":
                    # OSC (clipboard/title): consume until BEL or ST.
                    bel = data.find("\x07", cursor + 2)
                    st = data.find("\x1b\\", cursor + 2)
                    if bel < 0 and st < 0:
                        break
                    if bel >= 0 and (st < 0 or bel < st):
                        cursor = bel + 1
                    else:
                        cursor = st + 2
                    continue
                if data[cursor + 1] == "[":
                    match = self.CSI.match(data, cursor)
                    if match is None:
                        break
                    parameters, _, command = match.groups()
                    if command in "mhlqntc":
                        cursor = match.end()
                        continue
                    values = [int(part or 0) for part in parameters.lstrip("?>=<").split(";")]
                    amount = values[0] or 1
                    if command in ("H", "f"):
                        self.row = max(0, min(self.rows - 1, amount - 1))
                        self.column = max(0, min(self.columns - 1, (values[1] if len(values) > 1 and values[1] else 1) - 1))
                    elif command == "G":
                        self.column = min(self.columns - 1, amount - 1)
                    elif command == "d":
                        self.row = min(self.rows - 1, amount - 1)
                    elif command in ("A", "B", "E", "F"):
                        self.row = min(self.rows - 1, max(0, self.row + (amount if command in ("B", "E") else -amount)))
                        if command in ("E", "F"):
                            self.column = 0
                    elif command in ("C", "D"):
                        self.column = min(self.columns - 1, max(0, self.column + (amount if command == "C" else -amount)))
                    elif command == "J":
                        for row in range(self.rows):
                            for column in range(self.columns):
                                if values[0] in (2, 3) or (values[0] == 0 and (row, column) >= (self.row, self.column)) or (values[0] == 1 and (row, column) <= (self.row, self.column)):
                                    self.cells[row][column] = " "
                    elif command == "K":
                        for column in range(self.columns):
                            if values[0] == 2 or (values[0] == 0 and column >= self.column) or (values[0] == 1 and column <= self.column):
                                self.cells[self.row][column] = " "
                    elif command == "s":
                        self.saved = self.row, self.column
                    elif command == "u":
                        self.row, self.column = self.saved
                    else:
                        raise AssertionError(f"unsupported terminal output: {match.group()!r}")
                    cursor = match.end()
                    continue
                if data[cursor + 1] in "78":
                    if data[cursor + 1] == "7":
                        self.saved = self.row, self.column
                    else:
                        self.row, self.column = self.saved
                    cursor += 2
                    continue
                raise AssertionError(f"unexpected terminal escape: {data[cursor:cursor + 30]!r}")
            character = data[cursor]
            cursor += 1
            if character == "\r":
                self.column = 0
            elif character == "\n":
                self.row = min(self.rows - 1, self.row + 1)
            elif character.isprintable() or unicodedata.category(character) == "Co":
                self.cells[self.row][self.column] = character
                self.column = min(self.columns - 1, self.column + 1)
        self.pending = data[cursor:]


def activate_terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


class TerminalApp:
    def __init__(self, binary, arguments, environment):
        self.master, self.slave = pty.openpty()
        try:
            self.original = termios.tcgetattr(self.slave)
            self.size = (36, 120)
            fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", *self.size, 0, 0))
            self.process = subprocess.Popen(
                [binary, *arguments], stdin=self.slave, stdout=self.slave, stderr=self.slave,
                env=environment, preexec_fn=activate_terminal,
            )
        except BaseException:
            os.close(self.master)
            os.close(self.slave)
            raise
        self.output = bytearray()
        self.screen = Screen(*self.size)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGKILL)
            self.process.wait(timeout=5)
        os.close(self.master)
        os.close(self.slave)

    def read_for(self, duration):
        deadline = time.monotonic() + duration
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], min(0.02, max(0, deadline - time.monotonic())))[0]:
                data = os.read(self.master, 65536)
                self.output.extend(data)
                self.screen.feed(data)

    def wait_for(self, predicate, description, timeout=5):
        deadline = time.monotonic() + timeout
        while not predicate():
            if self.process.poll() is not None:
                raise AssertionError(f"TUI exited before {description}: {self.process.returncode}\n{self.screen.text()}")
            if time.monotonic() >= deadline:
                raise AssertionError(f"Missing {description}; last screen:\n{self.screen.text()}")
            self.read_for(0.02)

    def until(self, token):
        self.wait_for(lambda: token in self.output if token.startswith(b"\x1b") else token.decode() in self.screen.text(), repr(token))

    def send(self, keys):
        os.write(self.master, keys)
        self.read_for(0.1)

    def resize(self, rows, columns):
        self.size = rows, columns
        self.screen.resize(rows, columns)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
        os.kill(self.process.pid, signal.SIGWINCH)

    def redraw(self):
        self.output.clear()
        self.resize(*((40, 160) if self.size == (36, 120) else (36, 120)))
        self.until(b"\x1b[2J")
        self.read_for(0.1)

    def locate(self, text):
        for row, line in enumerate(self.screen.text().splitlines()):
            if text in line:
                return line.index(text), row
        raise AssertionError(f"Missing click target {text!r}\n{self.screen.text()}")

    def click(self, column, row, modifiers=0):
        x, y = column + 1, row + 1
        self.send(f"\x1b[<{modifiers};{x};{y}M\x1b[<{modifiers};{x};{y}m".encode())

    def click_text(self, text):
        self.click(*self.locate(text))

    def quit(self):
        self.send(b"q")
        deadline = time.monotonic() + 5
        while self.process.poll() is None:
            if time.monotonic() >= deadline:
                raise AssertionError("TUI did not exit cleanly")
            self.read_for(0.02)
        while select.select([self.master], [], [], 0)[0]:
            self.read_for(0.02)
        assert self.process.returncode == 0, self.process.returncode
        assert termios.tcgetattr(self.slave) == self.original, "termios was not restored"
        for sequence in (b"\x1b[?1049l", b"\x1b[?2004l", b"\x1b[?1000l", b"\x1b[?25h"):
            assert sequence in self.output, f"terminal mode was not restored: {sequence!r}"
