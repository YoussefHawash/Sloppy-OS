"""Sloppy Web core: HTTP server, module loader, cache, storage.

Standard library only, so the tablet needs nothing but python3.
A module is a folder in modules/ with a module.json and, optionally, a backend.py
that has `setup(app)`. See web/README.md.
"""
import collections
import email.utils
import gzip
import hashlib
import importlib.util
import json
import logging
import mimetypes
import os
import re
import sqlite3
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from concurrent.futures import ThreadPoolExecutor, wait
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent
log = logging.getLogger("web")
mimetypes.add_type("text/javascript", ".js")
mimetypes.add_type("font/woff2", ".woff2")

MAX_BODY = 1 << 20
MAX_FETCH = 24 << 20
UA = "Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36"

CSP = (
    "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; "
    "img-src 'self' https: data: blob:; connect-src 'self'; font-src 'self'; "
    "frame-src 'self' https://www.youtube-nocookie.com; "
    "object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'self'"
)


class HttpError(Exception):
    def __init__(self, status, message):
        super().__init__(message)
        self.status = status


class Raw:
    """A non-JSON response."""

    def __init__(self, body, ctype, headers=None, gzipped=False):
        self.body, self.ctype, self.headers, self.gzipped = body, ctype, headers or {}, gzipped


class Request:
    def __init__(self, method, path, query, body):
        self.method, self.path, self.query, self.body = method, path, query, body

    def json(self):
        try:
            value = json.loads(self.body or b"{}")
        except ValueError:
            raise HttpError(400, "The request body isn't valid JSON.")
        if not isinstance(value, dict):
            raise HttpError(400, "Expected a JSON object.")
        return value


def fetch(url, data=None, headers=None, timeout=25):
    """GET (or POST `data`) and return the body, un-gzipped and size-capped."""
    if not url.startswith("https://"):
        raise ValueError("only https sources are allowed")
    h = {"User-Agent": UA, "Accept": "*/*", "Accept-Encoding": "gzip", "Accept-Language": "en-US,en"}
    h.update(headers or {})
    end = time.monotonic() + timeout * 2
    with urllib.request.urlopen(urllib.request.Request(url, data=data, headers=h), timeout=timeout) as r:
        unzip = zlib.decompressobj(31) if r.headers.get("Content-Encoding") == "gzip" else None
        out, size = [], 0
        while chunk := r.read(65536):
            if unzip:
                chunk = unzip.decompress(chunk, MAX_FETCH - size + 1)
            size += len(chunk)
            if size > MAX_FETCH:
                raise ValueError("response too large")
            if time.monotonic() > end:
                raise TimeoutError("the source is too slow")
            out.append(chunk)
        if unzip:
            out.append(unzip.flush())
        return b"".join(out)


def explain(e):
    """A short reason a person can read."""
    if isinstance(e, urllib.error.HTTPError):
        if e.code in (403, 429):
            return "the site is limiting how often we can ask, so try again in an hour or two"
        return f"the site answered {e.code}"
    if isinstance(e, TimeoutError) or "timed out" in str(e):
        return "the site took too long to answer"
    if isinstance(e, (urllib.error.URLError, OSError)):
        return "couldn't connect to the site"
    return "the site sent something unexpected"


