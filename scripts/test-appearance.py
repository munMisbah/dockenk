#!/usr/bin/env python3
"""Uji profil terminal dan Appearance pada binary release di PTY Linux, tanpa daemon Docker."""

import argparse
import os
import pathlib
import re
import stat
import tempfile
import tomllib
import unicodedata

from terminal_test_support import TerminalApp


BASE = ["--theme", "dark", "--colors", "truecolor", "--icons", "nerd"]
TITLE = "Appearance (Alt+P)"
LABELS = {
    "dark": "Notefart Dark", "light": "Notefart Light", "terminal": "Terminal",
    "truecolor": "Truecolor", "256": "256", "16": "16", "none": "None",
    "nerd": "Nerd (default)", "unicode": "Unicode", "ascii": "ASCII",
}


def config_path(root):
    return root / "config" / "dockenk" / "config.toml"


def launch(binary, root, flags):
    environment = dict(os.environ)
    environment.update(TERM="xterm-256color", COLORTERM="truecolor", HOME=str(root / "home"), XDG_CONFIG_HOME=str(root / "config"))
    # Explicit colors must win even when the parent requests an uncolored terminal.
    environment["NO_COLOR"] = "1"
    return TerminalApp(binary, ["--host", f"unix://{root}/missing.sock", *flags], environment)


def sgr(output):
    colors, attributes = [], set()
    for match in re.finditer(rb"\x1b\[([0-9;]*)m", output):
        values = [int(part or b"0") for part in match[1].split(b";")]
        index = 0
        while index < len(values):
            code = values[index]
            if code in (38, 48, 58):
                mode = values[index + 1]
                if mode == 2:
                    colors.append(("rgb", *values[index + 2:index + 5]))
                    index += 5
                elif mode == 5:
                    colors.append(("indexed", values[index + 2]))
                    index += 3
                else:
                    raise AssertionError(f"Unexpected SGR color {match[0]!r}")
            else:
                if 30 <= code <= 37:
                    colors.append(("indexed", code - 30))
                elif 40 <= code <= 47:
                    colors.append(("indexed", code - 40))
                elif 90 <= code <= 97:
                    colors.append(("indexed", code - 90 + 8))
                elif 100 <= code <= 107:
                    colors.append(("indexed", code - 100 + 8))
                else:
                    attributes.add(code)
                index += 1
    return colors, attributes


def check_profile(app, colors, icons):
    palette, attributes = sgr(app.output)
    if colors == "none":
        assert not palette, f"Monochrome emitted explicit colors: {palette[:8]}"
        assert 7 in attributes, "Monochrome focus lost its reverse-video cue"
    elif colors == "truecolor":
        assert any(color[0] == "rgb" for color in palette), "Truecolor did not emit RGB"
        assert all(color[0] == "rgb" for color in palette), palette[:8]
    elif colors == "256":
        assert palette and all(color[0] == "indexed" for color in palette), palette[:8]
        assert any(color[1] > 15 for color in palette), "256-color palette degraded to 16 colors"
    elif colors == "16":
        assert palette and all(color[0] == "indexed" and color[1] <= 15 for color in palette), palette[:8]
    text = app.screen.text()
    private_glyphs = [character for character in text if unicodedata.category(character) == "Co"]
    if icons == "nerd":
        assert private_glyphs, "Nerd icons did not reach the rendered screen"
        assert "╭" in text, "Rounded frame disappeared"
    elif icons == "unicode":
        assert not private_glyphs, "Unicode profile leaked Nerd Font glyphs"
        assert "╭" in text, "Rounded frame disappeared"
    else:
        assert text.isascii(), f"ASCII profile leaked {[character for character in text if not character.isascii()][:8]!r}"
        assert "+" in text and "|" in text, "ASCII frame disappeared"


def open_appearance(app):
    app.send(b"\x1bp")
    app.until(TITLE.encode())


def expect_options(app, theme, colors, icons):
    for label, value in zip(("[T]heme", "[C]olors", "[I]cons"), (theme, colors, icons)):
        expected = f"< {LABELS[value]} >"
        app.wait_for(lambda: any(label in row and expected in row for row in app.screen.text().splitlines()), f"{label} {expected}")


