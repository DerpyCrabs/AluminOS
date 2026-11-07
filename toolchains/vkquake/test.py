#!/usr/bin/env python3
"""Runner-side regressions for game input volumes and benchmark admission."""
from pathlib import Path
import struct
import tempfile
import unittest

from linux_vm import timedemo
from timing import parse
from volume import create, debug


class GameContract(unittest.TestCase):
    def test_frame_report_requires_complete_contiguous_intervals(self):
        report='timedemo-timing frames=2 samples=2 overflow=0 width=1280 height=720 vsync=0 msaa=4 seconds=0.030000000\n'
        report+='timedemo-frame 0 0.010000000\ntimedemo-frame 1 0.020000000\ntimedemo-timing-end\n'
        self.assertAlmostEqual(parse(report)['fps'],2/.03)
        self.assertEqual(parse(report)['frame_ms']['p99'],20)
        for broken in (report.replace('samples=2','samples=1'),report.replace('overflow=0','overflow=1'),
                       report.replace('frame 1','frame 2'),report.replace('seconds=0.030','seconds=0.040'),
                       report.replace('timedemo-timing-end','unfinished')):
            with self.assertRaises(ValueError):parse(broken)

    def test_measurement_requires_a_real_timedemo(self):
        self.assertIsNone(timedemo('frames seconds fps'))
        self.assertEqual(timedemo('969 frames  16.1 seconds  60.0 fps\n'),
                         dict(frames=969,seconds=16.1,fps=60.0))
        for text in ('0 frames 1 seconds 1 fps','969 frames 0 seconds 60 fps',
                     '969 frames 16.1 seconds 600 fps'):
            with self.assertRaises(ValueError):timedemo(text)

    def test_owned_volume_preserves_assets_and_writable_user_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);assets=root/'id1';assets.mkdir()
            pak=b'PACK'+struct.pack('<II',12,0)
            for name in ('PAK0.PAK','pak1.pak'):(assets/name).write_bytes(pak)
            disk=root/'game.raw'
            result=create(assets,disk)
            for name in ('pak0.pak','pak1.pak'):
                self.assertEqual(debug(disk,'cat /native/quake/id1/'+name),pak)
            self.assertEqual(debug(disk,'cat /native/quake-command'),
                             b'\0'.join(s.encode() for s in result['argv'])+b'\0')
            user=debug(disk,'stat /native/quake-user').decode()
            self.assertRegex(user,r'User:\s+1000')
            with self.assertRaises(FileExistsError):create(assets,disk)
            self.assertEqual(debug(disk,'cat /native/quake/id1/pak0.pak'),pak)
            link=root/'link.raw';link.symlink_to(disk)
            with self.assertRaises(FileExistsError):create(assets,link)
            (assets/'pak0.pak').write_bytes(pak)
            with self.assertRaisesRegex(ValueError,'ambiguous'):create(assets,root/'ambiguous.raw')
            self.assertFalse((root/'ambiguous.raw').exists())


if __name__=='__main__':unittest.main()
