"""python3 -m unittest discover web/tests"""
import http.client
import json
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
        (state / "content/atlas.html").write_text("<!doctype html><html><head><title>x</title></head><body></body></html>")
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
        self.assertEqual([m["id"] for m in self.call("GET", "/api/modules")[1]["modules"]], ["news", "atlas", "space", "goals"])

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

    def test_atlas_progress_is_restored_safely(self):
        value = '{"tasks":["</script><script>alert(1)"]}'
        self.assertEqual(self.call("PUT", "/api/atlas/progress", {"gradAtlas-v3": value})[0], 200)
        page = self.call("GET", "/api/atlas/page", raw=True)[1].decode()
        saved = page.split('id="sloppy-saved">')[1].split("</script>")[0]
        self.assertEqual(json.loads(saved), {"gradAtlas-v3": value})
        self.assertLess(page.index("bridge.js"), page.index("<title>"))
        self.assertEqual(self.call("PUT", "/api/atlas/progress", {"other": "x"})[0], 400)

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
            c2 = [j.start() for j in jobs]
            [j.join() for j in jobs]
            self.assertEqual(len(n), 1)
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
