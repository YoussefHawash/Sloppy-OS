import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import worker

RECEIVE = worker.Review.receive


class ReviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.enterContext(patch.multiple(worker, ROOT=root / "Documents",
            EXPORT=root / "Documents/Reviewed", DATA=root / "state",
            GUIDE=root / "state/Review guide.pdf"))
        self.enterContext(patch.object(worker.Review, "receive", return_value=""))
        self.review = worker.Review()
        self.send("library")

    def send(self, op, arg="", **extra):
        data, pixels = self.review.handle(dict(op=op, arg=arg, **extra))
        self.assertEqual(len(pixels), data.get("width", 0)*data.get("height", 0)*3)
        return data

    def test_resume_and_search(self):
        self.assertEqual(self.send("open", 0)["count"], 2)
        self.assertEqual(self.send("search", "transfer")["hits"], [])
        hit = self.send("search", "SSH")
        self.assertEqual(hit["page"], 2)
        self.assertTrue(hit["hits"])
        self.send("bookmark")
        self.send("note", "Check later")
        self.send("library")
        saved = self.send("open", 0)
        self.assertEqual((saved["page"], saved["bookmarks"], saved["note"]), (2, [2], "Check later"))
        with self.assertRaises(ValueError):
            self.send("jump", "3")

    def test_annotations_export_and_undo(self):
        before = worker.GUIDE.read_bytes()
        self.send("open", 0)
        self.send("pen", points=[[.1, .2], [.9, .2]])
        self.send("highlight", points=[[.25, .7], [.7, .7]])
        self.assertEqual(len(self.send("erase", points=[[.5, .2]])["marks"]), 1)
        self.assertEqual(len(self.send("undo")["marks"]), 2)
        self.send("note", "Comment")
        self.send("export")
        self.send("export")
        self.assertEqual(worker.GUIDE.read_bytes(), before)
        exports = list(worker.EXPORT.glob("*.pdf"))
        self.assertEqual(len(exports), 2)
        with worker.pdf.open(exports[0]) as copy:
            page = copy[0]
            self.assertEqual([a.type[1] for a in page.annots()], ["Ink", "Ink", "Text"])

    def test_rotated_and_nested(self):
        folder = worker.ROOT / "Courses"
        folder.mkdir()
        with worker.pdf.open() as doc:
            page = doc.new_page(width=400, height=200)
            page.set_rotation(90)
            doc.save(folder / "Slides.PDF")
        self.assertEqual(self.send("library")["files"][0], "Courses/Slides.PDF")
        self.send("open", 0)
        self.send("pen", points=[[.5, .25], [.7, .25]])
        self.send("export")
        with worker.pdf.open(next(worker.EXPORT.glob("*.pdf"))) as doc:
            page = doc[0]
            self.assertEqual(page.first_annot.vertices[0][0], (100., 100.))

    def test_bad_pdf(self):
        (worker.ROOT / "broken.pdf").write_bytes(b"broken")
        self.send("library")
        with self.assertRaises(worker.pdf.FileDataError):
            self.send("open", 0)
        self.assertEqual(self.send("open", 1)["page"], 1)


    def test_trash_restore_keeps_review(self):
        self.send("open", 0)
        self.send("note", "Keep me")
        self.send("library")
        self.send("delete", "0")
        self.assertFalse(worker.GUIDE.exists())
        self.assertEqual(self.send("library")["files"], [])
        self.assertEqual(self.send("trash")["files"], ["Review guide.pdf"])
        with self.assertRaises(ValueError):
            self.send("open", 0)
        self.assertEqual(self.send("restore", "0")["files"], [])
        self.send("library")
        self.assertEqual(self.send("open", 0)["note"], "Keep me")

    def test_taildrop_delete_and_purge(self):
        inbox = worker.ROOT / "Taildrop"
        inbox.mkdir()
        sheet = inbox / "Sheet.pdf"
        shutil.copy(worker.GUIDE, sheet)
        listing = self.send("taildrop")
        self.assertEqual(listing["files"], ["Taildrop/Sheet.pdf"])
        self.assertEqual((listing["cards"][0]["source"], listing["cards"][0]["pages"]), ("Taildrop", 2))
        self.assertTrue(listing["cards"][0]["cover"])
        self.send("delete", "0")
        self.assertFalse(sheet.exists())
        self.send("trash")
        self.send("purge", "0")
        self.assertEqual(list((worker.DATA / "trash").iterdir()), [])
        self.assertEqual(self.send("taildrop")["files"], [])

    def test_changed_file_is_not_deleted(self):
        path = worker.ROOT / "Notes.pdf"
        shutil.copy(worker.GUIDE, path)
        self.send("library")
        path.write_bytes(path.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            self.send("delete", "0")
        self.assertTrue(path.exists())

    def test_covers_are_cached(self):
        with patch.object(worker.Review, "cover", wraps=worker.Review.cover) as cover:
            self.send("library")
            self.assertEqual(cover.call_count, 0)
            os.utime(worker.GUIDE, ns=(1, 1))
            self.send("library")
            self.assertEqual(cover.call_count, 1)

    def test_taildrop_receive(self):
        calls = []
        def run(command, **_):
            calls.append(command)
            return subprocess.CompletedProcess(command, 0)
        inbox = worker.ROOT / "Taildrop"
        with patch.object(worker.subprocess, "run", run), patch.dict(os.environ):
            os.environ.pop("SLOPPY_PDF_PREVIEW", None)
            self.assertEqual(RECEIVE(), "")
            self.assertEqual(calls, [["tailscale", "file", "get", "--conflict=rename", str(inbox)]])
            self.assertTrue(inbox.is_dir())
            inbox.rmdir()
            inbox.symlink_to(worker.DATA)
            self.assertEqual(RECEIVE(), "Taildrop needs a local folder")
            self.assertEqual(len(calls), 1)


if __name__ == "__main__":
    unittest.main()
