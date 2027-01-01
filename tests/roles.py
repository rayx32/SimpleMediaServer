"""Exercise the real server and client programs over their loopback API."""
import http.client
import json
import os
from pathlib import Path
import re
import shutil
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
                        PATH=str(self.root / "tools") + os.pathsep + os.environ["PATH"],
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

    def scan_status(self, key=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request("GET", "/v1/status", headers={"Authorization": "Bearer " + (key or self.local)})
            res = conn.getresponse()
            self.assertEqual(res.status, 200)
            return json.loads(res.read())
        finally:
            conn.close()

    def wait_for_scan(self, condition):
        for _ in range(120):
            state = self.scan_status()
            if condition(state):
                return state
            time.sleep(.05)
        self.fail(f"Unexpected scan state: {state}")

    def test_live_scan_and_unchanged_rescan(self):
        # Hold the second probe until the first show is visible to the client.
        probe = self.root / "tools/ffprobe"
        probe.parent.mkdir()
        probe.write_text("""#!/bin/sh
if [ -f "$SIMPLE_MEDIA_HOME/first" ]; then
    while [ ! -f "$SIMPLE_MEDIA_HOME/continue" ]; do sleep .05; done
fi
touch "$SIMPLE_MEDIA_HOME/first"
echo '{"streams":[{"codec_name":"h264"}]}'
""")
        probe.chmod(0o755)
        tv = self.root / "Private Shows"
        tv.mkdir()
        for n in [1, 2]:
            (tv / f"Orbit.S01E0{n}.mkv").touch()
        self.command("admin", action="settings", values={"tvLookup": False})
        self.command("admin", action="add_folder", kind="TV", path=str(tv))
        try:
            state = self.wait_for_scan(lambda s: s["scanning"] and s["checked"] == 2)
            self.assertEqual((state["folder"], state["added"]), (tv.name, 1))
            self.assertIn("Orbit", state["current"])
            remote = self.scan_status(self.paired)
            self.assertTrue(remote["scanning"])
            self.assertNotIn(tv.name, json.dumps(remote))
            self.assertNotIn("Orbit", json.dumps(remote))
            library = self.command("library")
            self.assertEqual(len(library["items"]), 1)
            self.assertEqual([s["title"] for s in library["shows"].values()], ["Orbit"])
        finally:
            (self.home / "continue").touch()

        def done(s):
            return s["finished"] and not s["queued"] and not s["scanning"]

        result = self.wait_for_scan(done)
        self.assertEqual((result["checked"], result["added"]), (2, 2))
        self.command("admin", action="scan")
        result = self.wait_for_scan(done)
        self.assertEqual((result["checked"], result["added"]), (2, 0))
        tv.rename(self.root / "disconnected")
        self.command("admin", action="scan")
        result = self.wait_for_scan(done)
        self.assertEqual(result["status"], "Private Shows offline")
        self.assertNotIn(tv.name, json.dumps(self.scan_status(self.paired)))

    def test_both_searches_use_the_same_tmdb_setting(self):
        for action in ("search", "find_show"):
            result = self.command("admin", action=action, title="Orbit", expected=400)
            self.assertIn("TMDB key", result["error"])
            self.command("admin", action=action, title="Orbit", key=self.paired, expected=403)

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

    def add_movie(self, movies, movie, *options):
        movie.parent.mkdir(parents=True)
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                        "color=s=160x90:r=5:d=6", *options, "-c:v", "mpeg4", movie], check=True)
        self.command("admin", action="add_folder", kind="Movies", path=str(movies))
        for _ in range(100):
            rows = self.command("library")["items"]
            if rows:
                break
            time.sleep(.1)
        self.assertEqual(rows[0]["file"], str(movie.relative_to(movies)))
        return rows[0]["id"]

    def test_movie_extras(self):
        movies = self.root / "movies"
        movie = movies / "Orbit (2025)" / "Orbit.2025.mp4"
        film = self.add_movie(movies, movie)
        clip = movie.parent / "Featurettes" / "Behind.the.Camera.mp4"
        clip.parent.mkdir()
        shutil.copyfile(movie, clip)
        sample = movie.parent / "Sample"
        sample.mkdir()
        (sample / "Orbit.sample.mkv").write_bytes(b"not a video")
        self.command("admin", action="scan")
        for _ in range(100):
            rows = self.command("library")["items"]
            if any("movie_extra" in row for row in rows):
                break
            time.sleep(.1)
        self.assertEqual(len(rows), 2)
        extra = next(row for row in rows if row["id"] != film)
        self.assertEqual(extra["movie_extra"], {"movie": film, "category": "Featurette"})
        self.assertEqual(extra["title"], "Behind the Camera")
        self.assertEqual(extra["file"], str(clip.relative_to(movies)))
        item = extra["id"]
        self.command("admin", action="name_movie", id=film, title="Updated title")
        play = self.command("play", key=self.paired, id=item)
        self.assertEqual(play["title"], "Updated title · Behind the Camera")
        self.assertIsNone(play["local_file"])
        playback = {"id": item, "session": play["session"]}
        self.command("save", key=self.paired, playback=playback, pos=2, duration=6, watched=False)
        self.command("stop", key=self.paired, playback=playback)
        subprocess.run([server, "scan"], env=self.env, check=True)
        remote = {row["id"]: row for row in self.command("library", key=self.paired)["items"]}
        self.assertNotIn("file", remote[item])
        self.assertEqual(remote[item]["movie_extra"], extra["movie_extra"])
        self.assertEqual(remote[item]["pos"], 2)
        self.assertEqual(remote[film]["pos"], 0)
        self.assertEqual(remote[film]["title"], "Updated title")
        self.assertNotIn("movie_extra", remote[film])

    def test_movie_and_tv_extras_stay_with_their_own_titles(self):
        self.command("admin", action="settings", values={"tvLookup": False})
        movies, tv = self.root / "movies", self.root / "tv"
        movie = movies / "Orbit (2025)" / "Orbit.mp4"
        film = self.add_movie(movies, movie)
        season = tv / "Orbit (2001)" / "Season 2"
        for path in (movie.parent / "Featurettes/Disc 1/Cast.mp4",
                     season / "Featurettes/Disc 1/Cast.mp4",
                     season / "Orbit.S02E03.1080p.mp4"):
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(movie, path)
        self.command("admin", action="add_folder", kind="TV", path=str(tv))
        for _ in range(100):
            library = self.command("library")
            rows = library["items"]
            if len(rows) == 4 and any("movie_extra" in row for row in rows):
                break
            time.sleep(.1)
        self.assertEqual(len(rows), 4)
        clip = next(row for row in rows if "movie_extra" in row)
        self.assertEqual(clip["movie_extra"], {"movie": film, "category": "Featurette"})
        episodes = {row["episode"]["season"]: row for row in rows if "episode" in row}
        self.assertEqual(set(episodes), {-1, 2})
        self.assertEqual(episodes[2]["episode"]["number"], 3)
        bonus = episodes[-1]
        self.assertEqual(bonus["title"], "Disc 1 · Cast")
        self.assertEqual(bonus["episode"]["series"], episodes[2]["episode"]["series"])
        self.assertEqual(library["shows"][bonus["episode"]["series"]]["year"], "2001")
        self.command("admin", action="toggle_watched", id=bonus["id"])
        subprocess.run([server, "scan"], env=self.env, check=True)
        remote = {row["id"]: row for row in self.command("library", key=self.paired)["items"]}
        self.assertEqual(set(remote), {row["id"] for row in rows})
        self.assertEqual([i for i, row in remote.items() if row["watched"]], [bonus["id"]])
        self.assertEqual(remote[bonus["id"]]["episode"], bonus["episode"])

    def test_crossover_tags_do_not_replace_regular_episodes(self):
        self.command("admin", action="settings", values={"tvLookup": False})
        tv = self.root / "TV"
        regular = tv / "Orbit/Season 1/Orbit.S01E08.mp4"
        guest = tv / "Orbit/e. Crossovers (2001-05)/2. Deep Sky (2003) - S01 E08 - Shadows.mp4"
        regular.parent.mkdir(parents=True)
        guest.parent.mkdir(parents=True)
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                        "color=s=160x90:r=5:d=6", "-c:v", "mpeg4", regular], check=True)
        shutil.copyfile(regular, guest)
        self.command("admin", action="add_folder", kind="TV", path=str(tv))
        self.wait_for_scan(lambda s: s["finished"] and not s["queued"] and not s["scanning"])
        library = self.command("library")
        self.assertEqual(len(library["shows"]), 1)
        self.assertEqual(len(library["items"]), 2)
        bonus, episode = sorted(library["items"], key=lambda m: m["episode"]["season"])
        self.assertEqual(episode["episode"]["season"], 1)
        self.assertEqual(episode["episode"]["number"], 8)
        self.assertEqual(bonus["episode"]["season"], -1)
        self.assertEqual(bonus["title"], "S01E08 · Shadows · Deep Sky")
        for row, source in [(bonus, guest), (episode, regular)]:
            play = self.command("play", id=row["id"])
            self.assertEqual(Path(play["local_file"]), source)
            self.command("stop", playback={"id": row["id"], "session": play["session"]})

    def test_subtitle_files(self):
        movies = self.root / "movies"
        stem = "03 Orbit Red Moon - Episode 03 2002"
        movie = movies / "Season 1" / f"{stem} Eng Subs 1080p [H264-mp4].mp4"
        item = self.add_movie(movies, movie)
        self.assertEqual(self.command("play", id=item)["sidecars"], [])

        # Adding subtitles after the scan should work on the next play.
        subs = movies / "Subtitles - [SRT-MicroDVD]"
        subs.mkdir()
        child = movie.parent / "Subs"
        child.mkdir()
        english = subs / f"{stem} English.srt"
        english.write_bytes(b"1\n00:00:00,000 --> 00:00:04,000\nHello\n")
        adjacent = movie.with_suffix(".fr.forced.ASS")
        adjacent.write_text("[Script Info]\n")
        webvtt = child / f"{movie.stem}.vtt"
        webvtt.write_text("WEBVTT\n\n")
        (subs / "04 Orbit Moon - Episode 04 2002 English.srt").write_text("other episode")
        (subs / f"{stem}0.srt").write_text("prefix collision")
        (subs / f"{stem}.txt").write_text("not a subtitle")
        (subs / f"{stem}.es.srt").symlink_to(self.home / "local.token")
        (movies / "Subs").symlink_to(self.root, target_is_directory=True)
        (self.root / f"{stem}.srt").write_text("outside the library")

        local = self.command("play", id=item)
        self.assertCountEqual([Path(t["local_file"]) for t in local["sidecars"]],
                              [adjacent, webvtt, english])
        play = self.command("play", id=item, key=self.paired)
        self.assertNotIn(str(movies), json.dumps(play))
        tracks = {t["label"]: t["id"] for t in play["sidecars"]}
        self.assertCountEqual(tracks, ["english · SRT", "fr forced · ASS", "VTT"])

        def fetch(track, key=self.paired):
            conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
            try:
                conn.request("GET", f"/v1/items/{item}/sidecars/{track}",
                             headers={"Authorization": "Bearer " + key})
                res = conn.getresponse()
                return res.status, res.read()
            finally:
                conn.close()

        track = tracks["english · SRT"]
        self.assertEqual(fetch(track, "invalid")[0], 401)
        self.assertEqual(fetch(local["sidecars"][0]["id"])[0], 404)
        self.assertEqual(fetch(track), (200, english.read_bytes()))
        english.unlink()
        english.symlink_to(self.home / "local.token")
        self.assertEqual(fetch(track)[0], 404)
        self.command("stop", playback={"id": item, "session": play["session"]}, key=self.paired)
        self.assertEqual(fetch(tracks["VTT"])[0], 404)

    @unittest.skipUnless(os.name == "posix" and shutil.which("mpv"), "needs mpv and Lua")
    def test_playback_reports_actual_decoder_after_fallback(self):
        # The codec allowlist rules out hardware decoding even on a GPU runner.
        movie = self.root / "test.mp4"
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                        "color=s=160x90:r=5:d=1", "-c:v", "mpeg4", movie], check=True)
        script = Path(__file__).resolve().parents[1] / "crates/client/src/controls.lua"
        result = subprocess.run([
            "mpv", "--no-config", "--no-terminal", "--no-load-scripts", "--vo=null",
            "--ao=null", "--hwdec=auto", "--hwdec-codecs=h264", f"--script={script}", movie,
        ], env=dict(self.env, SM_EXEC="/bin/true", SM_PI4="1"), capture_output=True,
            timeout=10, check=True, text=True)
        self.assertIn("mpv requested auto", result.stderr)
        self.assertIn("Software decoding", result.stderr)
        self.assertNotIn(str(movie), result.stderr)

    @unittest.skipUnless(os.name == "posix" and shutil.which("mpv"), "needs mpv and Lua")
    def test_4k_wayland_failure_does_not_save_or_consume_playback(self):
        # Force an unavailable compositor. Only the Rust launcher decides which
        # resolutions are eligible, so use a tiny file to exercise its Lua hook.
        version = subprocess.check_output(["mpv", "--no-config", "--version"], text=True)
        match = re.search(r"mpv v?(\d+)\.(\d+)", version)
        outputs = subprocess.check_output(["mpv", "--no-config", "--vo=help"], text=True)
        if (not match or tuple(map(int, match.groups())) < (0, 36)
                or "dmabuf-wayland" not in outputs):
            self.skipTest("requires mpv with Wayland DMA-BUF and OSD support")
        movie = self.root / "movies/Scope.mp4"
        item = self.add_movie(movie.parent, movie)
        session = self.command("play", id=item)["session"]
        playback = {"id": item, "session": session}
        self.command("save", playback=playback, pos=2, duration=6, watched=False)
        env = dict(self.env, SM_EXEC=str(client), SM_TRACK_DIR=str(self.root),
                   SM_MEDIA=str(item), SM_SESSION=session, SM_AUTOSUB="no",
                   SM_PI4="1", WAYLAND_DISPLAY=str(self.root / "missing-wayland"))
        script = Path(__file__).resolve().parents[1] / "crates/client/src/controls.lua"
        args = ["mpv", "--no-config", "--no-terminal", "--no-load-scripts",
                "--stop-playback-on-init-failure=yes", "--vo=null", "--ao=null",
                "--frames=2", f"--script={script}", movie]
        failed = subprocess.run(args, env=dict(env, SM_PI4_DIRECT="1"),
                                capture_output=True, timeout=10, text=True)
        self.assertNotEqual(failed.returncode, 0, failed.stderr)
        self.assertIn("trying direct 4K output", failed.stderr)
        self.assertTrue((self.root / "direct-pending").is_file())
        self.assertEqual(self.command("library")["items"][0]["pos"], 2)
        # The same playback credentials remain valid for the second attempt.
        subprocess.run(args, env=env, timeout=10, capture_output=True, check=True)
        self.assertLess(self.command("library")["items"][0]["pos"], 2)
        self.command("stop", playback=playback)

    def playback_controls(self, movie, env):
        script = Path(__file__).resolve().parents[1] / "crates/client/src/controls.lua"
        ipc = str(self.root / "control")
        player = subprocess.Popen([
            "mpv", "--no-config", "--no-terminal", "--no-load-scripts", "--vo=null",
            "--ao=null", "--pause", "--start=1", "--sid=no", "--sub-auto=exact",
            f"--script={script}", f"--input-ipc-server={ipc}", movie,
        ], env=env)
        self.addCleanup(player.wait, timeout=5)
        self.addCleanup(player.terminate)
        sock = socket.socket(socket.AF_UNIX)
        self.addCleanup(sock.close)
        sock.settimeout(3)
        for _ in range(100):
            try:
                sock.connect(ipc)
                break
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(.05)
        stream = sock.makefile("rwb")
        self.addCleanup(stream.close)

        def command(*args):
            stream.write(json.dumps({"command": args, "request_id": 1}).encode() + b"\n")
            stream.flush()
            while True:
                reply = json.loads(stream.readline())
                if "request_id" in reply:
                    return reply.get("data")

        def expect(prop, expected):
            for _ in range(100):
                value = command("get_property", prop)
                if value == expected:
                    return
                time.sleep(.03)
            self.assertEqual(value, expected)

        expect("time-pos", 1)
        return command, expect

    @unittest.skipUnless(os.name == "posix" and shutil.which("mpv"), "needs mpv and Unix IPC")
    def test_pi_4k_controls_only_resume_their_own_pause(self):
        movie = self.root / "controls.mp4"
        subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                        "color=s=160x90:r=10:d=60", "-c:v", "mpeg4", movie], check=True)
        env = dict(self.env, SM_EXEC="/bin/true", SM_PAUSED_CONTROLS="1")
        command, expect = self.playback_controls(movie, env)

        def press(*keys):
            for key in keys:
                command("script-message", "sm-input", key)

        # While already paused, wrap left to More, then select Subtitles.
        press("left", "ok", "down", "down", "ok", "back", "right", "ok")
        expect("pause", False)
        press("menu")
        expect("pause", True)
        press("down", "down", "ok", "back")
        expect("pause", False)
        press("audio")
        expect("pause", True)
        press("back")
        expect("pause", False)
        press("ok")
        expect("pause", True)
        # Left on the bar focuses More, never a seek into the playing file.
        press("left", "ok", "back", "left", "left", "left", "ok")
        expect("mute", True)
        self.assertTrue(command("get_property", "pause"))
        press("up")
        expect("mute", False)
        press("menu", "ok")
        expect("pause", False)
        press("subs")
        expect("pause", True)
        press("disconnect", "back", "up")
        expect("volume", 108)
        self.assertTrue(command("get_property", "pause"))

    @unittest.skipUnless(os.name == "posix" and shutil.which("mpv"), "needs mpv and Unix IPC")
    def test_subtitle_menu(self):
        movies = self.root / "movies"
        movie = movies / "Example.mkv"
        embedded = self.root / "embedded.srt"
        cue = "1\n00:00:00,000 --> 00:00:05,000\n"
        embedded.write_text(cue + "Embedded\n")
        item = self.add_movie(movies, movie, "-i", embedded, "-c:s", "srt")
        (movies / "Subs").mkdir()
        (movies / "Subs/Example.en.srt").write_text(cue + "Matched\n")
        (movies / "Other.srt").write_text(cue + "Manual\n")
        play = self.command("play", id=item)
        (self.root / "sidecars.json").write_text(json.dumps([
            {"path": t["local_file"], "label": t["label"]} for t in play["sidecars"]
        ]))
        env = dict(self.env, SM_EXEC=str(client), SM_TRACK_DIR=str(self.root),
                   SM_MEDIA=str(item), SM_SESSION=play["session"], SM_AUTOSUB="no")
        command, expect = self.playback_controls(movie, env)
        for text in ["Embedded", "Matched", "Manual"]:
            # Reopening focuses the active track. The next row after the
            # matched file is Browse, where the first row is Parent folder.
            for key in ["subs", "down", "ok"] + (["down", "ok"] if text == "Manual" else []):
                command("script-message", "sm-input", key)
            expect("sub-text", text)
        for key in ["subs", "prev", "ok"]:
            command("script-message", "sm-input", key)
        expect("sid", False)
        self.assertTrue(command("get_property", "pause"))
        self.assertEqual(command("get_property", "time-pos"), 1)

    def test_shared_library_and_bridge(self):
        movies = self.root / "movies"
        movie = movies / "Example (2026).mp4"
        item_id = self.add_movie(movies, movie)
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
