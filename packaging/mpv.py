"""Resolve the desktop player once per release from mpv-player/mpv's latest release."""
import json
from pathlib import Path
import re
import sys

DEFAULTS = Path(__file__).resolve().parents[1] / "crates/client/mpv.json"


def resolve(release):
    pin = json.loads(DEFAULTS.read_text())
    tag = release["tag_name"]
    if release["draft"] or release["prerelease"] or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError(f"Expected a stable mpv release, got {tag!r}")
    version = tag[1:]
    if tuple(map(int, version.split("."))) < tuple(map(int, pin["version"].split("."))):
        raise ValueError(f"mpv {tag} is older than the checked-in version")
    for platform in ("windows", "macos"):
        build = pin[platform]["build"]
        name = f"mpv-{tag}-{build}.zip"
        matches = [asset for asset in release["assets"] if asset["name"] == name]
        if len(matches) != 1 or matches[0]["state"] != "uploaded":
            raise ValueError(f"Expected one published asset named {name}")
        digest = matches[0].get("digest") or ""
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", digest):
            raise ValueError(f"Missing or invalid SHA-256 for {name}")
        checksum = digest.split(":")[1]
        if version == pin["version"] and checksum != pin[platform]["sha256"]:
            raise ValueError(f"Checksum changed for pinned asset {name}")
        pin[platform]["sha256"] = checksum
    pin["version"] = version
    return pin


if __name__ == "__main__":
    print(json.dumps(resolve(json.load(sys.stdin)), separators=(",", ":")))
