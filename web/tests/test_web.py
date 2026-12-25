"""python3 -m unittest discover web/tests"""
import gzip
import http.client
import json
import os
import re
import socketserver
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import core  # noqa: E402
import feeds  # noqa: E402


class Site(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        core.log.setLevel("CRITICAL")
        cls.tmp = tempfile.TemporaryDirectory()
        state = Path(cls.tmp.name)
        (state / "content").mkdir()
        (state / "content/atlas.json").write_text('{"programs": [], "stages": []}')
        os.environ["SLOPPY_WEB_HOME"] = str(state / "home.sock")
        cls.app = core.App(state)
        cls.server = core.serve(cls.app, port=0)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.app.store.db.close()
        cls.tmp.cleanup()

    def call(self, method, path, body=None, headers=None, raw=False):
        c = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=5)
        h = {"X-Sloppy-Web": "1"} if method != "GET" else {}
        c.request(method, path, json.dumps(body) if body is not None else None, {**h, **(headers or {})})
        r = c.getresponse()
        data = r.read()
        c.close()
        return r.status, data if raw else json.loads(data)

    def test_modules_load(self):
        self.assertEqual([m["id"] for m in self.call("GET", "/api/modules")[1]["modules"]], ["news", "atlas", "space", "goals", "smarthome"])

    def test_only_own_names_and_own_pages(self):
        self.assertEqual(self.call("GET", "/api/modules", headers={"Host": "evil.example"})[0], 421)
        for header in ({"X-Sloppy-Web": ""}, {"X-Sloppy-Web": "0"}):
            self.assertEqual(self.call("POST", "/api/goals/goals", {"title": "x"}, header)[0], 403)

    def test_static_stays_in_its_folders(self):
        self.assertEqual(self.call("GET", "/", raw=True)[0], 200)
        for path in ("/../core.py", "/%2e%2e/core.py", "/m/goals/backend.py", "/m/goals/../../core.py", "/m/goals/%2e%2e/news/backend.py", "//etc/passwd", "/vendor"):
            self.assertEqual(self.call("GET", path, raw=True)[0], 404, path)

    def test_goal_life(self):
        s, g = self.call("POST", "/api/goals/goals", {"title": "  Learn \n Rust ", "due": "2027-02-28", "steps": ["a", "b"]})
        self.assertEqual((s, g["title"], len(g["steps"])), (200, "Learn Rust", 2))
        path = f"/api/goals/goals/{g['id']}"
        g = self.call("PATCH", f"/api/goals/steps/{g['steps'][0]['id']}", {"done": True})[1]
        self.assertTrue(g["steps"][0]["done"])
        self.assertTrue(self.call("PATCH", path, {"done": True, "area": "Study"})[1]["done"])
        self.assertEqual(self.call("DELETE", path)[0], 200)
        self.assertNotIn(g["id"], [x["id"] for x in self.call("GET", "/api/goals/list")[1]["goals"]])
        self.assertEqual(self.call("PATCH", path, {"title": "x"})[0], 404)
        self.assertEqual(self.call("POST", path + "/restore", {})[1]["id"], g["id"])
        self.assertTrue(list((self.app.state / "backups").glob("*.sqlite")))

    def test_goal_bad_input(self):
        for body in ({"title": " "}, {}, {"title": 5}, {"title": "x", "due": "2027-02-30"}, {"title": "x", "id": 1}, {"title": "x", "steps": [""]}, {"title": "x" * 301}):
            self.assertEqual(self.call("POST", "/api/goals/goals", body)[0], 400, body)
        self.assertEqual(self.call("PATCH", "/api/goals/goals/99999", {"title": "x"})[0], 404)
        self.assertEqual(self.call("GET", "/api/goals/goals")[0], 405)

    def test_smart_home(self):
        path = os.environ["SLOPPY_WEB_HOME"]
        self.assertEqual(self.call("GET", "/api/smarthome/state")[0], 503)
        asked, answers = [], {"state": {"switches": []}, "switch": {"on": True}, "sleep": {"error": "Sleep failed"}}

        class Helper(socketserver.StreamRequestHandler):
            def handle(self):
                asked.append(json.loads(self.rfile.readline()))
                self.wfile.write(json.dumps(answers[asked[-1]["op"]]).encode() + b"\n")
        with socketserver.ThreadingUnixStreamServer(path, Helper) as helper:
            threading.Thread(target=helper.serve_forever, daemon=True).start()
            self.assertEqual(self.call("GET", "/api/smarthome/state"), (200, {"switches": []}))
            light = {"device": "a", "dp": "1", "on": True}
            self.assertEqual(self.call("POST", "/api/smarthome/switch", light), (200, {"on": True}))
            self.assertEqual(self.call("POST", "/api/smarthome/sleep", {"device": "n1"}), (502, {"error": "Sleep failed"}))
            self.assertEqual(asked[1:], [{"op": "switch", **light}, {"op": "sleep", "device": "n1"}])
            for body in ({}, [], {**light, "on": 1}, {**light, "op": "sleep"}, {**light, "dp": 1}):
                self.assertEqual(self.call("POST", "/api/smarthome/switch", body)[0], 400, body)
            self.assertEqual(self.call("POST", "/api/smarthome/wake", {})[0], 400)
            self.assertEqual(self.call("POST", "/api/smarthome/run", {"device": "n1"})[0], 404)
            self.assertEqual(self.call("POST", "/api/smarthome/sleep", {"device": "n1"}, {"X-Sloppy-Web": ""})[0], 403)
            self.assertEqual(len(asked), 3)
            helper.shutdown()

    def test_atlas(self):
        self.assertEqual(self.call("GET", "/api/atlas/data")[1], {"programs": [], "stages": []})
        path = "/api/atlas/progress"
        # What the original site stored is kept, including what this module doesn't use.
        self.app.store.set("atlas", "gradAtlas-v3", '{"saved":["b1"],"tasks":["sim"],"stage":2}')
        self.assertEqual(self.call("GET", path)[1], {"saved": ["b1"], "tasks": ["sim"]})
        self.assertEqual(self.call("PATCH", path, {"kind": "saved", "id": "c4", "on": True})[1]["saved"], ["b1", "c4"])
        self.assertEqual(self.call("PATCH", path, {"kind": "saved", "id": "c4", "on": True})[1]["saved"], ["b1", "c4"])
        self.assertEqual(self.call("PATCH", path, {"kind": "tasks", "id": "sim", "on": False})[1]["tasks"], [])
        self.assertEqual(json.loads(self.app.store.get("atlas", "gradAtlas-v3")), {"saved": ["b1", "c4"], "tasks": [], "stage": 2})
        self.assertEqual(self.call("PUT", path, {"saved": ["x"], "tasks": ["y", "y"]})[1], {"saved": ["x"], "tasks": ["y"]})
        for body in ({"kind": "stage", "id": "a", "on": True}, {"kind": "saved", "id": 4, "on": True}, {"kind": "saved", "id": "a"}, {"kind": "saved", "on": True}):
            self.assertEqual(self.call("PATCH", path, body)[0], 400, body)
        for body in ({}, {"saved": []}, {"saved": "x", "tasks": []}, {"saved": [None], "tasks": []}):
            self.assertEqual(self.call("PUT", path, body)[0], 400, body)

    def test_browser_keeps_copies_safely(self):
        def get(path, tag=None):
            c = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=5)
            c.request("GET", path, headers={"Accept-Encoding": "gzip", **({"If-None-Match": tag} if tag else {})})
            r = c.getresponse()
            data = r.read()
            c.close()
            return r.status, data, r.headers
        page = get("/")[1]
        page = (gzip.decompress(page) if page[:2] == b"\x1f\x8b" else page).decode()
        version = re.search(r'src="(/v/[0-9a-f]{12})/app.js"', page)[1]
        self.assertNotIn("@V@", page)
        for file in ("/app.js", "/m/news/index.js", "/vendor/sat.js"):
            status, _, headers = get(version + file)
            self.assertEqual((status, "immutable" in headers["Cache-Control"]), (200, True), file)
            self.assertEqual(get("/v/000000000000" + file)[2]["Cache-Control"], "no-cache")
        self.assertEqual(get(version + "/m/goals/backend.py")[0], 404)
        self.assertEqual(get(version + "/../core.py")[0], 404)
        _, body, headers = get("/api/modules")
        self.assertEqual(headers["Cache-Control"], "private, no-cache")
        self.assertEqual(get("/api/modules", headers["ETag"])[:2], (304, b""))
        self.assertEqual(get("/api/modules", '"old"')[:2], (200, body))

    def test_settings(self):
        self.assertEqual(self.call("PUT", "/api/settings", {"place": {"name": "Cairo", "lat": "30", "lon": 31}})[1]["place"]["lat"], 30)
        for bad in ({"place": {"name": "x", "lat": 95, "lon": 0}}, {"place": {"name": "x", "lat": "nan", "lon": 0}}, {"nope": 1}, {}):
            self.assertEqual(self.call("PUT", "/api/settings", bad)[0], 400, bad)


