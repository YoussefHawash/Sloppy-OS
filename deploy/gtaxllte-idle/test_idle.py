import unittest
from unittest.mock import call, patch
from pathlib import Path
from tempfile import TemporaryDirectory

import idle


class Policy(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.paths = {}
        for name, initial in (("PANEL", "0"), ("ONLINE", "0"), ("WAKE", "enabled")):
            path = Path(temp.name) / name
            path.write_text(initial)
            self.paths[name] = path
        self.enterContext(patch.multiple(idle, **self.paths))

    def test_suspend_requires_dark_unplugged_and_wake_enabled(self):
        with patch.object(idle, "run", return_value=1):
            self.assertTrue(idle.can_suspend())
            for name, value in (("PANEL", "139"), ("ONLINE", "1"), ("WAKE", "disabled")):
                path = self.paths[name]
                before = path.read_text()
                path.write_text(value)
                self.assertFalse(idle.can_suspend())
                path.write_text(before)

    def test_open_audio_or_failed_check_blocks_sleep(self):
        with patch.object(Path, "glob", return_value=[Path("/dev/snd/pcmC0D0p")]):
            for result in (0, -1):
                with patch.object(idle, "run", return_value=result):
                    self.assertFalse(idle.can_suspend())

    def test_disabled_suspend_waits_for_screen_events_only(self):
        with patch.object(idle.select, "poll") as poll, \
                patch.object(idle, "DELAY", 0), \
                patch.object(idle, "apply") as apply, \
                patch.object(idle, "can_suspend") as check, \
                patch.object(idle, "run") as run:
            poll.return_value.poll.side_effect = StopIteration
            with self.assertRaises(StopIteration):
                idle.monitor()
            poll.return_value.poll.assert_called_once_with()
            apply.assert_called_once_with(True)
            check.assert_not_called()
            run.assert_not_called()

    def test_wake_cancels_pending_suspend_and_next_dark_period_rearms(self):
        now = 0
        waits = []

        def advance(timeout=None):
            nonlocal now
            waits.append(timeout)
            if len(waits) == 1:
                now += 5
                self.paths["PANEL"].write_text("139")
            elif len(waits) == 2:
                now += 60
                self.paths["PANEL"].write_text("0")
            elif len(waits) == 3:
                now += 120
            else:
                raise StopIteration

        with patch.object(idle.select, "poll") as poll, \
                patch.object(idle.time, "monotonic", side_effect=lambda: now), \
                patch.object(idle, "DELAY", 120), \
                patch.object(idle, "apply") as apply, \
                patch.object(idle, "can_suspend", return_value=True), \
                patch.object(idle, "run") as run:
            poll.return_value.poll.side_effect = advance
            with self.assertRaises(StopIteration):
                idle.monitor()
            self.assertEqual(waits, [120000, None, 120000, 120000])
            self.assertEqual(apply.call_args_list, [call(True), call(False), call(True)])
            run.assert_called_once_with("/usr/bin/systemctl", "--check-inhibitors=yes", "suspend")

    def test_busy_slot_does_not_block_other_transitions(self):
        with patch.object(idle, "control", side_effect=[True, False, True, True]) as control, \
                patch.object(idle, "run", return_value=0) as run:
            idle.apply(True)
            idle.apply(False)
            self.assertEqual(control.call_args_list, [
                call("display_off", True), call("slot_paused", True),
                call("display_off", False), call("slot_paused", False)])
            self.assertEqual([args.args[-1] for args in run.call_args_list], ["on", "off"])


if __name__ == "__main__":
    unittest.main()
