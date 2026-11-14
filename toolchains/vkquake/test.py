#!/usr/bin/env python3
"""Runner-side regressions for game input volumes and benchmark admission."""
from pathlib import Path
import struct
import zlib
import tempfile
import unittest

from nvk_compression import configuration,authenticated_configuration,launch_environment,marker,require_compression
from linux_vm import timedemo
from timing import parse, parse_gpu, present_mode, gpu_timing_enabled, require_gpu, parse_cpu_queue
from screenshot import validate_png
from input_check import poses, validate, exercise, send_command
from unittest.mock import patch
from volume import create, debug


class GameContract(unittest.TestCase):
    def test_linux_compression_selector_is_strict_and_changes_only_game_environment(self):
        for value,flag in [('1',''),('0','no_compression')]:
            config=configuration(value)
            self.assertEqual(authenticated_configuration(config),config)
            self.assertEqual(launch_environment(config),"env NVK_DEBUG='"+flag+"' ")
            self.assertEqual(config['nvk_compression'],value=='1')
        for value in ['',None,0,1,False,True,'true','false','2','0 ','no_compression','1; echo bad']:
            with self.assertRaises(ValueError):configuration(value)
        for image in [{},{'nvk_compression':1,'nvk_debug':''},
                      {'nvk_compression':False,'nvk_debug':''},
                      {'nvk_compression':True,'nvk_debug':'no_compression'},
                      {'nvk_compression':False,'nvk_debug':'no_compression,push_sync'}]:
            with self.assertRaises(ValueError):authenticated_configuration(image)

    def test_linux_compression_validator_requires_matching_premeasurement_marker(self):
        for value in ['0','1']:
            config=configuration(value);line=marker(config)
            serial=line+'\nUsing IMMEDIATE present mode\ntimedemo-timing frames=969 msaa=4\n'
            result=require_compression(config,serial)
            self.assertTrue(result['nvk_compression_verified'])
            self.assertEqual(result['nvk_compression'],value=='1')
            for bad in [serial.replace(line,''),serial+line+'\n',
                        serial.replace(line,marker(configuration('1' if value=='0' else '0'))),
                        'timedemo-timing frames=969 msaa=4\n'+line+'\n']:
                with self.assertRaises(ValueError):require_compression(config,bad)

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

    def test_quit_command_keeps_key_transitions_separate(self):
        events=[];clock=[0];held={}
        class QMP:
            def call(qmp,name,args):
                self.assertEqual(name,'input-send-event');self.assertEqual(len(args['events']),1)
                data=args['events'][0]['data'];key=data['key']['data']
                events.append((key,data['down']))
                if data['down']:held[key]=clock[0]
                else:self.assertGreaterEqual(clock[0]-held.pop(key),.019)
        with patch('input_check.time.sleep',side_effect=lambda seconds:clock.__setitem__(0,clock[0]+seconds)):
            send_command(QMP(),'quit')
        self.assertEqual(events,[(key,down) for key in ['q','u','i','t','ret'] for down in (True,False)])
        self.assertFalse(held)

    def test_gameplay_driver_uses_qmp_key_names(self):
        class QMP:
            serial='';line='';index=0;shift=False;console_waiting=False;clock=0
            def __init__(self):self.held={}
            def call(self,command,args):
                self_test.assertEqual(command,'input-send-event')
                for event in args['events']:
                    if event['type']=='rel':continue
                    data=event['data'];name=data['key']['data']
                    self_test.assertIn(name,set('abcdefghijklmnopqrstuvwxyz0123456789')|{'spc','ret','grave_accent','f12','shift','minus'})
                    if name=='shift':self.shift=data['down'];continue
                    if not data['down']:
                        self_test.assertGreaterEqual(self.clock-self.held.pop(name),.019, 'guest must observe a key hold')
                        continue
                    self.held[name]=self.clock
                    self_test.assertFalse(self.console_waiting, 'input before console transition settled')
                    if name=='ret':
                        if self.line=='viewpos':
                            sample=[(0,0,0,0,90,0),(50,0,0,0,90,0),(50,0,0,0,2,0),(50,0,0,0,-86,0)][self.index]
                            self.serial+='Viewpos: (%i %i %i) %i %i %i\n'%sample;self.index+=1
                        self.line=''
                    elif name=='f12':self.serial+='Wrote vkQuake-test.png\n'
                    elif name=='grave_accent':self.line='';self.console_waiting=True
                    else:self.line+=' ' if name=='spc' else '_' if name=='minus' and self.shift else name
        self_test=self;qmp=QMP()
        def advance(seconds):
            qmp.clock+=seconds
            if seconds>=.2:qmp.console_waiting=False
        with tempfile.TemporaryDirectory() as root,patch('input_check.time.sleep',side_effect=advance):
            self.assertTrue(exercise(qmp,lambda:qmp.serial,Path(root))['verified'])

    def test_cpu_queue_report_coverage_and_api_boundaries(self):
        report='timedemo-cpu-queue samples=2 overflow=0 scope=rendered-submissions mutex=excluded\n'
        report+='timedemo-cpu-queue-frame 0 1 1 0.500000000 1.250000000\n'
        report+='timedemo-cpu-queue-frame 1 1 0 0.750000000 0.000000000\ntimedemo-cpu-queue-end\n'
        self.assertIsNone(parse_cpu_queue('older capture',2))
        parsed=parse_cpu_queue(report,2)
        self.assertEqual(parsed['submit_ms'],[.5,.75])
        self.assertEqual(parsed['present_ms'],[1.25,0])
        self.assertEqual(parsed['present_called'],[True,False])
        for bad in (report+report,report.replace('samples=2','samples=3'),
                    report.replace('overflow=0','overflow=1'),report.replace('frame 0 1','frame 0 0'),
                    report.replace('frame 1 1 0','frame 1 1 1',1).replace('0.000000000','nan'),
                    report.replace('1.250000000','-1.0'),report.replace('0.000000000','1.0'),
                    report.replace('frame 1','frame 0'),report.replace('timedemo-cpu-queue-end','')):
            with self.assertRaises(ValueError):parse_cpu_queue(bad,2)

    def test_gpu_timing_selector_and_required_report(self):
        self.assertFalse(gpu_timing_enabled('0'))
        self.assertTrue(gpu_timing_enabled('1'))
        for value in ('', 'true', '2', None):
            with self.assertRaises(ValueError):gpu_timing_enabled(value)
        self.assertIsNone(require_gpu('ordinary run',False))
        with self.assertRaises(ValueError):require_gpu('ordinary run',True)
        with self.assertRaises(ValueError):create(None,None,gpu_timing=1)

    def test_gpu_report_requires_complete_supported_submission_samples(self):
        report='timedemo-gpu samples=2 overflow=0 failures=0 valid_bits=36 period_ns=1.000000000 scope=rendered-submissions\n'
        report+='timedemo-gpu-frame 0 1 0.500000000 1.250000000\n'
        report+='timedemo-gpu-frame 1 1 0.750000000 0.000000000\ntimedemo-gpu-end\n'
        self.assertIsNone(parse_gpu('ordinary run'))
        self.assertEqual(parse_gpu(report)['gpu_elapsed_ms'],[.5,.75])
        self.assertEqual(parse_gpu(report)['cpu_fence_wait_ms'],[1.25,0])
        for broken in (report+report,report.replace('samples=2','samples=3'),
                       report.replace('overflow=0','overflow=1'),report.replace('failures=0','failures=1'),
                       report.replace('valid_bits=36','valid_bits=0'),report.replace('valid_bits=36','valid_bits=65'),
                       report.replace('period_ns=1.','period_ns=0.'),report.replace('frame 1 1','frame 2 1'),
                       report.replace('frame 1 1','frame 1 0'),report.replace('0.750000000','nan'),
                       report.replace('timedemo-gpu-end','unfinished'),
                       report.replace('timedemo-gpu-end','timedemo-gpu-frame 2 1 1 0\ntimedemo-gpu-end')):
            with self.assertRaises(ValueError):parse_gpu(broken)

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