class CacheTest(unittest.TestCase):
    def test_stale_values_survive_failures_and_restarts(self):
        core.log.setLevel("CRITICAL")
        with tempfile.TemporaryDirectory() as d:
            c = core.Cache(d)
            self.assertEqual(c.get("k", 60, lambda: [1])["value"], [1])
            calls = []
            c.get("k", 60, lambda: calls.append(1))
            self.assertEqual(calls, [])
            c = core.Cache(d)
            item = c.get("k", 0.0001, lambda: 1 / 0, retry=0)
            self.assertEqual((item["value"], bool(item["error"])), ([1], True))
            with self.assertRaises(core.HttpError):
                c.get("new", 60, lambda: 1 / 0)
            n = []
            jobs = [threading.Thread(target=lambda: c.get("one", 60, lambda: (n.append(1), time.sleep(.1)))) for _ in range(5)]
            [j.start() for j in jobs]
            [j.join() for j in jobs]
            self.assertEqual(len(n), 1)
            slow, quick = c.want("slow", 60, lambda: time.sleep(.5))[1], c.want("quick", 60, lambda: 7)[1]
            done = c.settle({"slow": slow, "quick": quick}, .2)
            self.assertEqual((list(done), done["quick"]["value"]), (["quick"], 7))
            c.pool.shutdown()


class Feeds(unittest.TestCase):
    def test_rss(self):
        a = feeds.parse(b"""<rss><channel><item><title>A &amp;amp; B &lt;b&gt;x&lt;/b&gt;</title><link>https://e.com/a</link>
          <pubDate>Thu, 24 Dec 2026 10:00:00 GMT</pubDate><description>&lt;img src="https://e.com/i.jpg"&gt;Hi</description></item>
          <item><title>Bad</title><link>javascript:alert(1)</link></item></channel></rss>""")
        self.assertEqual(len(a), 1)
        self.assertEqual((a[0]["title"], a[0]["image"], a[0]["summary"], a[0]["time"]), ("A & B x", "https://e.com/i.jpg", "Hi", 1798106400.0))

    def test_atom_and_entities(self):
        a = feeds.parse(b'<feed xmlns="http://www.w3.org/2005/Atom"><entry><title>T</title><link href="https://e.com/t"/><updated>2026-12-24T10:00:00Z</updated></entry></feed>')
        self.assertEqual(a[0]["time"], 1798106400.0)
        with self.assertRaises(ValueError):
            feeds.parse(b'<!DOCTYPE x [<!ENTITY a "b">]><rss/>')


if __name__ == "__main__":
    unittest.main()
