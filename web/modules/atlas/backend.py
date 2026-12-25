"""Grad Atlas: the study-abroad plan. Its content is one JSON file made by
deploy/atlas-data.mjs and kept out of this repository; progress lives in the database."""
import json

from core import HttpError, Raw

# The name and shape the original site used, so progress from it still fits.
KEY = "gradAtlas-v3"
KINDS = ("saved", "tasks")


def ids(value):
    if not isinstance(value, list) or len(value) > 500 or not all(isinstance(i, str) and 0 < len(i) <= 80 for i in value):
        raise HttpError(400, "That isn't Grad Atlas progress.")
    return list(dict.fromkeys(value))


def setup(app):
    file = app.app.content / "atlas.json"
    store = app.store

    def stored():
        """Everything saved under KEY, including fields this module doesn't use."""
        try:
            value = json.loads(store.get("atlas", KEY) or "{}")
        except (TypeError, ValueError):
            value = {}
        return value if isinstance(value, dict) else {}

    def progress(value):
        return {k: value.get(k) or [] for k in KINDS}

    def write(value):
        store.set("atlas", KEY, json.dumps(value, ensure_ascii=False, separators=(",", ":")))

    @app.route("GET", "data")
    def get_data(req):
        try:
            return Raw(file.read_bytes(), "application/json")
        except OSError:
            raise HttpError(404, "Grad Atlas isn't on the tablet yet. Run scripts/deploy-web.sh on your computer to copy it over.")

    @app.route("GET", "progress")
    def get_progress(req):
        return progress(stored())

    @app.route("PATCH", "progress")
    def mark(req):
        """One tick or bookmark at a time, so two open pages can't undo each other."""
        body = req.json()
        kind, on = body.get("kind"), body.get("on")
        if kind not in KINDS or not isinstance(on, bool):
            raise HttpError(400, "That isn't Grad Atlas progress.")
        [one] = ids([body.get("id")])
        with store.transaction():
            value = stored()
            rest = [i for i in value.get(kind) or [] if i != one]
            value[kind] = ids(rest + [one] if on else rest)
            write(value)
        store.backup()
        return progress(value)

    @app.route("PUT", "progress")
    def replace(req):
        body = req.json()
        if set(body) != set(KINDS):
            raise HttpError(400, "That isn't Grad Atlas progress.")
        new = {k: ids(body[k]) for k in KINDS}
        with store.transaction():
            value = {**stored(), **new}
            write(value)
        store.backup()
        return progress(value)
