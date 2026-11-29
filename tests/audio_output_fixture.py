#!/usr/bin/env python3
"""Run the output-mute regression on private PipeWire/WirePlumber null audio.

Requires pipewire, pipewire-pulse, pw-cli, wireplumber and pactl on PATH.
No hardware monitors, real user state, or live sound-server connection are used.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--test-binary", required=True)
args = parser.parse_args()


def tool(name):
    result = shutil.which(name)
    if not result:
        raise SystemExit(f"Required fixture tool is missing: {name}")
    return Path(result).resolve()


pipewire, pulse, wireplumber, pactl, cli = map(
    tool, ["pipewire", "pipewire-pulse", "wireplumber", "pactl", "pw-cli"]
)
with tempfile.TemporaryDirectory(prefix="monogram-audio-output-", dir="/tmp") as directory:
    root = Path(directory)
    env = dict(os.environ, HOME=str(root / "home"),
               XDG_RUNTIME_DIR=str(root), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), XDG_CACHE_HOME=str(root / "cache"),
               PIPEWIRE_RUNTIME_DIR=str(root), PIPEWIRE_REMOTE="pipewire-0",
               PULSE_SERVER=f"unix:{root}/pulse/native",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={root}/no-session-bus",
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={root}/no-system-bus",
               MONOGRAM_AUDIO_OUTPUT_FIXTURE="1", MONOGRAM_TEST_PACTL=str(pactl))
    for key in ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"]:
        Path(env[key]).mkdir()
    config = (wireplumber.parent.parent / "share/wireplumber/wireplumber.conf").read_text()
    for feature in ["hardware.audio", "hardware.bluetooth", "hardware.video-capture"]:
        assert feature + " = required" in config, f"Review changed WirePlumber profile: {feature}"
        config = config.replace(feature + " = required", feature + " = disabled")
    config_file = root / "wireplumber.conf"
    config_file.write_text(config)
    daemons, logs = [], []

    def launch(command):
        log = (root / f"daemon-{len(daemons)}.log").open("w")
        logs.append(log)
        daemons.append(subprocess.Popen(command, env=env, stdout=log, stderr=log))

    def wait(ready):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            if any(process.poll() is not None for process in daemons):
                raise RuntimeError("Private audio daemon exited")
            try:
                if ready():
                    return
            except (OSError, subprocess.SubprocessError, json.JSONDecodeError):
                pass
            time.sleep(.05)
        raise RuntimeError("Private audio server did not become ready")

    try:
        launch([str(pipewire), "-c", str(pipewire.parent.parent / "share/pipewire/pipewire.conf")])
        wait(lambda: (root / "pipewire-0").exists())
        subprocess.run([str(cli), "create-node", "adapter",
                        "{ factory.name=support.null-audio-sink node.name=fixture "
                        "media.class=Audio/Sink audio.position=[ FL FR ] object.linger=true }"],
                       env=env, check=True, stdout=subprocess.DEVNULL, timeout=5)
        launch([str(wireplumber), "-c", str(config_file)])
        launch([str(pulse), "-c", str(pulse.parent.parent / "share/pipewire/pipewire-pulse.conf")])
        wait(lambda: (root / "pulse/native").exists())
        wait(lambda: bool(json.loads(subprocess.check_output(
            [str(pactl), "--format=json", "list", "sinks"], env=env, stderr=subprocess.DEVNULL))))
        subprocess.run([str(Path(args.test_binary).resolve()), "--exact",
                        "audio_player::tests::voice_output_does_not_inherit_preview_mute_but_keeps_user_audio_mute",
                        "--ignored", "--nocapture", "--test-threads=1"], env=env, check=True, timeout=40)
    except Exception:
        for log in root.glob("daemon-*.log"):
            print(log.name, log.read_text()[-2000:])
        raise
    finally:
        for process in reversed(daemons):
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=5)
        for log in logs:
            log.close()