class Cache:
    """Values fetched from the internet. Nothing is fetched until somebody asks, so an
    unused site costs the tablet no work. Old values are served while a refresh runs,
    and survive restarts in <state>/cache."""

    RETRY = 60  # seconds between attempts at a failing source

    def __init__(self, folder):
        self.folder = Path(folder)
        self.folder.mkdir(parents=True, exist_ok=True)
        self.items = {}  # key -> {at, value, tried, error}
        self.running = {}  # key -> Future
        self.lock = threading.Lock()
        self.pool = ThreadPoolExecutor(6, thread_name_prefix="fetch")

    def _file(self, key):
        return self.folder / (re.sub(r"[^a-z0-9]+", "-", key.lower())[:60] + "-" + hashlib.sha1(key.encode()).hexdigest()[:8] + ".json")

    def _load(self, key):
        item = self.items.get(key)
        if item is None:
            item = {"at": 0, "value": None, "tried": 0, "error": None, "limited": False}
            try:
                saved = json.loads(self._file(key).read_text())
                item["at"], item["value"] = float(saved["at"]), saved["value"]
            except (OSError, ValueError, KeyError, TypeError):
                pass
            self.items[key] = item
        return item

    def _run(self, key, fn):
        try:
            value, error, limited = fn(), None, False
        except Exception as e:  # any source may fail in any way; the old value stays
            log.warning("fetch %s: %s: %s", key, type(e).__name__, str(e)[:200])
            value, error = None, explain(e)
            limited = isinstance(e, urllib.error.HTTPError) and e.code in (403, 429)
        now = time.time()
        with self.lock:
            item = self.items[key]
            item["tried"], item["error"], item["limited"] = now, error, limited
            if error is None:
                item["at"], item["value"] = now, value
            self.running.pop(key, None)
        if error is None:
            path = self._file(key)
            tmp = path.with_suffix(f".{threading.get_ident()}.tmp")
            try:
                tmp.write_text(json.dumps({"at": now, "value": value}))
                tmp.replace(path)
            except OSError as e:
                log.warning("cache write: %s", e)

    def want(self, key, ttl, fn, force=False, retry=RETRY):
        """Start a refresh if `key` is stale. Returns (item, future or None) at once."""
        now = time.time()
        with self.lock:
            item = self._load(key)
            job = self.running.get(key)
            stale = now - item["at"] > ttl or item["at"] > now + 60
            # `retry` is how long to leave a site alone after it said we ask too often.
            wait = 10 if force else retry if item["limited"] else min(retry, self.RETRY)
            if job is None and (stale or force) and now - item["tried"] > wait and (now - item["at"] > wait or item["at"] > now + 60):
                job = self.pool.submit(self._run, key, fn)
                # _run needs the lock to finish, so this always lands before its pop().
                self.running[key] = job
            return dict(item), job

    def settle(self, jobs, seconds=6):
        """Give running refreshes a moment. Returns {key: item} of those that finished."""
        wait([j for j in jobs.values()], seconds)
        with self.lock:
            return {k: dict(self.items[k]) for k, j in jobs.items() if j.done()}

    def get(self, key, ttl, fn, wait=30, force=False, retry=RETRY):
        """The value. A slightly old one is returned at once while a refresh runs; with
        nothing to show, or something long out of date, this waits for the refresh."""
        item, job = self.want(key, ttl, fn, force, retry)
        old = time.time() - item["at"] > 4 * ttl
        if job and (item["value"] is None or force or old):
            wait = wait if item["value"] is None else min(wait, 12)
            try:
                job.result(wait)
            except TimeoutError:
                pass
            with self.lock:
                item = dict(self.items[key])
        if item["value"] is None:
            raise HttpError(502, f"No data yet: {item['error'] or 'the source is still loading'}.")
        return item


class Store:
    """SQLite: one key-value table for settings, and whatever tables modules create."""

    def __init__(self, path):
        self.path = Path(path)
        self.lock = threading.RLock()
        self.db = sqlite3.connect(path, check_same_thread=False, isolation_level=None)
        self.db.row_factory = sqlite3.Row
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute("PRAGMA synchronous=FULL")  # a goal must survive a dead battery
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.execute("CREATE TABLE IF NOT EXISTS kv(module TEXT, key TEXT, value TEXT NOT NULL, updated REAL NOT NULL, PRIMARY KEY(module,key)) WITHOUT ROWID")

    def rows(self, sql, *args):
        with self.lock:
            return [dict(r) for r in self.db.execute(sql, args).fetchall()]

    def run(self, sql, *args):
        with self.lock:
            return self.db.execute(sql, args)

    def transaction(self):
        return _Transaction(self)

    def get(self, module, key, default=None):
        r = self.rows("SELECT value FROM kv WHERE module=? AND key=?", module, key)
        return json.loads(r[0]["value"]) if r else default

    def all(self, module):
        return {r["key"]: json.loads(r["value"]) for r in self.rows("SELECT key,value FROM kv WHERE module=?", module)}

    def set(self, module, key, value):
        self.run("INSERT INTO kv VALUES(?,?,?,?) ON CONFLICT(module,key) DO UPDATE SET value=excluded.value, updated=excluded.updated",
                 module, key, json.dumps(value), time.time())

    def backup(self, keep=14):
        """One copy a day in <state>/backups, made when something is written."""
        folder = self.path.parent / "backups"
        target = folder / time.strftime("%Y-%m-%d.sqlite")
        with self.lock:
            if target.exists():
                return
            folder.mkdir(exist_ok=True)
            tmp = target.with_suffix(".tmp")
            tmp.unlink(missing_ok=True)
            copy = sqlite3.connect(tmp)
            try:
                self.db.backup(copy)
            finally:
                copy.close()
            tmp.replace(target)
        for old in sorted(folder.glob("*.sqlite"))[:-keep]:
            old.unlink()


