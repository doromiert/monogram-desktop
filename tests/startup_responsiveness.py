"""Hold a write lock through startup and check actual paints on a private X display."""

import hashlib
import os
from pathlib import Path
import selectors
import sqlite3
import subprocess
import sys
import tempfile
import time


def check(binary, display, root):
    env = dict(os.environ, DISPLAY=display, GDK_BACKEND="x11", GSK_RENDERER="cairo",
               GSETTINGS_BACKEND="memory", GIO_USE_VFS="local", GTK_USE_PORTAL="0")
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
                    pixels = subprocess.check_output(["xwd", "-root", "-silent"], env=env)
                    frame = hashlib.sha256(pixels).digest()
                    if frame != previous:
                        changes.append(time.monotonic())
                        previous = frame
                    time.sleep(0.045)
                changes.append(time.monotonic())
                gap = max(b-a for a, b in zip(changes, changes[1:]))
                assert gap < 0.4, f"Loading page stopped repainting for {gap:.3f}s"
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
