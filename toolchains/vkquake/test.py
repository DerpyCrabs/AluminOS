#!/usr/bin/env python3
"""Runner-side regressions for game input volumes and benchmark admission."""
from pathlib import Path
import struct
import zlib
import tempfile
import unittest

from linux_vm import timedemo
from timing import parse, present_mode
from screenshot import validate_png
from input_check import poses, validate, exercise
from unittest.mock import patch
from volume import create, debug


class GameContract(unittest.TestCase):
    def test_screenshot_rejects_truncation_and_corrupt_payload(self):
        def chunk(kind,data):return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data))
        png=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',3,2,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(b'\0'*20))+chunk(b'IEND',b'')
        self.assertEqual(validate_png(png),(3,2))
        for bad in (b'',png[:-1],png+b'extra',png[:30]+bytes([png[30]^1])+png[31:]):
            with self.assertRaises(ValueError):validate_png(bad)

    def test_gameplay_requires_movement_and_repeated_relative_turns(self):
        samples=[(0,0,0,0,90,0),(50,0,0,0,90,0),(50,0,0,0,2,0),(50,0,0,0,-86,0)]
        self.assertTrue(validate(samples)['verified'])
        self.assertEqual(poses('Viewpos: (50 0 0) 0 -86 0\n'),[samples[-1]])
        for bad in (samples[:3],[samples[0],samples[0],*samples[2:]],samples[:3]+[samples[2]]):
            with self.assertRaises(ValueError):validate(bad)

    def test_gameplay_driver_uses_qmp_key_names(self):
        class QMP:
            serial='';line='';index=0;shift=False
            def call(self,command,args):
                self_test.assertEqual(command,'input-send-event')
                for event in args['events']:
                    if event['type']=='rel':continue
                    data=event['data'];name=data['key']['data']
                    self_test.assertIn(name,set('abcdefghijklmnopqrstuvwxyz0123456789')|{'spc','ret','grave_accent','f12','shift','minus'})
                    if name=='shift':self.shift=data['down'];continue
                    if not data['down']:continue
                    if name=='ret':
                        if self.line=='viewpos':
                            sample=[(0,0,0,0,90,0),(50,0,0,0,90,0),(50,0,0,0,2,0),(50,0,0,0,-86,0)][self.index]
                            self.serial+='Viewpos: (%i %i %i) %i %i %i\n'%sample;self.index+=1
                        self.line=''
                    elif name=='f12':self.serial+='Wrote vkQuake-test.png\n'
                    elif name=='grave_accent':self.line=''
                    else:self.line+=' ' if name=='spc' else '_' if name=='minus' and self.shift else name
        self_test=self;qmp=QMP()
        with tempfile.TemporaryDirectory() as root,patch('input_check.time.sleep'):
            self.assertTrue(exercise(qmp,lambda:qmp.serial,Path(root))['verified'])

    def test_frame_report_requires_complete_contiguous_intervals(self):
        report='timedemo-timing frames=2 samples=2 overflow=0 width=1280 height=720 vsync=0 msaa=4 seconds=0.030000000\n'
        report+='timedemo-frame 0 0.010000000\ntimedemo-frame 1 0.020000000\ntimedemo-timing-end\n'
        self.assertAlmostEqual(parse(report)['fps'],2/.03)
        self.assertEqual(parse(report)['frame_ms']['p99'],20)
        for broken in (report.replace('samples=2','samples=1'),report.replace('overflow=0','overflow=1'),
                       report.replace('frame 1','frame 2'),report.replace('seconds=0.030','seconds=0.040'),
                       report.replace('timedemo-timing-end','unfinished')):
            with self.assertRaises(ValueError):parse(broken)

    def test_uncapped_requires_actual_mode_before_measurement(self):
        report='Using FIFO present mode\nUsing IMMEDIATE present mode\ntimedemo-timing frames=969\nUsing FIFO present mode\n'
        self.assertEqual(present_mode(report,0),'IMMEDIATE')
        self.assertEqual(present_mode('Using FIFO present mode',1),'FIFO')
        for serial in ('', 'Using FIFO present mode', 'Using MAILBOX present mode',
                       'Using FIFO present mode\ntimedemo-timing frames=969\nUsing IMMEDIATE present mode'):
            with self.assertRaises(ValueError):present_mode(serial,0)

    def test_measurement_requires_a_real_timedemo(self):
        self.assertIsNone(timedemo('frames seconds fps'))
        self.assertEqual(timedemo('969 frames  16.1 seconds  60.0 fps\n'),
                         dict(frames=969,seconds=16.1,fps=60.0))
        self.assertEqual(timedemo('969 frames 1.9 seconds 521.8 fps')['frames'],969)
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
