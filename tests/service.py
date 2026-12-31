"""Integration tests. Only use private test folders and a random loopback port."""
from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
import unittest

binary = os.environ.get("TEST_BINARY", "target/debug/simple-media")


class Server(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.media = self.home / "drive"
        self.media.mkdir()
        self.env = dict(os.environ, SIMPLE_MEDIA_HOME=str(self.home / "data"))
        self.assertEqual(self.run_cli("enabled").returncode, 0)
        self.db = sqlite3.connect(self.home / "data/library.sqlite", isolation_level=None)
        self.addCleanup(self.db.close)
        self.db.execute("insert into roots(path,kind,name) values(?,'Movies','Test')", (str(self.media),))
        self.movie = self.media / "Example (2025).mp4"
        subprocess.run(["ffmpeg","-loglevel","error","-f","lavfi","-i","color=s=160x90:r=10:d=3","-c:v","mpeg4",self.movie],check=True)
        self.run_cli("scan")

    def run_cli(self, *args, check=True):
        return subprocess.run([binary, *args], env=self.env, capture_output=True, text=True, check=check)

    def test_boot_and_reconnect(self):
        self.db.execute("insert into settings values ('autostart','no')")
        self.assertEqual(self.run_cli("enabled",check=False).returncode, 1)
        self.db.execute("update media set pos=1.2")
        offline = self.home / "offline"
        self.media.rename(offline)
        self.run_cli("scan")
        self.assertEqual(self.db.execute("select online,pos from media").fetchall(),[(0,1.2)])
        offline.rename(self.media)
        self.run_cli("scan")
        self.assertEqual(self.db.execute("select title,year,online,pos,width from media").fetchall(),
                         [("Example","2025",1,1.2,160)])
        self.db.execute("update settings set val='yes' where key='autostart'")
        self.assertEqual(self.run_cli("enabled").returncode, 0)

    @contextmanager
    def running_server(self):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            port=sock.getsockname()[1]
        token=self.run_cli("token").stdout.strip()
        server=subprocess.Popen([binary,"server"],env=dict(self.env,SIMPLE_MEDIA_PORT=str(port)))
        def request(route,method="GET",auth=True,offset=None,body=None):
            headers={"Authorization":"Bearer "+token} if auth else {}
            if offset: headers["Range"]=offset
            conn=http.client.HTTPConnection("127.0.0.1",port,timeout=5)
            try:
                conn.request(method,route,body=body,headers=headers)
                res=conn.getresponse()
                return res.status,res.headers,res.read()
            finally:
                conn.close()
        try:
            for _ in range(90):
                try:
                    status, _, data = request("/v1/items")
                    break
                except ConnectionRefusedError:
                    time.sleep(.05)
            else:
                self.fail("Server did not start")
            self.assertEqual(status, 200)
            yield request, data
        finally:
            server.terminate()
            server.wait(timeout=5)

    def test_library_available_after_restart(self):
        # A worker opening the database while startup closes its connection
        # could deadlock SQLite 3.51.1 before the first request completed.
        self.db.execute("update media set pos=1.2")
        self.db.close()
        for attempt in range(10):
            with self.subTest(attempt=attempt), self.running_server() as (_, data):
                self.assertEqual(json.loads(data)[0]["pos"], 1.2)

    def test_stream(self):
        with self.running_server() as (request, data):
            self.assertNotIn("file",json.loads(data)[0])
            stream="/v1/files/1/stream"
            self.assertEqual(request(stream,auth=False)[0],401)
            actual=self.movie.read_bytes()
            self.assertEqual(request(stream)[2],actual)
            status,headers,body=request(stream,"HEAD")
            self.assertEqual((status,headers["Content-Length"],body),(200,str(len(actual)),b""))
            for offset,first,last in [("11-100",11,100),("25-",25,len(actual)-1),("-12",len(actual)-12,len(actual)-1)]:
                status,headers,body=request(stream,offset="bytes="+offset)
                self.assertEqual((status,body),(206,actual[first:last+1]))
                self.assertEqual(headers["Content-Range"],f"bytes {first}-{last}/{len(actual)}")
            self.assertEqual(request(stream,offset="bytes=999999-")[0],416)
            self.assertEqual(request("/v1/items/1/progress","POST",body='{"pos":1.5}')[0],200)
            self.assertEqual(json.loads(request("/v1/items")[2])[0]["pos"],1.5)
            self.movie.unlink()
            self.movie.symlink_to(self.home/"data/library.sqlite")
            self.assertEqual(request(stream)[0],404)


if __name__=="__main__":
    unittest.main()