def dismiss(app):
    app.send(b"\x1b")
    app.wait_for(lambda: TITLE not in app.screen.text(), "Appearance to close")


def saved(root, expected):
    path = config_path(root)
    document = tomllib.loads(path.read_text())
    assert tuple(document[key] for key in ("theme", "colors", "icons")) == expected, document
    assert document["host"] == f"unix://{root}/missing.sock", "Saving appearance changed the Docker endpoint"
    assert stat.S_IMODE(path.stat().st_mode) == 0o600, "Config must be private"
    assert stat.S_IMODE(path.parent.stat().st_mode) == 0o700, "Config directory must be private"


def profile_matrix(binary):
    for theme, colors, icons in (("dark", "truecolor", "nerd"), ("light", "256", "unicode"), ("terminal", "16", "nerd"), ("terminal", "none", "ascii")):
        with tempfile.TemporaryDirectory(prefix="donk-profile-") as directory:
            root = pathlib.Path(directory)
            with launch(binary, root, ["--no-config", "--theme", theme, "--colors", colors, "--icons", icons]) as app:
                for title in (b"Explorer", b"Live Stats", b"Live Logs & Inspector", b"Images", b"Networks & Mounts", b"Tasks & Pulling"):
                    app.until(title)
                open_appearance(app)
                expect_options(app, theme, colors, icons)
                check_profile(app, colors, icons)
                for rows, columns in ((24, 80), (36, 120)):
                    app.output.clear()
                    app.resize(rows, columns)
                    app.until(b"\x1b[2J")
                    app.read_for(0.1)
                    expect_options(app, theme, colors, icons)
                    check_profile(app, colors, icons)
                dismiss(app)
                app.quit()
            assert not config_path(root).exists(), "Read-only profile check created preferences"
        print(f"PASS profile: {theme}/{colors}/{icons}; NO_COLOR override, modal, resize, terminal restore", flush=True)


def persistence(binary, root):
    with launch(binary, root, BASE) as app:
        app.until(b"Tasks & Pulling")
        open_appearance(app)
        app.send(b"tci")
        expect_options(app, "light", "256", "unicode")
        app.redraw()
        check_profile(app, "truecolor", "nerd")
        assert not config_path(root).exists(), "Editing the draft wrote preferences"
        app.send(b"a")
        app.wait_for(lambda: TITLE not in app.screen.text(), "successful Apply")
        saved(root, ("light", "256", "unicode"))
        app.redraw()
        check_profile(app, "256", "unicode")
        app.quit()
    path = config_path(root)
    path.write_bytes(path.read_bytes() + b"\n# Preserve user comments on Cancel.\n")
    original = path.read_bytes()
    with launch(binary, root, []) as app:
        app.until(b"Tasks & Pulling")
        open_appearance(app)
        expect_options(app, "light", "256", "unicode")
        app.send(b"tci")
        expect_options(app, "terminal", "16", "ascii")
        dismiss(app)
        app.redraw()
        check_profile(app, "256", "unicode")
        assert path.read_bytes() == original, "Cancel rewrote existing preferences"
        open_appearance(app)
        expect_options(app, "light", "256", "unicode")
        dismiss(app)
        app.quit()
    print("PASS Appearance: draft isolation, keyboard Apply, private config, restart, and Cancel preserve preferences", flush=True)


def mouse(binary, root):
    with launch(binary, root, BASE) as app:
        app.until(b"Tasks & Pulling")
        for button in ("[ Cancel ]", "[ Apply ]"):
            open_appearance(app)
            expect_options(app, "dark", "truecolor", "nerd")
            for row in ("[T]heme", "[C]olors", "[I]cons"):
                app.click_text(row)
            expect_options(app, "light", "256", "unicode")
            app.click_text(button)
            app.wait_for(lambda: TITLE not in app.screen.text(), button)
            if button == "[ Cancel ]":
                assert not config_path(root).exists(), "Mouse Cancel created preferences"
                app.redraw()
                check_profile(app, "truecolor", "nerd")
            else:
                saved(root, ("light", "256", "unicode"))
                app.redraw()
                check_profile(app, "256", "unicode")
        app.quit()
    print("PASS Appearance: mouse cycles all rows; Cancel discards and Apply saves the same settings as keyboard", flush=True)


