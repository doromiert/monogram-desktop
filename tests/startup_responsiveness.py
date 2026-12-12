"""Hold a write lock through startup and check actual paints on a private X display."""

import hashlib
import os
from pathlib import Path
import selectors
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time


def loading_page_centered(frame, width, height):
    # xdotool can see the new X geometry before GTK has repainted. Verify
    # that the title and icon actually moved to the center of the new frame.
    # Xvfb uses a 32-bit ZPixmap with a 25-word, big-endian XWD header.
    header = struct.unpack_from(">25I", frame)
    if header[4:6] != (width, height):
        return False
    assert header[11] == 32
    stride = header[12]
    pixels = memoryview(frame)[header[0] + 12 * header[19]:]
    left, right = width, 0
    for y in range(70, height - 24, 4):
        row = pixels[y * stride:(y + 1) * stride]
        background = row[(width // 8) * 4:(width // 8) * 4 + 3]
        for x in range(width // 4, 3 * width // 4, 4):
            if row[x * 4:x * 4 + 3] != background:
                left, right = min(left, x), max(right, x)
    # Reject blank frames and incomplete repaints with exposed edges.
    return 50 < right - left < width // 2 - 20 and abs(left + right - width) < 24


def resize_while_locked(env):
    xid = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--name", "^Monogram$"],
        text=True, env=env, timeout=2).splitlines()[-1]
    worst = 0
    for width, height in ((760, 600), (1200, 840), (640, 540), (1050, 760)):
        start = time.monotonic()
        subprocess.run(["xdotool", "windowsize", xid, str(width), str(height)],
                       env=env, timeout=1, check=True)
        while True:
            frame = subprocess.check_output(["xwd", "-id", xid, "-silent"],
                                            env=env, timeout=1)
            painted = loading_page_centered(frame, width, height)
            elapsed = time.monotonic() - start
            assert elapsed < 0.4, f"Loading page failed to resize to {width}×{height} in 400 ms"
            if painted:
                worst = max(worst, elapsed)
                break
            time.sleep(0.01)
    print(f"Four resizes during locked startup, slowest repaint {1000*worst:.0f} ms")


def check(binary, display, root):
    env = dict(os.environ, DISPLAY=display, GDK_BACKEND="x11", GSK_RENDERER="cairo",
               GSETTINGS_BACKEND="memory", GIO_USE_VFS="local", GTK_USE_PORTAL="0",
               GDK_SCALE="1", GDK_DPI_SCALE="1")
    for name in ("HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
                 "XDG_DATA_HOME", "XDG_RUNTIME_DIR"):
        (root / name).mkdir(mode=0o700)
        env[name] = str(root / name)
    folder = Path(env["XDG_STATE_HOME"]) / "monogram-desktop"
    folder.mkdir(mode=0o700)
    lock = sqlite3.connect(folder / "history.sqlite3")
    lock.execute("PRAGMA journal_mode=WAL")
    lock.execute("BEGIN IMMEDIATE")
    started = time.monotonic()
    process = subprocess.Popen([binary], env=env, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, bufsize=0)
    log = bytearray()
    selector = selectors.DefaultSelector()
    selector.register(process.stdout, selectors.EVENT_READ)
    try:
        # The loading diagnostic is emitted after the first frame is painted.
        while time.monotonic() - started < 10:
            if not selector.select(0.1):
                continue
            block = os.read(process.stdout.fileno(), 8192)
            if not block:
                break
            log.extend(block)
            if b"Monogram loading feedback:" in log and lock.in_transaction:
                first = time.monotonic()
                assert first - started < 0.4, "No loading feedback within 400 ms"
                previous = None
                changes = [first]
                while time.monotonic() - started < 1.3:
                    # Only hash pixels from the Xvfb process created below.
                    pixels = subprocess.check_output(["xwd", "-root", "-silent"], env=env, timeout=1)
                    frame = hashlib.sha256(pixels).digest()
                    if frame != previous:
                        changes.append(time.monotonic())
                        previous = frame
                    time.sleep(0.045)
                changes.append(time.monotonic())
                gap = max(b-a for a, b in zip(changes, changes[1:]))
                assert gap < 0.4, f"Loading page stopped repainting for {gap:.3f}s"
                resize_while_locked(env)
                lock.rollback()
            if b"Monogram interface ready:" in log:
                assert not lock.in_transaction
                print(f"Locked startup: first paint {1000*(first-started):.0f} ms, "
                      f"longest unchanged interval {1000*gap:.0f} ms")
                return
        raise AssertionError(log[-2048:].decode(errors="replace"))
    finally:
        selector.close()
        lock.close()
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


if __name__ == "__main__":
    # The Nix check gives this process a private D-Bus session.
    with tempfile.TemporaryDirectory(prefix="monogram-startup-") as directory:
        server = subprocess.Popen(
            ["Xvfb", "-displayfd", "1", "-nolisten", "tcp", "-noreset",
             "-screen", "0", "1650x990x24"], stdout=subprocess.PIPE, text=True)
        try:
            number = server.stdout.readline().strip()
            assert number.isdecimal() and server.poll() is None
            check(sys.argv[1], f":{number}", Path(directory))
        finally:
            server.terminate()
            server.wait(timeout=5)
