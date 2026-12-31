#!/usr/bin/env python3
"""Compare retained emoji-panel memory in the private headless KWin fixture.

Run through tools/headless-gtk-test.sh --command; both binaries should be on disk,
not tmpfs. Results are JSON lines with /proc/smaps_rollup values in KiB.
"""
import argparse
import json
import os
from pathlib import Path
import runpy
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    if os.environ.get("HEADLESS_INNER") != "1" or not os.environ.get("MONOGRAM_HEADLESS_INPUT_SOCKET"):
        parser.error("run through tools/headless-gtk-test.sh with HEADLESS_BACKEND=kwin")
    binaries = {"baseline": args.baseline.resolve(), "candidate": args.candidate.resolve()}
    for binary in binaries.values():
        if not binary.is_file() or not os.access(binary, os.X_OK):
            parser.error(f"not an executable: {binary}")
    inputs = runpy.run_path(str(Path(__file__).with_name("native-input.py")))

    for run in range(args.runs):
        order = ("baseline", "candidate") if run % 2 == 0 else ("candidate", "baseline")
        for label in order:
            with tempfile.TemporaryDirectory(prefix="emoji-memory-", dir=os.environ["XDG_STATE_HOME"]) as state:
                root = Path(state)
                dbpath = root / "monogram-desktop/history.sqlite3"
                dbpath.parent.mkdir()
                with sqlite3.connect(dbpath) as db:
                    db.execute("CREATE TABLE accounts(jid TEXT PRIMARY KEY,config TEXT NOT NULL)")
                    account = {"jid": "fixture@example.invalid", "host": "", "port": 5222, "direct_tls": False}
                    db.execute("INSERT INTO accounts VALUES (?,?)", (account["jid"], json.dumps(account)))
                # With no active owner, the production UI shows its bundled fictional
                # conversations and never looks up credentials or reconnects.
                env = dict(os.environ, XDG_STATE_HOME=state, GSK_RENDERER="cairo")
                env.pop("LD_PRELOAD", None)
                env.pop("MALLOC_CONF", None)
                logpath = root / "app.log"
                with logpath.open("w") as log:
                    process = subprocess.Popen([str(binaries[label])], env=env, stdout=log, stderr=log)
                    try:
                        time.sleep(3)
                        wid = next(row[0] for row in inputs["windows"]() if row[1] == str(process.pid))
                        inputs["focus"](wid, True)

                        def sample(phase):
                            values = {}
                            for line in Path(f"/proc/{process.pid}/smaps_rollup").read_text().splitlines()[1:]:
                                key, value = line.split(":", 1)
                                if key in ("Rss", "Anonymous", "Pss", "Swap", "SwapPss"):
                                    values[key] = int(value.split()[0])
                            print(json.dumps({"build": label, "run": run, "phase": phase, **values}), flush=True)

                        sample("initial")
                        for cycle in range(3):
                            inputs["main"](["key", "F9"])
                            time.sleep(3 if cycle == 0 else 1)
                            sample(f"open-{cycle}")
                            inputs["main"](["key", "F9"])
                            time.sleep(1)
                            sample(f"closed-{cycle}")
                    except BaseException:
                        print(logpath.read_text(), file=sys.stderr)
                        raise
                    finally:
                        if process.poll() is None:
                            process.send_signal(signal.SIGINT)
                        try:
                            code = process.wait(timeout=15)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                            raise
                        if code != 0:
                            raise RuntimeError(f"{label} exited with {code}: {logpath.read_text()}")


if __name__ == "__main__":
    main()
