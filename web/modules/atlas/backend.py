"""Serves the Grad Atlas site (a single HTML file, kept out of this repository) and
stores its progress on the tablet instead of in one browser."""
import json

from core import HttpError, Raw

# The page is one file with inline code and images, so it gets its own policy.
CSP = ("default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; "
       "font-src data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'")


def setup(app):
    page = app.app.content / "atlas.html"
    store = app.store

    @app.route("GET", "status")
    def status(req):
        if not page.is_file():
            return {"ready": False}
        return {"ready": True, "updated": page.stat().st_mtime, "items": len(store.all("atlas"))}

    @app.route("GET", "page")
    def get_page(req):
        try:
            html = page.read_text("utf-8")
        except OSError:
            raise HttpError(404, "Grad Atlas isn't on the tablet yet.")
        # The saved values must be in localStorage before the page's own script runs.
        saved = json.dumps(store.all("atlas")).replace("<", "\\u003c").replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")
        bridge = f'<script type="application/json" id="sloppy-saved">{saved}</script><script src="/m/atlas/bridge.js"></script>'
        head = html.find("<head>")
        if head < 0:
            raise HttpError(500, "The Grad Atlas file isn't a complete page.")
        return Raw((html[:head + 6] + bridge + html[head + 6:]).encode(), "text/html; charset=utf-8",
                   {"Content-Security-Policy": CSP})

    @app.route("PUT", "progress")
    def put_progress(req):
        values = req.json()
        if not values or len(values) > 40:
            raise HttpError(400, "Nothing to save.")
        for k, v in values.items():
            if not k.startswith(("gradAtlas-", "atlas-")) or len(k) > 60 or not (v is None or isinstance(v, str)) or len(v or "") > 200_000:
                raise HttpError(400, "That isn't Grad Atlas progress.")
        with store.transaction():
            for k, v in values.items():
                if v is None:
                    store.run("DELETE FROM kv WHERE module='atlas' AND key=?", k)
                else:
                    store.set("atlas", k, v)
        store.backup()
        return {"ok": True}
