"""Goals with steps. Everything lives in the tablet's SQLite file."""
import re
import time

from core import HttpError

SCHEMA = """
CREATE TABLE IF NOT EXISTS goals(
  id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, notes TEXT NOT NULL DEFAULT '',
  area TEXT NOT NULL DEFAULT '', due TEXT, position REAL NOT NULL, created REAL NOT NULL, done REAL, deleted REAL);
CREATE TABLE IF NOT EXISTS steps(
  id INTEGER PRIMARY KEY AUTOINCREMENT, goal INTEGER NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
  title TEXT NOT NULL, position REAL NOT NULL, done REAL);
CREATE INDEX IF NOT EXISTS steps_goal ON steps(goal);
"""
KEEP_DELETED = 30 * 86400


def clean(body, fields):
    """Validated column values from a request; unknown fields are an error."""
    out = {}
    for k, v in body.items():
        if k not in fields:
            raise HttpError(400, f"Unknown field: {str(k)[:40]}.")
        if k == "title":
            v = re.sub(r"\s+", " ", v).strip() if isinstance(v, str) else ""
            if not v:
                raise HttpError(400, "Give it a name first.")
            if len(v) > 300:
                raise HttpError(400, "Keep the name under 300 characters.")
        elif k == "notes":
            if not isinstance(v, str) or len(v) > 20000:
                raise HttpError(400, "Those notes are too long.")
        elif k == "area":
            v = re.sub(r"\s+", " ", v).strip()[:40] if isinstance(v, str) else ""
        elif k == "due":
            v = v or None
            if v is not None:
                try:
                    time.strptime(v, "%Y-%m-%d")
                except (ValueError, TypeError):
                    raise HttpError(400, "That date isn't valid.")
        elif k == "done":
            v = time.time() if v else None
        elif k == "position":
            if isinstance(v, bool) or not isinstance(v, (int, float)) or abs(v) > 1e15:
                raise HttpError(400, "That position isn't valid.")
        out[k] = v
    return out


def setup(app):
    db = app.store
    with db.lock:
        db.db.executescript(SCHEMA)

    def listing():
        goals = db.rows("SELECT id,title,notes,area,due,position,created,done FROM goals WHERE deleted IS NULL ORDER BY position,id")
        steps = {}
        for s in db.rows("SELECT id,goal,title,position,done FROM steps ORDER BY position,id"):
            steps.setdefault(s["goal"], []).append(s)
        for g in goals:
            g["steps"] = steps.get(g["id"], [])
        return goals

    def one(gid):
        for g in listing():
            if g["id"] == int(gid):
                return g
        raise HttpError(404, "That goal no longer exists.")

    def update(table, rid, values):
        if not values:
            raise HttpError(400, "Nothing to change.")
        # Column names come from the fixed sets given to clean(), never from the request.
        sql = f"UPDATE {table} SET " + ",".join(f"{k}=?" for k in values) + " WHERE id=?"
        if not db.run(sql, *values.values(), int(rid)).rowcount:
            raise HttpError(404, "That item no longer exists.")

    @app.route("GET", "list")
    def get_list(req):
        return {"goals": listing()}

    @app.route("POST", "goals")
    def add_goal(req):
        body = req.json()
        steps = body.pop("steps", [])
        if not isinstance(steps, list) or len(steps) > 200:
            raise HttpError(400, "Too many steps.")
        v = clean({"title": None, **body}, {"title", "notes", "area", "due"})
        names = [clean({"title": s}, {"title"})["title"] for s in steps]
        with db.transaction():
            top = db.rows("SELECT COALESCE(MIN(position),0)-1 AS p FROM goals")[0]["p"]
            gid = db.run("INSERT INTO goals(title,notes,area,due,position,created) VALUES(?,?,?,?,?,?)",
                         v["title"], v.get("notes", ""), v.get("area", ""), v.get("due"), top, time.time()).lastrowid
            for i, name in enumerate(names):
                db.run("INSERT INTO steps(goal,title,position) VALUES(?,?,?)", gid, name, i)
            db.run("DELETE FROM goals WHERE deleted < ?", time.time() - KEEP_DELETED)
        db.backup()
        return one(gid)

    @app.route("PATCH", r"goals/(\d{1,15})")
    def edit_goal(req, gid):
        one(gid)
        update("goals", gid, clean(req.json(), {"title", "notes", "area", "due", "done", "position"}))
        db.backup()
        return one(gid)

    @app.route("DELETE", r"goals/(\d{1,15})")
    def delete_goal(req, gid):
        update("goals", gid, {"deleted": time.time()})  # kept 30 days, so Undo works
        return {"ok": True}

    @app.route("POST", r"goals/(\d{1,15})/restore")
    def restore_goal(req, gid):
        update("goals", gid, {"deleted": None})
        return one(gid)

    @app.route("POST", r"goals/(\d{1,15})/steps")
    def add_step(req, gid):
        one(gid)
        v = clean({"title": None, **req.json()}, {"title"})
        with db.transaction():
            p = db.rows("SELECT COALESCE(MAX(position),0)+1 AS p FROM steps WHERE goal=?", int(gid))[0]["p"]
            db.run("INSERT INTO steps(goal,title,position) VALUES(?,?,?)", int(gid), v["title"], p)
        db.backup()
        return one(gid)

    @app.route("PATCH", r"steps/(\d{1,15})")
    def edit_step(req, sid):
        update("steps", sid, clean(req.json(), {"title", "done", "position"}))
        db.backup()
        return one(db.rows("SELECT goal FROM steps WHERE id=?", int(sid))[0]["goal"])

    @app.route("DELETE", r"steps/(\d{1,15})")
    def delete_step(req, sid):
        found = db.rows("SELECT goal FROM steps WHERE id=?", int(sid))
        if not found:
            raise HttpError(404, "That step no longer exists.")
        db.run("DELETE FROM steps WHERE id=?", int(sid))
        return one(found[0]["goal"])

    @app.route("GET", "export")
    def export(req):
        return {"exported": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "goals": listing()}
