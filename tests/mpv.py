"""Test desktop release selection without contacting GitHub."""
import json
from pathlib import Path
import runpy
import unittest

resolver = runpy.run_path(str(Path(__file__).resolve().parents[1] / "packaging/mpv.py"))
resolve = resolver["resolve"]
defaults = json.loads(resolver["DEFAULTS"].read_text())


def release(version, pin):
    return {
        "tag_name": f"v{version}",
        "draft": False,
        "prerelease": False,
        "assets": [
            {"name": f"mpv-v{version}-{pin[os]['build']}.zip", "state": "uploaded",
             "digest": "sha256:" + pin[os]["sha256"]}
            for os in ("windows", "macos")
        ],
    }


class DesktopPlayer(unittest.TestCase):
    def setUp(self):
        self.current = release(defaults["version"], defaults)

    def test_reproduces_existing_pin(self):
        self.assertEqual(resolve(self.current), defaults)

    def test_selects_both_new_builds_and_ignores_unrelated_archives(self):
        latest = release("99.10.2", defaults)
        for asset, digit in zip(latest["assets"], "ab"):
            asset["digest"] = "sha256:" + digit * 64
        latest["assets"].insert(0, {"name": "libmpv.zip"})
        pin = resolve(latest)
        self.assertEqual(pin["version"], "99.10.2")
        self.assertEqual(pin["windows"]["sha256"], "a" * 64)
        self.assertEqual(pin["macos"]["sha256"], "b" * 64)

    def test_rejects_nonstable_or_older_releases(self):
        for change in ({"prerelease": True}, {"draft": True}, {"tag_name": "git-release"},
                       {"tag_name": "v1.2.3\nother=value"}, {"tag_name": "v0.1.0"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                resolve({**self.current, **change})

    def test_rejects_missing_ambiguous_unfinished_or_modified_assets(self):
        win, mac = self.current["assets"]
        for assets in ([win], [win, mac, mac], [win, {**mac, "state": "new"}],
                       [win, {**mac, "digest": None}], [win, {**mac, "digest": "sha256:00"}],
                       [win, {**mac, "digest": "sha256:" + "0" * 64}]):
            with self.subTest(assets=assets), self.assertRaises(ValueError):
                resolve({**self.current, "assets": assets})


if __name__ == "__main__":
    unittest.main()
