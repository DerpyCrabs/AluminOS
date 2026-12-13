"""Root transaction copies stay independent with and without reflink support."""
import errno
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from system_root_store import copy_owned, SystemRootStore


class RootClone(unittest.TestCase):
    def test_independent_copy_and_exclusive_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            source=Path(temporary)/'source';destination=Path(temporary)/'destination'
            with source.open('wb') as stream:
                stream.write(b'original');stream.truncate(128*1024*1024)
            copy_owned(source,destination)
            with destination.open('r+b') as stream:stream.write(b'changed!')
            with source.open('rb') as stream:self.assertEqual(stream.read(8),b'original')
            with self.assertRaises(FileExistsError):copy_owned(source,destination)

    def test_large_root_pins_size_and_legacy_receipt_still_rejects_resizes(self):
        with tempfile.TemporaryDirectory() as temporary:
            store = SystemRootStore(temporary)
            path = Path(temporary)/('system-root-' + '0'*32 + '.raw')
            size = 3 * 1024**3
            with path.open('xb') as f:
                f.truncate(size)
            store.receipt.write_text(json.dumps(dict(image=path.name)))
            with self.assertRaises(ValueError):
                store.active()
            store.receipt.write_text(json.dumps(dict(image=path.name, size_bytes=size)))
            self.assertEqual(store.active()[0], path)
            with path.open('r+b') as f:
                f.truncate(size + 4096)
            with self.assertRaises(ValueError):
                store.active()

    def test_unsupported_clone_falls_back_to_independent_copy(self):
        with patch('system_root_store.fcntl.ioctl',side_effect=OSError(errno.EOPNOTSUPP,'unsupported')):
            self.test_independent_copy_and_exclusive_destination()


if __name__=='__main__':unittest.main()