class _Transaction:
    def __init__(self, store):
        self.store = store

    def __enter__(self):
        self.store.lock.acquire()
        try:
            self.store.db.execute("BEGIN IMMEDIATE")
        except BaseException:
            self.store.lock.release()
            raise
        return self.store

    def __exit__(self, kind, *_):
        try:
            self.store.db.execute("ROLLBACK" if kind else "COMMIT")
        finally:
            self.store.lock.release()


class ModuleApi:
    """What a module's backend.py gets."""

    def __init__(self, app, mid):
        self.app, self.id = app, mid
        self.cache, self.store, self.state = app.cache, app.store, app.state

    def route(self, method, pattern):
        """`pattern` is a regex below /api/<module>/ ; its groups become arguments."""
        def add(fn):
            self.app.routes.append((method, re.compile(f"/api/{self.id}/{pattern}"), fn))
            return fn
        return add


class App:
    def __init__(self, state, content=None):
        self.state = Path(state)
        self.state.mkdir(parents=True, exist_ok=True)
        self.content = Path(content) if content else self.state / "content"
        self.cache = Cache(self.state / "cache")
        self.store = Store(self.state / "sloppy-web.sqlite")
        self.routes, self.modules, self.files = [], [], {}
        self.started = time.time()
        self.hosts = {"localhost", "127.0.0.1", "::1"} | set(filter(None, os.environ.get("SLOPPY_WEB_HOSTS", "").lower().split(",")))
        self._cpu, self._version = None, (0, "")
        self._load_modules()
        self.routes += [
            ("GET", re.compile("/api/modules"), lambda r: {"modules": self.modules}),
            ("GET", re.compile("/api/system"), lambda r: self.system()),
            ("GET", re.compile("/api/settings"), lambda r: self.store.all("core")),
            ("PUT", re.compile("/api/settings"), self.save_settings),
        ]

    def _load_modules(self):
        for folder in sorted((ROOT / "modules").iterdir()):
            if not (folder / "module.json").is_file():
                continue
            try:
                info = json.loads((folder / "module.json").read_text())
                info["id"] = folder.name
                if (folder / "backend.py").is_file():
                    spec = importlib.util.spec_from_file_location(f"module_{folder.name}", folder / "backend.py")
                    mod = importlib.util.module_from_spec(spec)
                    spec.loader.exec_module(mod)
                    mod.setup(ModuleApi(self, folder.name))
                info["style"] = (folder / "style.css").is_file()
                self.modules.append(info)
            except Exception:  # a broken module must not take the others down
                log.exception("module %s failed to load", folder.name)
        self.modules.sort(key=lambda m: m.get("order", 99))

    SETTINGS = {"modules", "place", "sidebar"}

    def save_settings(self, req):
        values = req.json()
        if not values or set(values) - self.SETTINGS:
            raise HttpError(400, "Unknown setting.")
        place = values.get("place")
        if place is not None:
            try:
                lat, lon = float(place["lat"]), float(place["lon"])
                ok = -90 <= lat <= 90 and -180 <= lon <= 180
                values["place"] = {"name": str(place["name"])[:60], "lat": lat, "lon": lon}
            except (KeyError, TypeError, ValueError):
                ok = False
            if not ok:
                raise HttpError(400, "That location isn't valid.")
        for key, value in values.items():
            self.store.set("core", key, value)
        return self.store.all("core")

    def system(self):
        """Tablet vitals, read straight from /proc and /sys."""
        def read(path, default=""):
            try:
                return Path(path).read_text().strip()
            except OSError:
                return default
        mem = {}
        for line in read("/proc/meminfo").splitlines():
            k, _, v = line.partition(":")
            mem[k] = int(v.split()[0]) * 1024
        cpu = [int(x) for x in read("/proc/stat").split("\n", 1)[0].split()[1:9]]
        busy, total = sum(cpu) - cpu[3] - cpu[4], sum(cpu)
        last, self._cpu = self._cpu, (busy, total)
        load = (busy - last[0]) / (total - last[1]) if last and total > last[1] else None
        temps = []
        for zone in Path("/sys/class/thermal").glob("thermal_zone*/temp"):
            try:
                temps.append(int(zone.read_text()) / 1000)
            except (OSError, ValueError):
                pass
        battery = None
        for psu in Path("/sys/class/power_supply").glob("*"):
            if read(psu / "type") == "Battery" and read(psu / "capacity").isdigit():
                battery = {"level": int(read(psu / "capacity")), "status": read(psu / "status")}
        disk = os.statvfs(self.state)
        return {
            "host": os.uname().nodename,
            "cpu": load, "cores": os.cpu_count(),
            "memTotal": mem.get("MemTotal"), "memFree": mem.get("MemAvailable"),
            "diskTotal": disk.f_blocks * disk.f_frsize, "diskFree": disk.f_bavail * disk.f_frsize,
            "temp": max((t for t in temps if 0 < t < 130), default=None),
            "battery": battery,
            "uptime": float(read("/proc/uptime", "0").split()[0]),
            "serverUptime": time.time() - self.started,
        }

    def host_ok(self, host):
        """Only answer to our own names, so a hostile page can't reach us by DNS rebinding."""
        name = host.lower()
        name = name[1:].split("]")[0] if name.startswith("[") else name.split(":")[0]
        return name in self.hosts

    def version(self):
        """Changes whenever any page file does. It is part of their addresses, so a
        browser can keep them for good and still notice an update at once."""
        checked, value = self._version
        if time.monotonic() - checked < 2:
            return value
        h = hashlib.sha256()
        for base in (ROOT / "static", ROOT / "modules"):
            for f in sorted(base.rglob("*")):
                if f.is_file() and f.suffix not in (".py", ".pyc"):
                    s = f.stat()
                    h.update(f"{f.relative_to(ROOT)} {s.st_size} {s.st_mtime_ns}\n".encode())
        self._version = time.monotonic(), h.hexdigest()[:12]
        return self._version[1]

    def static(self, path):
        path = re.sub(r"^/v/[0-9a-f]{12}(?=/)", "", path)
        m = re.fullmatch(r"/m/([a-z0-9-]+)/(.+)", path)
        base = ROOT / "modules" / m[1] if m else ROOT / "static"
        file = (base / (m[2] if m else path[1:])).resolve()
        if not file.is_relative_to(base) or not file.is_file() or file.suffix in (".py", ".pyc") or file.name.startswith("."):
            return None
        stamp = file.stat().st_mtime_ns
        hit = self.files.get(file)
        if not hit or hit[0] != stamp:
            body = file.read_bytes()
            ctype = mimetypes.guess_type(file.name)[0] or "application/octet-stream"
            text = ctype.startswith("text/") or ctype.endswith(("json", "javascript", "svg+xml"))
            hit = (stamp, gzip.compress(body, 6) if text else body, ctype + ("; charset=utf-8" if text else ""), text,
                   '"' + hashlib.sha256(body).hexdigest()[:20] + '"')
            self.files[file] = hit
        return hit


