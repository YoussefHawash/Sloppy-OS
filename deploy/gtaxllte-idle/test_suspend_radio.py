from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import call, patch

import suspend_radio as radio


class RadioTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.marker = Path(temp.name) / "restore"
        self.enterContext(patch.multiple(radio, RESTORE=self.marker,
                                         RADIO=Path(temp.name) / "hci_uart_qca"))
        self.command = self.enterContext(patch.object(radio, "management"))
        self.on = "  current settings: powered le"
        self.off = "  current settings: le"

    def test_restore_after_resume(self):
        self.command.side_effect = [self.on, "", "", self.off, self.off, "", self.on]
        radio.prepare()
        self.assertTrue(self.marker.exists())
        radio.restore()
        self.assertFalse(self.marker.exists())
        self.assertEqual(self.command.call_args_list, [
            call("info"), call("con"), call("power", "off"), call("info"),
            call("info"), call("power", "on"), call("info")])

    def test_disabled_stays_disabled(self):
        self.command.return_value = self.off
        radio.prepare()
        radio.restore()
        self.command.assert_called_once_with("info")

    def test_connected_blocks_suspend(self):
        self.command.side_effect = [self.on, "connection"]
        with self.assertRaises(RuntimeError):
            radio.prepare()
        self.assertFalse(self.marker.exists())

    def test_failed_preparation_still_restores(self):
        self.command.side_effect = [self.on, "", TimeoutError(), self.off, "", self.on]
        with self.assertRaises(TimeoutError):
            radio.prepare()
        radio.restore()
        self.assertIn(call("power", "on"), self.command.call_args_list)
        self.assertFalse(self.marker.exists())