def session_only(binary, root):
    path = config_path(root)
    path.parent.mkdir(parents=True, mode=0o700)
    original = b'theme = "terminal"\ncolors = "none"\nicons = "ascii"\n# Leave this file untouched.\n'
    path.write_bytes(original)
    with launch(binary, root, [*BASE, "--no-config"]) as app:
        app.until(b"Tasks & Pulling")
        open_appearance(app)
        app.send(b"tci")
        app.send(b"a")
        app.wait_for(lambda: TITLE not in app.screen.text(), "session-only Apply")
        app.redraw()
        check_profile(app, "256", "unicode")
        assert path.read_bytes() == original, "--no-config wrote preferences"
        app.quit()
    with launch(binary, root, []) as app:
        app.until(b"Tasks & Pulling")
        open_appearance(app)
        expect_options(app, "terminal", "none", "ascii")
        check_profile(app, "none", "ascii")
        dismiss(app)
        app.quit()
    print("PASS Appearance: --no-config applies only to the session and preserves existing preferences", flush=True)


def minimum_size(binary, root):
    with launch(binary, root, BASE) as app:
        app.until(b"Tasks & Pulling")
        open_appearance(app)
        app.send(b"tci")
        expect_options(app, "light", "256", "unicode")
        old_target = app.locate("[ Apply ]")
        app.resize(9, 39)
        app.until(b"40x10")
        app.send(b"a\r")
        app.click(*old_target)
        assert not config_path(root).exists(), "Undersized terminal accepted Apply"
        dismiss(app)
        app.resize(10, 40)
        app.read_for(0.1)
        open_appearance(app)
        expect_options(app, "dark", "truecolor", "nerd")
        app.send(b"tci")
        expect_options(app, "light", "256", "unicode")
        app.click_text("[ Apply ]")
        app.wait_for(lambda: TITLE not in app.screen.text(), "Apply at exactly 40x10")
        saved(root, ("light", "256", "unicode"))
        app.quit()
    print("PASS Appearance: 39x9 blocks keys and stale clicks; Esc cancels; 40x10 supports mouse Apply", flush=True)


def unsafe_target(binary, root, kind):
    path = config_path(root)
    with launch(binary, root, BASE) as app:
        app.until(b"Tasks & Pulling")
        path.parent.mkdir(parents=True, mode=0o700)
        protected = root / "protected.toml"
        protected.write_bytes(b"do not replace\n")
        if kind == "symlink":
            path.symlink_to(protected)
        else:
            os.mkfifo(path, mode=0o600)
        original = path.lstat()
        open_appearance(app)
        app.send(b"tci")
        expect_options(app, "light", "256", "unicode")
        app.send(b"a")
        app.until(b"Config save failed")
        assert TITLE in app.screen.text(), "Failed save dismissed the draft"
        app.redraw()
        check_profile(app, "truecolor", "nerd")
        assert path.lstat().st_ino == original.st_ino and path.lstat().st_mode == original.st_mode, "Unsafe target was replaced"
        assert protected.read_bytes() == b"do not replace\n", "Symlink target was overwritten"
        dismiss(app)
        open_appearance(app)
        expect_options(app, "dark", "truecolor", "nerd")
        dismiss(app)
        app.quit()
    print(f"PASS Appearance: {kind} save failure is nonblocking, preserves the target and active settings, and allows Cancel", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True)
    binary = str(pathlib.Path(parser.parse_args().binary).resolve(strict=True))
    profile_matrix(binary)
    for check in (persistence, mouse, session_only, minimum_size):
        with tempfile.TemporaryDirectory(prefix="donk-appearance-") as directory:
            check(binary, pathlib.Path(directory))
    for kind in ("symlink", "fifo"):
        with tempfile.TemporaryDirectory(prefix="donk-appearance-") as directory:
            unsafe_target(binary, pathlib.Path(directory), kind)


if __name__ == "__main__":
    main()