def handler(app):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        server_version, sys_version = "SloppyWeb", ""
        timeout = 60

        def log_message(self, fmt, *args):
            pass

        def reply(self, status, body, ctype="application/json", headers=None, gzipped=False):
            accepts = "gzip" in self.headers.get("Accept-Encoding", "")
            if gzipped and not accepts:
                body, gzipped = gzip.decompress(body), False
            zip_it = not gzipped and accepts and len(body) > 1400 and ctype.startswith(("application/json", "text/"))
            h = {"Content-Type": ctype, "Content-Length": str(len(body)), "Cache-Control": "no-store",
                 "Content-Security-Policy": CSP, "X-Content-Type-Options": "nosniff",
                 # YouTube's player needs an origin to embed; nobody gets the full URL.
                 "Referrer-Policy": "strict-origin-when-cross-origin", "Vary": "Accept-Encoding"}
            if gzipped:
                h["Content-Encoding"] = "gzip"
            h.update(headers or {})
            if status == 200 and self.command == "GET" and h["Cache-Control"] == "no-store":
                # The browser keeps a copy but asks first; "not changed" is a tiny answer.
                h["Cache-Control"], h["ETag"] = "private, no-cache", self.tag(body)
                if self.headers.get("If-None-Match") == h["ETag"]:
                    return self.unchanged(h["ETag"], h["Cache-Control"])
            if zip_it:
                body = gzip.compress(body, 5)
                h["Content-Encoding"] = "gzip"
                h["Content-Length"] = str(len(body))
            self.send_response(status)
            for k, v in h.items():
                self.send_header(k, v)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        @staticmethod
        def tag(body):
            return '"' + hashlib.sha256(body).hexdigest()[:20] + '"'

        def unchanged(self, tag, control):
            self.send_response(304)
            self.send_header("ETag", tag)
            self.send_header("Cache-Control", control)
            self.end_headers()

        def fail(self, status, message):
            self.reply(status, json.dumps({"error": message}).encode())

        def handle_any(self):
            try:
                length = int(self.headers.get("Content-Length") or 0)
            except ValueError:
                length = -1
            if length < 0 or length > MAX_BODY or self.headers.get("Transfer-Encoding"):
                self.close_connection = True
                return self.fail(413, "That request is too large.")
            body = self.rfile.read(length) if length else b""
            if not app.host_ok(self.headers.get("Host", "")):
                return self.fail(421, "This server doesn't answer to that name.")
            url = urllib.parse.urlsplit(self.path)
            path = urllib.parse.unquote(url.path)
            method = "GET" if self.command == "HEAD" else self.command
            # Other sites can't send this header without permission we never give (CORS).
            if method != "GET" and self.headers.get("X-Sloppy-Web") != "1":
                return self.fail(403, "Changes are only accepted from the site itself.")
            try:
                known = False
                for verb, pattern, fn in app.routes:
                    if m := pattern.fullmatch(path):
                        known = True
                        if verb == method:
                            query = dict(urllib.parse.parse_qsl(url.query))
                            out = fn(Request(method, path, query, body), *m.groups())
                            if isinstance(out, Raw):
                                return self.reply(200, out.body, out.ctype, out.headers, out.gzipped)
                            return self.reply(200, json.dumps(out, separators=(",", ":")).encode())
                if known:
                    return self.fail(405, "That action isn't available here.")
                if method == "GET" and path in ("/", "/index.html"):
                    page = (ROOT / "static/index.html").read_text().replace("@V@", app.version())
                    return self.reply(200, page.encode(), "text/html; charset=utf-8")
                if method == "GET" and not path.startswith("/api/") and (hit := app.static(path)):
                    _, data, ctype, zipped, tag = hit
                    # An older page asking under its old version must not keep a newer file.
                    keep = path.startswith("/v/") and path.split("/")[2] == app.version()
                    headers = {"ETag": tag, "Cache-Control": "public, max-age=31536000, immutable" if keep else "no-cache"}
                    if self.headers.get("If-None-Match") == tag:
                        return self.unchanged(tag, headers["Cache-Control"])
                    return self.reply(200, data, ctype, headers, zipped)
                self.fail(404, "Not found.")
            except HttpError as e:
                self.fail(e.status, str(e))
            except (BrokenPipeError, ConnectionResetError):
                self.close_connection = True
            except Exception:
                log.exception("%s %s", self.command, path)
                self.fail(500, "Something went wrong on the tablet. The details are in the server log.")

        do_GET = do_HEAD = do_POST = do_PUT = do_PATCH = do_DELETE = handle_any

    return Handler


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 32

    def handle_error(self, request, client_address):
        pass  # dropped connections


def serve(app, host="127.0.0.1", port=8080):
    return Server((host, port), handler(app))
