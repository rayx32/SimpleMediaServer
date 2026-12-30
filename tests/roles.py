"""Exercise the real server and client programs over their loopback API."""
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import unittest

bindir = Path(os.environ.get("TEST_BIN_DIR", "target/debug")).resolve()
server = bindir / "simple-media-server"
client = bindir / "simple-media-client"


class Roles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.home = self.root / "service"
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        self.env = dict(os.environ, SIMPLE_MEDIA_HOME=str(self.home),
                        SIMPLE_MEDIA_PORT=str(self.port))
        self.env.pop("SM_TUNNEL_PORT", None)
        self.service = subprocess.Popen([server], env=self.env)
        self.addCleanup(self.service.wait)
        self.addCleanup(self.service.terminate)
        for _ in range(100):
            try:
                self.local = (self.home / "local.token").read_text()
                self.command("library")
                break
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(.05)
        else:
            self.fail("Server did not start")
        self.paired = subprocess.check_output([server, "token"], env=self.env, text=True).strip()
        self.assertNotEqual(self.local, self.paired)

    def command(self, op, *, key=None, expected=200, **args):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request("POST", "/v1/command", json.dumps(dict(op=op, **args)), {
                "Authorization": "Bearer " + (self.local if key is None else key),
                "Content-Type": "application/json",
            })
            res = conn.getresponse()
            data = json.loads(res.read())
            self.assertEqual(res.status, expected, data)
            return data
        finally:
            conn.close()

    def test_access_and_preferences(self):
        self.command("library", key="invalid", expected=401)
        self.command("admin", action="browse", path="", key=self.paired, expected=403)
        self.command("admin", action="settings", values={"autostart": False},
                     key=self.paired, expected=403)
        initial = self.command("library")
        self.assertTrue(initial["preferences"]["autostart"])
        preferences = self.command("admin", action="settings",
                                   values={"autostart": False, "password": "private"})
        self.assertEqual(preferences["password"], True)
        self.assertNotIn("private", json.dumps(preferences))
        self.assertEqual(subprocess.run([server, "enabled"], env=self.env).returncode, 1)
        update = self.command("library", since=initial["revision"])
        self.assertFalse(update["preferences"]["autostart"])
        self.assertIsNone(self.command("library", key=self.paired)["preferences"])
        self.assertIn("folders", self.command("admin", action="browse", path=str(self.root)))
        self.assertIsInstance(self.command("admin", action="drives"), list)

    def test_shared_library_and_bridge(self):
        movies = self.root / "movies"
        movies.mkdir()
        movie = movies / "Example (2026).mp4"
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                        "color=s=160x90:r=5:d=6", "-c:v", "mpeg4", movie], check=True)
        self.command("admin", action="add_folder", kind="Movies", path=str(movies))
        for _ in range(100):
            rows = self.command("library")["items"]
            if rows:
                break
            time.sleep(.1)
        self.assertEqual(rows[0]["file"], movie.name)
        item_id = rows[0]["id"]
        remote = self.command("library", key=self.paired)
        self.assertNotIn("file", remote["items"][0])
        self.assertNotIn(str(movies), json.dumps(remote))

        local = self.command("play", id=item_id)
        self.assertEqual(Path(local["local_file"]), movie.resolve())
        # A new client can save through the bridge using only the local token.
        env = dict(self.env, SM_MEDIA=str(item_id), SM_SESSION=local["session"])
        subprocess.run([client, "bridge", "save", "1.25", "6", "false"], env=env, check=True)
        play = self.command("play", id=item_id, key=self.paired)
        self.assertIsNone(play["local_file"])
        self.assertEqual(play["position"], 1.25)
        self.command("save", playback={"id": item_id, "session": local["session"]},
                     pos=0, duration=6, watched=True, expected=400)

        # Simulate a second machine with its own user folder and no database.
        other = self.root / "other"
        profile = other / f"remote-{self.port}"
        profile.mkdir(parents=True)
        (profile / "paired.token").write_text(self.paired)
        env.update(SIMPLE_MEDIA_HOME=str(other), SM_TUNNEL_PORT=str(self.port),
                   SM_SESSION=play["session"])
        subprocess.run([client, "bridge", "save", "3.5", "6", "false"], env=env, check=True)
        self.assertFalse(list(other.rglob("*.sqlite*")))
        self.assertEqual(self.command("library")["items"][0]["pos"], 3.5)
        self.command("stop", playback={"id": item_id, "session": play["session"]}, key=self.paired)
        self.command("admin", action="toggle_watched", id=item_id)
        self.assertTrue(self.command("library")["items"][0]["watched"])
        folder = self.command("admin", action="roots")[0]
        self.command("admin", action="remove_folder", id=folder["id"])
        self.assertEqual(self.command("library")["items"], [])
        self.assertTrue(movie.exists())


if __name__ == "__main__":
    unittest.main()
