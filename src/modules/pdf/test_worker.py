import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import worker


class ReviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.enterContext(patch.multiple(worker, ROOT=root / "Documents",
            EXPORT=root / "Documents/Reviewed", DATA=root / "state",
            GUIDE=root / "state/Review guide.pdf"))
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


if __name__ == "__main__":
    unittest.main()
