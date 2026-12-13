"""Local PDF engine. One JSON line per reply, then width * height * 3 RGB bytes."""
import base64
import subprocess
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time

import pymupdf as pdf

ROOT = Path.home() / "Documents"
DATA = Path.home() / ".local/share/assistant/pdf"
EXPORT = ROOT / "Reviewed"
GUIDE = DATA / "Review guide.pdf"
pdf.TOOLS.mupdf_display_errors(False)


def atomic(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        temp.write(data)
    os.replace(temp.name, path)


def guide():
    if GUIDE.exists():
        return
    with pdf.open() as doc:
        for i, (title, body, rows) in enumerate([
            ("Make the page yours", "Try the tools on this practice document.", [
                ("01   Read", "Drag to pan a zoomed page. Tap the page number to jump."),
                ("02   Mark", "Choose Pen or Highlight and draw across this line."),
                ("03   Remember", "Add a page note or bookmark a page to return to it."),
            ]),
            ("From desk to tablet", "Your files stay on your own devices.", [
                ("01   Import", "Copy PDFs into Documents over SSH, then tap Refresh."),
                ("02   Find", "Search for a word. Next cycles through matching pages."),
                ("03   Share", "Export a marked copy to Documents/Reviewed."),
            ]),
        ]):
            page = doc.new_page(width=800, height=460)
            page.draw_rect(page.rect, color=None, fill=(.98, .97, .94))
            def label(x, y, text, size, color=(.10, .16, .22), font="helv"):
                page.insert_text((x, y), text, fontsize=size, color=color, fontname=font)
            teal = (.03, .43, .40)
            label(48, 52, "SLOPPY OS    /    PDF REVIEW", 13, teal, "hebo")
            label(705, 52, f"0{i+1} / 02", 13, teal)
            label(48, 116, title, 43, font="hebo")
            label(49, 151, body, 19)
            for j, (name, hint) in enumerate(rows):
                y = 196 + 72 * j
                page.draw_line((48, y), (752, y), color=(.76, .80, .79))
                label(48, y+41, name, 17, teal, "hebo")
                label(216, y+41, hint, 17)
        atomic(GUIDE, doc.tobytes(deflate=True))


class Review:
    def __init__(self):
        self.doc = None
        self.files = []
        self.cache = {}
        self.covers = {}
        self.section = "library"

    @staticmethod
    def receive():
        if os.environ.get("SLOPPY_PDF_PREVIEW"):
            return ""
        inbox = ROOT / "Taildrop"
        if inbox.is_symlink():
            return "Taildrop needs a local folder"
        try:
            inbox.mkdir(mode=0o700, exist_ok=True)
            result = subprocess.run(["tailscale", "file", "get", "--conflict=rename", str(inbox)],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=25)
            return "" if result.returncode == 0 else "Could not check Taildrop"
        except FileNotFoundError:
            return ""
        except (OSError, subprocess.TimeoutExpired):
            return "Taildrop unavailable. Try Refresh again."

    @staticmethod
    def identity(path):
        stat = path.stat()
        return stat.st_dev, stat.st_ino, stat.st_mtime_ns, stat.st_size

    def library(self, section="library", receive=False):
        if self.doc:
            self.doc.close()
        self.doc = None
        self.cache.clear()
        ROOT.mkdir(parents=True, exist_ok=True)
        message = self.receive() if receive else ""
        self.section = section
        trash = DATA / "trash"
        self.files = []
        names = []
        if section == "trash":
            for item in sorted(trash.glob("*/file.pdf"), reverse=True):
                try:
                    if item.is_file() and not item.is_symlink():
                        names.append((item.parent / "name").read_text())
                        self.files.append(item)
                except (OSError, UnicodeError):
                    pass  # A damaged entry must not hide the rest of the Trash.
        else:
            if not (DATA / "guide-hidden").exists():
                guide()
            folder = ROOT / "Taildrop" if section == "taildrop" else ROOT
            paths = [p for p in folder.rglob("*") if p.suffix.lower() == ".pdf"
                     and p.is_file() and not p.is_symlink() and p.resolve().is_relative_to(ROOT.resolve())]
            def recent(p):
                return max(self.record(p).stat().st_mtime if self.record(p).exists() else 0,
                           p.stat().st_mtime)
            self.files = sorted(paths, key=recent, reverse=True)
            names = [str(p.relative_to(ROOT)) for p in self.files]
            if section == "library" and GUIDE.exists():
                self.files.append(GUIDE)
                names.append(GUIDE.name)
        self.identities = [self.identity(p) for p in self.files]
        cards = []
        covers = {}
        for i, (name, path, identity) in enumerate(zip(names, self.files, self.identities)):
            folder = str(Path(name).parent)
            source = "Guide" if path == GUIDE else ("Documents" if folder == "." else folder)
            card = dict(name=Path(name).stem, source=source, full=name, cover="", pages=0)
            # Limit preview memory for very large libraries.
            if i < 36:
                key = (path, identity)
                covers[key] = self.covers.get(key) or self.cover(path)
                card.update(covers[key])
            cards.append(card)
        self.covers = covers
        return dict(files=names, cards=cards, library=True, section=section, message=message)

    @staticmethod
    def cover(path):
        try:
            with pdf.open(path) as doc:
                page = doc[0]
                scale = min(400/page.rect.width, 300/page.rect.height)
                pix = page.get_pixmap(matrix=pdf.Matrix(scale, scale), colorspace=pdf.csRGB, alpha=False)
                return dict(pages=len(doc), cover=base64.b64encode(pix.tobytes("jpeg", jpg_quality=82)).decode())
        except Exception:
            return dict(pages=0, cover="")  # A malformed or locked document must still be removable.

    def manage(self, op, index):
        if self.doc or not 0 <= index < len(self.files):
            raise ValueError("Refresh the library first.")
        path = self.files[index]
        if path.is_symlink() or self.identity(path) != self.identities[index]:
            raise ValueError("The file changed. Refresh before continuing.")
        if op == "delete" and self.section != "trash":
            if path != GUIDE and not path.resolve().is_relative_to(ROOT.resolve()):
                raise ValueError("File outside Documents")
            trash = DATA / "trash"
            trash.mkdir(parents=True, exist_ok=True, mode=0o700)
            entry = trash / str(time.time_ns())
            entry.mkdir(mode=0o700)
            (entry / "name").write_text(GUIDE.name if path == GUIDE else str(path.relative_to(ROOT)))
            if path == GUIDE:
                (entry / "guide").touch()
                (DATA / "guide-hidden").touch()
            path.rename(entry / "file.pdf")
            record = self.record(path)
            if record.exists():
                record.rename(entry / "review")
        elif self.section == "trash" and op in ("restore", "purge"):
            entry = path.parent
            if entry.parent != DATA / "trash" or entry.is_symlink():
                raise ValueError("Invalid trash entry")
            if op == "restore":
                is_guide = (entry / "guide").exists()
                dest = GUIDE if is_guide else ROOT / (entry / "name").read_text()
                if not is_guide and not dest.resolve().is_relative_to(ROOT.resolve()):
                    raise ValueError("Invalid restore location")
                dest.parent.mkdir(parents=True, exist_ok=True)
                record = self.record(dest)
                if dest.exists() or record.exists():
                    raise ValueError("That name is already in use. Move the other file first.")
                os.link(path, dest)
                if (entry / "review").exists():
                    (entry / "review").rename(record)
                if is_guide:
                    (DATA / "guide-hidden").unlink(missing_ok=True)
            path.unlink()
            for part in ("name", "guide", "review"):
                (entry / part).unlink(missing_ok=True)
            entry.rmdir()
        else:
            raise ValueError("Invalid library action")
        return self.library(self.section)

    @staticmethod
    def record(path):
        return DATA / (hashlib.sha256(os.fsencode(path)).hexdigest() + ".json")

    def open(self, index):
        if self.section == "trash":
            raise ValueError("Restore this PDF first.")
        path = self.files[index]
        doc = pdf.open(path)
        if not doc.is_pdf or doc.needs_pass or not len(doc):
            doc.close()
            raise ValueError("Choose a readable, unlocked PDF.")
        record = self.record(path)
        state = json.loads(record.read_text()) if record.exists() else {}
        stat = path.stat()
        identity = [stat.st_size, stat.st_mtime_ns]
        if state.get("source") != identity:
            # Keep a previous review if a different file replaced this path.
            if state:
                record.rename(record.with_suffix(f".{time.time_ns()}.bak"))
            state = dict(source=identity, page=0, bookmarks=[], marks={}, notes={})
        self.path, self.doc, self.state = path, doc, state
        self.cache.clear()
        self.query = ""
        self.hits = []
        self.undo = []

    def export(self):
        EXPORT.mkdir(exist_ok=True)
        with pdf.open(self.path) as out:
            for key in set(self.state["marks"]) | set(self.state["notes"]):
                page = out[int(key)]
                rect = page.rect
                for mark in self.state["marks"].get(key, []):
                    points = [pdf.Point(x * rect.width, y * rect.height) * page.derotation_matrix
                              for x, y in mark["points"]]
                    ink = page.add_ink_annot([[tuple(p) for p in points]])
                    yellow = mark["tool"] == "highlight"
                    ink.set_colors(stroke=(1, .78, 0) if yellow else (.08, .34, .94))
                    ink.set_border(width=rect.width * (.025 if yellow else .004))
                    ink.set_opacity(.42 if yellow else 1)
                    ink.update()
                note = self.state["notes"].get(key)
                if note:
                    page.add_text_annot(pdf.Point(18, 18) * page.derotation_matrix, note)
            # Never replace an earlier export, even on two taps in the same second.
            name = self.path.stem[:100]
            for number in range(1, 10000):
                dest = EXPORT / f"{name} - reviewed {number}.pdf"
                if not dest.exists():
                    break
            with dest.open("xb") as stream:
                try:
                    out.save(stream, deflate=True)
                except Exception:
                    dest.unlink()
                    raise
        return "Saved in Reviewed / " + dest.name

    def render(self, index):
        if index not in self.cache:
            page = self.doc[index]
            rect = page.rect
            scale = min(2100 / rect.width, 3100 / rect.height)
            if len(self.cache) >= 2:
                self.cache.pop(next(iter(self.cache)))
            pix = page.get_pixmap(matrix=pdf.Matrix(scale, scale), colorspace=pdf.csRGB)
            self.cache[index] = (pix.width, pix.height, pix.samples)
        return self.cache[index]

    def handle(self, request):
        op, arg = request["op"], request.get("arg", "")
        if op in ("library", "taildrop", "trash"):
            return self.library(op, receive=op != "trash"), b""
        if op in ("delete", "restore", "purge"):
            return self.manage(op, int(arg)), b""
        if op == "open":
            self.open(int(arg))
        if not self.doc:
            raise ValueError("Return to the library and reopen the PDF.")
        state = self.state
        old = index = state["page"]
        key = str(index)
        marks = state["marks"].get(key, [])
        message = ""
        if op == "jump":
            index = int(arg) - 1
        elif op == "bookmark":
            saved = state["bookmarks"]
            if index in saved:
                saved.remove(index)
            else:
                saved.append(index)
        elif op == "note":
            state["notes"][key] = arg.strip()
        elif op in ("pen", "highlight", "erase"):
            points = request["points"]
            if op == "erase":
                x, y = points[-1]
                # Distance to each segment in page-width units, newest stroke first.
                ratio = self.doc[index].rect.height / self.doc[index].rect.width
                def near(a, b):
                    u, v = b[0]-a[0], (b[1]-a[1])*ratio
                    dx, dy = x-a[0], (y-a[1])*ratio
                    t = min(1, max(0, (u*dx + v*dy) / max(1e-12, u*u + v*v)))
                    return (dx-u*t)**2 + (dy-v*t)**2 < .024**2
                for j in reversed(range(len(marks))):
                    line = marks[j]["points"]
                    if any(near(a, b) for a, b in zip(line, line[1:])):
                        self.undo.append((key, marks))
                        state["marks"][key] = marks[:j]+marks[j+1:]
                        break
            elif len(points) > 1:
                self.undo.append((key, marks))
                state["marks"][key] = marks + [dict(tool=op, points=points)]
            self.undo = self.undo[-40:]
        elif op == "undo" and self.undo:
            state["marks"][key] = self.undo.pop()[1]
        elif op == "export":
            message = self.export()
        elif op == "search":
            query = arg.strip()
            if query:
                start = index + int(query == self.query)
                for offset in range(len(self.doc)):
                    candidate = (start + offset) % len(self.doc)
                    page = self.doc[candidate]
                    found = page.search_for(query)
                    if found:
                        index = candidate
                        self.hits = []
                        for match in found:
                            r = match * page.rotation_matrix
                            self.hits.append([r.x0/page.rect.width, r.y0/page.rect.height,
                                              r.width/page.rect.width, r.height/page.rect.height])
                        break
                else:
                    self.hits = []
                    message = "No matching text"
            else:
                self.hits = []
            self.query = query
        if not 0 <= index < len(self.doc):
            raise ValueError(f"Enter a page from 1 to {len(self.doc)}.")
        if index != old:
            self.undo.clear()
            if op != "search":
                self.hits = []
        width, height, rgb = self.render(index) if op == "open" or index != old else (0, 0, b"")
        state["page"] = index
        key = str(index)
        atomic(self.record(self.path), json.dumps(state).encode())
        return dict(width=width, height=height, title=self.path.name, page=index+1,
                    count=len(self.doc), bookmarks=[p+1 for p in sorted(state["bookmarks"])],
                    note=state["notes"].get(key, ""), marks=state["marks"].get(key, []),
                    hits=self.hits, query=self.query, undo=bool(self.undo), message=message), rgb


if __name__ == "__main__":
    # Keep native library diagnostics out of the framed response stream.
    pipe = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)
    review = Review()
    for line in sys.stdin:
        try:
            reply, rgb = review.handle(json.loads(line))
        except Exception as error:
            reply, rgb = {"error": str(error)[:180]}, b""
        pipe.write(json.dumps(reply).encode() + b"\n")
        pipe.write(rgb)
        pipe.flush()
