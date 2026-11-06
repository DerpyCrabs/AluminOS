import tempfile
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import guest

class UnmountTests(unittest.TestCase):
    def test_waits_for_background_process_without_lazy_unmount(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(guest, 'OUT', Path(directory)), \
             patch.object(guest.subprocess, 'run', side_effect=[SimpleNamespace(returncode=32, stderr='busy'), SimpleNamespace(returncode=0)]) as command, \
             patch.object(guest.time, 'sleep'):
            guest.unmount()
            self.assertEqual(command.call_count, 2)
            self.assertEqual(command.call_args.args[0], ['umount', str(guest.MOUNT)])

    def test_refuses_to_continue_if_still_busy(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(guest, 'OUT', Path(directory)), \
             patch.object(guest.subprocess, 'run', return_value=SimpleNamespace(returncode=32, stderr='busy')), \
             patch.object(guest.time, 'monotonic', side_effect=[0, 21]):
            with self.assertRaisesRegex(RuntimeError, 'still busy'):
                guest.unmount()

if __name__ == '__main__':
    unittest.main()
