#!/usr/bin/env python3
"""Runner-side regressions for game input and benchmark admission."""
from pathlib import Path
import json
from types import SimpleNamespace
from unittest.mock import Mock
import struct
import zlib
import tempfile
import unittest

from nvk_compression import configuration,authenticated_configuration,launch_environment,marker,require_compression
from linux_vm import timedemo
from timing import parse, parse_gpu, present_mode, gpu_timing_enabled, require_gpu, parse_cpu_queue, parse_cpu_phases, benchmark_arguments, parse_progs_phases
from screenshot import validate_png
from input_check import poses, validate, exercise, send_command
from unittest.mock import patch


class GameContract(unittest.TestCase):
    def test_linux_file_trace_wraps_only_game_and_rejects_ambiguous_launch(self):
        from linux_vm import traced_init
        original='before\nenv NVK_DEBUG= stdbuf -oL -eL /game "${benchmark_args[@]}"\nafter\n'
        traced=traced_init(original)
        self.assertIn('env NVK_DEBUG= /usr/bin/strace ',traced)
        self.assertTrue(traced.endswith('stdbuf -oL -eL /game "${benchmark_args[@]}"\nafter\n'))
        for bad in ['',original+original]:
            with self.assertRaises(ValueError):traced_init(bad)

    def test_shared_archive_reuses_existing_download_and_rejects_corruption(self):
        from prepare import source_archive
        import hashlib
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            old=root/'target/vkquake-linux/vkquake.tar.gz'
            old.parent.mkdir(parents=True)
            old.write_bytes(b'upstream archive fixture')
            pin=dict(sha256=hashlib.sha256(old.read_bytes()).hexdigest())
            shared=source_archive(root,pin)
            self.assertFalse(old.exists())
            self.assertEqual(shared.read_bytes(),b'upstream archive fixture')
            self.assertEqual(source_archive(root,pin),shared)
            shared.write_bytes(b'corrupt')
            with self.assertRaisesRegex(ValueError,'SHA256 mismatch'):
                source_archive(root,pin)

    def test_linux_uses_complete_system_contract_before_launch(self):
        from linux_vm import run, digest
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);esp=root/'esp';esp.mkdir()
            image=configuration('1')
            for name in ('kernel','root'):
                item=root/name;item.write_bytes(b'authenticated input')
                image[name]=str(item);image[name+'_sha256']=digest(item)
            manifest=root/'manifest.json';manifest.write_text(json.dumps(image))
            selector=root/'image.json';selector.write_text(json.dumps(dict(manifest=str(manifest),sha256=digest(manifest))))
            validate=Mock(side_effect=RuntimeError('admission sentinel'))
            vfio=SimpleNamespace(__file__=str(root/'scripts/vfio-gpu.py'),validate_native_esp=validate)
            with self.assertRaisesRegex(RuntimeError,'admission sentinel'):
                run(vfio,selector,esp,root/'cycle',30,None,0,False,SimpleNamespace(enabled=lambda:False))
            validate.assert_called_once_with(esp,root,browser=True)
            outcome=json.loads((root/'cycle/outcome.json').read_text())
            self.assertFalse(outcome['success'])
            self.assertEqual(outcome['error'],'admission sentinel')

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
            def __init__(self):self.held={};self.ready_at=None;self.ready=False
            def call(self,command,args):
                self_test.assertEqual(command,'input-send-event')
                for event in args['events']:
                    if event['type']=='rel':continue
                    data=event['data'];name=data['key']['data']
                    self_test.assertIn(name,set('abcdefghijklmnopqrstuvwxyz0123456789')|{'spc','ret','grave_accent','f11','f12','shift','minus'})
                    if name=='shift':self.shift=data['down'];continue
                    if not data['down']:
                        self_test.assertGreaterEqual(self.clock-self.held.pop(name),.019, 'guest must observe a key hold')
                        continue
                    self.held[name]=self.clock
                    self_test.assertFalse(self.console_waiting, 'input before console transition settled')
                    if name=='ret':
                        if self.line=='map start':self.ready_at=self.clock+1.6
                        self.line=''
                    elif name=='f11':
                        self_test.assertTrue(self.ready, 'viewpos before map finished loading')
                        sample=[(0,0,0,0,90,0),(50,0,0,0,90,0),(50,0,0,0,2,0),(50,0,0,0,-86,0)][self.index]
                        self.serial+='Viewpos: (%i %i %i) %i %i %i\n'%sample;self.index+=1
                    elif name=='f12':
                        if self.screenshot:self.serial+='Wrote vkQuake-test.png\n'
                    elif name=='grave_accent':
                        self_test.assertFalse(0<self.index<4, 'sampling must preserve relative mouse mode')
                        self.line='';self.console_waiting=True
                    else:self.line+=' ' if name=='spc' else '_' if name=='minus' and self.shift else name
        self_test=self;qmp=QMP()
        def advance(seconds):
            qmp.clock+=seconds
            if qmp.ready_at is not None and qmp.clock>=qmp.ready_at and not qmp.ready:
                qmp.ready=True;qmp.serial+='player entered the game\n'
            if seconds>=.2:qmp.console_waiting=False
        for screenshot in (True,False):
            qmp=QMP();qmp.screenshot=screenshot
            with tempfile.TemporaryDirectory() as root,patch('input_check.time.sleep',side_effect=advance),patch('input_check.time.monotonic',side_effect=lambda:qmp.clock):
                self.assertTrue(exercise(qmp,lambda:qmp.serial,Path(root))['verified'])
                receipt=json.loads((Path(root)/'game-screenshot.json').read_text())
                self.assertEqual('error' in receipt,not screenshot)
                self.assertFalse(qmp.console_waiting)
                self.assertFalse(qmp.held)
                if not screenshot:
                    from screenshot import extract
                    with self.assertRaisesRegex(RuntimeError,'did not acknowledge'):
                        extract(None,'/unused',Path(root))

    def test_timedemo_overrides_inherited_frame_limiter_before_start(self):
        for vsync in (0,1):
            for gpu in (False,True):
                args=benchmark_arguments(vsync,gpu)
                settings={'host_maxfps':'200'}
                for i,arg in enumerate(args):
                    if arg.startswith('+'):
                        if arg=='+timedemo':self.assertEqual(settings['host_maxfps'],'0')
                        settings[arg[1:]]=args[i+1]
                self.assertEqual(settings['vid_vsync'],str(vsync))
                self.assertEqual(settings['timedemo'],'demo1')
                self.assertEqual('-timedemo-gputimes' in args,gpu)

    def test_intel_timedemo_selects_shared_shadow_path_before_demo(self):
        args=benchmark_arguments(0,True,intel=True)
        self.assertEqual(args[args.index('+r_rtshadows'):],['+r_rtshadows','0','+timedemo','demo1'])
        self.assertNotIn('+r_rtshadows',benchmark_arguments(0,True))

    def test_progs_phases_reject_incomplete_or_inconsistent_capture(self):
        report='timedemo-progs-phases count=1 capacity=3 frame_slot=0 units=ms\n'
        report+='timedemo-progs-phase attempt=0 filename=progs.dat bytes=123 success=1 complete=1 total_ms=3.0 file_ms=1.0 checksum_ms=1.5 vmprep_ms=0.5\n'
        report+='timedemo-progs-phases-end\n'
        self.assertEqual(parse_progs_phases(report)[0]['file_ms'],1.0)
        self.assertIsNone(parse_progs_phases('old capture'))
        for bad in (report+report,report.replace('count=1','count=2'),report.replace('complete=1','complete=0'),
                    report.replace('total_ms=3.0','total_ms=4.0'),report.replace('attempt=0','attempt=1'),
                    report.replace('file_ms=1.0','file_ms=nan')):
            with self.assertRaises(ValueError):parse_progs_phases(bad)

    def test_progs_file_stages_are_optional_complete_and_bounded(self):
        report='timedemo-progs-phases count=1 capacity=3 frame_slot=0 units=ms\n'
        report+='timedemo-progs-phase attempt=0 filename=csprogs.dat bytes=0 success=0 complete=1 total_ms=0.6 file_ms=0.6 checksum_ms=0.0 vmprep_ms=0.0 file_complete=1 open_ms=0.6 alloc_ms=0.0 read_ms=0.0 close_ms=0.0\n'
        report+='timedemo-progs-phases-end\n'
        self.assertEqual(parse_progs_phases(report)[0]['load_file_ms'],dict(open=0.6,alloc=0.0,read=0.0,close=0.0))
        loaded=report.replace('filename=csprogs.dat bytes=0 success=0','filename=progs.dat bytes=123 success=1').replace('open_ms=0.6 alloc_ms=0.0 read_ms=0.0 close_ms=0.0','open_ms=0.1 alloc_ms=0.1 read_ms=0.3 close_ms=0.1')
        self.assertEqual(parse_progs_phases(loaded)[0]['load_file_ms']['read'],0.3)
        for bad in (report.replace('file_complete=1','file_complete=0'),
                    report.replace('open_ms=0.6','open_ms=0.7'),
                    report.replace('read_ms=0.0','read_ms=nan'),
                    report.replace(' close_ms=0.0','')):
            with self.assertRaises(ValueError):parse_progs_phases(bad)

    def test_cpu_phase_identity_coverage_and_nested_durations(self):
        report='timedemo-cpu-phases count=1 capacity=65536 scope=completed-host-iterations\n'
        report+='timedemo-cpu-phase 0 host_frame=11 td_startframe=10 pre=0.7 key_input=0.1 cbuf=0.1 net=0.1 csprogs=0.1 input_cmd=0.1 server=0.1 csqc=0.1 demo=0.2 screen=2.0 post=0.3 draw_wait=1.9\n'
        report+='timedemo-cpu-phases-end\n'
        self.assertIsNone(parse_cpu_phases('old capture'))
        self.assertEqual(parse_cpu_phases(report)['rows_ms'][0]['draw_wait'],1.9)
        self.assertEqual(parse_cpu_phases(report.replace('timedemo-cpu-phases-end','ALSA: underrun\ntimedemo-cpu-phases-end')),parse_cpu_phases(report))
        for bad in (report+report,report.replace('count=1','count=2'),report.replace('host_frame=11','host_frame=12'),
                    report.replace('phase 0','phase 1'),report.replace('pre=0.7','pre=0.8'),
                    report.replace('draw_wait=1.9','draw_wait=2.1'),report.replace('demo=0.2','demo=nan'),
                    report.replace('timedemo-cpu-phases-end','')):
            with self.assertRaises(ValueError):parse_cpu_phases(bad)

    def test_cpu_queue_report_coverage_and_api_boundaries(self):
        report='timedemo-cpu-queue samples=2 overflow=0 scope=rendered-submissions mutex=excluded\n'
        report+='timedemo-cpu-queue-frame 0 1 1 0.500000000 1.250000000\n'
        report+='timedemo-cpu-queue-frame 1 1 0 0.750000000 0.000000000\ntimedemo-cpu-queue-end\n'
        self.assertIsNone(parse_cpu_queue('older capture',2))
        parsed=parse_cpu_queue(report,2)
        self.assertEqual(parsed['submit_ms'],[.5,.75])
        self.assertEqual(parsed['present_ms'],[1.25,0])
        self.assertEqual(parsed['present_called'],[True,False])
        measured = report.replace('mutex=excluded', 'mutex=separate').replace(
            '1.250000000\n', '1.250000000 0.125 0.25\n').replace(
            '0.000000000\n', '0.000000000 0.375 0\n')
        sample = parse_cpu_queue(measured, 2)
        self.assertEqual(sample['submit_lock_ms'], [.125, .375])
        self.assertEqual(sample['present_lock_ms'], [.25, 0])
        for bad in (measured.replace('0.375 0', '0.375 1'), measured.replace('0.125 0.25', '0.125')):
            with self.assertRaises(ValueError): parse_cpu_queue(bad, 2)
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

    def test_gpu_report_requires_complete_supported_submission_samples(self):
        report='timedemo-gpu samples=2 overflow=0 failures=0 valid_bits=36 period_ns=1.000000000 scope=rendered-submissions\n'
        report+='timedemo-gpu-frame 0 1 0.500000000 1.250000000\n'
        report+='timedemo-gpu-frame 1 1 0.750000000 0.000000000\ntimedemo-gpu-end\n'
        self.assertIsNone(parse_gpu('ordinary run'))
        sample = 'timedemo-fence-return 1 waited=0 cpu_seconds=4.125\n'
        self.assertEqual(parse_gpu(report + sample)['slot_fence_returns'][1],
                         dict(previous_submission=0, returned_seconds=4.125))
        for invalid in (sample + sample, sample.replace('waited=0', 'waited=1')):
            with self.assertRaises(ValueError):
                parse_gpu(report + invalid)
        extended=report.replace('0.500000000 1.250000000','0.500000000 1.250000000 8100 9100')
        with self.assertRaises(ValueError):parse_gpu(extended)
        extended=extended.replace('0.750000000 0.000000000','0.750000000 0.000000000 9200 10700')
        self.assertEqual(parse_gpu(extended)['gpu_timestamp_ticks'],[(8100,9100),(9200,10700)])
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

    def test_frame_statistics_preserve_first_and_use_nearest_rank(self):
        # First is deliberately the slowest; temporal order must survive sorting.
        values=[100]+list(range(1,100))
        seconds=sum(values)/1000
        report=f'timedemo-timing frames=100 samples=100 overflow=0 width=1280 height=720 vsync=0 msaa=4 seconds={seconds:.9f}\n'
        report+=''.join(f'timedemo-frame {i} {v/1000:.9f}\n' for i,v in enumerate(values))
        report+='timedemo-timing-end\n'
        result=parse(report)
        self.assertEqual(result['first_frame_ms'],100)
        self.assertEqual(result['percentile_method'],'nearest-rank')
        self.assertEqual(result['frame_ms'],dict(min=1,median=50.5,p95=95,p99=99,max=100))
        self.assertAlmostEqual(result['fps'],100/seconds)
        self.assertEqual(result['steady_start_ordinal'],1)
        self.assertEqual(result['steady_frames'],99)
        self.assertEqual(result['steady_frame_ms'],dict(min=1,median=50,p95=95,p99=99,max=99))
        self.assertAlmostEqual(result['steady_fps'],99/(seconds-.1))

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


class HostBoundaryTests(unittest.TestCase):
    def test_host_boundaries(self):
        import timing
        capture = ('timedemo-host-bounds count=2 clock=Sys_DoubleTime units=seconds\n'
                   'timedemo-host-bound 0 host_frame=7 begin=1.000000000 end=1.002000000\n'
                   'timedemo-host-bound 1 host_frame=8 begin=1.003000000 end=1.004000000\n'
                   'timedemo-host-bounds-end\n')
        rows = timing.parse_host_bounds(capture)
        assert rows[0]['outer_gap_ms'] is None
        assert abs(rows[1]['outer_gap_ms'] - 1) < 1e-9
        try:
            timing.parse_host_bounds(capture.replace('begin=1.003000000', 'begin=1.001000000'))
        except ValueError:
            pass
        else:
            raise AssertionError('overlapping host iterations accepted')


class TaskQueueProfileTests(unittest.TestCase):
    def test_actual_push_probe_handles_shutdown_sentinel_and_task_bounds(self):
        import re
        import subprocess
        # Compile the actual added probe, rather than a Python translation of
        # its guard. UBSan makes any out-of-range task lookup fail the test.
        source=Path(__file__).with_name('benchmark.patch').read_text()
        probe=re.search(r'^\+\tif \(queue == executable_task_queue[^\n]*\n\+\t\ttasks\[task_index\]\.profile->enqueued = Sys_DoubleTime \(\);$',source,re.M)
        self.assertIsNotNone(probe,'missing production queue-publication probe')
        body='\n'.join(line[1:] for line in probe[0].splitlines())
        harness = r'''#include <assert.h>
#include <stdint.h>
#define MAX_PENDING_TASKS 256u
struct profile { double enqueued; };
struct task { struct profile *profile; };
static struct task tasks[MAX_PENDING_TASKS];
static int executable_queue, free_queue;
static void *executable_task_queue = &executable_queue;
static unsigned clocks;
static double Sys_DoubleTime(void) { ++clocks; return 42.0; }
static void probe(void *queue, uint32_t task_index) {
''' + body + r'''
}
int main(void) {
    struct profile first = {0}, last = {0};
    tasks[0].profile = &first;
    tasks[MAX_PENDING_TASKS - 1].profile = &last;
    /* Shutdown's wakeup token is not an index, on either queue. */
    probe(executable_task_queue, UINT32_MAX);
    probe(executable_task_queue, MAX_PENDING_TASKS);
    probe(&free_queue, UINT32_MAX);
    probe(&free_queue, 0);
    probe(executable_task_queue, 1); /* diagnostics inactive for this task */
    assert(clocks == 0 && first.enqueued == 0 && last.enqueued == 0);
    probe(executable_task_queue, 0);
    probe(executable_task_queue, MAX_PENDING_TASKS - 1);
    assert(clocks == 2 && first.enqueued == 42.0 && last.enqueued == 42.0);
    tasks[0].profile = 0; /* completed/free task must not read the clock */
    probe(executable_task_queue, 0);
    assert(clocks == 2);
    return 0;
}
'''
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);c=root/'probe.c';binary=root/'probe'
            c.write_text(harness)
            built=subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',
                                  '-fsanitize=undefined','-fno-sanitize-recover=all',
                                  str(c),'-o',str(binary)],capture_output=True,text=True)
            self.assertEqual(built.returncode,0,built.stdout+built.stderr)
            ran=subprocess.run([str(binary)],capture_output=True,text=True)
            self.assertEqual(ran.returncode,0,ran.stdout+ran.stderr)


class RenderCorrelationTests(unittest.TestCase):
    def capture(self):
        # Three submissions for two completed host rows: a warmup submission
        # deliberately prevents deriving origins from ordinal positions.
        text = ('timedemo-gpu samples=3 overflow=0 failures=0 valid_bits=64 period_ns=1.000000000 scope=rendered-submissions\n'
                'timedemo-gpu-frame 0 1 1.0 0.1\n'
                'timedemo-gpu-frame 1 1 1.1 0.2\n'
                'timedemo-gpu-frame 2 1 1.2 0.3\ntimedemo-gpu-end\n'
                'timedemo-gpu-hosts samples=3\n'
                'timedemo-gpu-host 0 host_frame=6\n'
                'timedemo-gpu-host 1 host_frame=7\n'
                'timedemo-gpu-host 2 host_frame=8\ntimedemo-gpu-hosts-end\n'
                'timedemo-host-bounds count=2 clock=Sys_DoubleTime units=seconds\n'
                'timedemo-host-bound 0 host_frame=7 begin=10.000000000 end=10.010000000\n'
                'timedemo-host-bound 1 host_frame=8 begin=10.011000000 end=10.020000000\n'
                'timedemo-host-bounds-end\n'
                'timedemo-render-joins count=2 clock=Sys_DoubleTime units=seconds\n'
                'timedemo-render-join 0 host_frame=7 begin=10.001000000 end=10.009000000\n'
                'timedemo-render-join 1 host_frame=8 begin=0.000000000 end=0.000000000\n'
                'timedemo-render-joins-end\n'
                'timedemo-render-tasks count=1 overflow=0 clock=Sys_DoubleTime units=seconds\n'
                'timedemo-render-task 0 host_frame=7 task=begin worker=2 assigned=10.000000000 ready=10.002000000 enqueued=10.003000000 start=10.007000000 finish=10.008000000\n'
                'timedemo-render-tasks-end\n')
        return text

    def test_origin_and_task_delays_are_explicit_not_ordinal(self):
        result=parse_gpu(self.capture())
        self.assertEqual(result['gpu_host_frames'],[6,7,8])
        self.assertEqual([r['host_frame'] for r in result['host_bounds']],[7,8])
        row=result['render_tasks'][0]
        self.assertEqual((row['host_frame'],row['worker'],row['task']),(7,2,'begin'))
        for name,value in [('dependency_ms',2),('enqueue_ms',1),('queue_to_start_ms',4),('body_ms',1)]:
            self.assertAlmostEqual(row[name],value)
        self.assertAlmostEqual(result['render_joins'][0]['wait_ms'],8)
        self.assertEqual(result['render_joins'][1]['wait_ms'],0)

    def test_incomplete_and_impossible_correlations_fail_closed(self):
        text=self.capture()
        for old,new in [
            ('gpu-hosts samples=3','gpu-hosts samples=2'),
            ('gpu-host 1 host_frame=7','gpu-host 0 host_frame=7'),
            ('gpu-host 2 host_frame=8','gpu-host 2 host_frame=5'),
            ('overflow=0 clock=Sys_DoubleTime','overflow=1 clock=Sys_DoubleTime'),
            ('ready=10.002000000','ready=10.009000000'),
            ('finish=10.008000000','finish=0.000000000'),
            ('worker=2','worker=-1'),
            ('render-join 0 host_frame=7','render-join 0 host_frame=8'),
            ('end=10.009000000','end=10.019000000'),
            ('timedemo-render-tasks-end','unfinished'),
        ]:
            with self.subTest(old=old),self.assertRaises(ValueError):parse_gpu(text.replace(old,new))
        without_tasks=text[:text.index('timedemo-render-tasks count=')]
        with self.assertRaises(ValueError):parse_gpu(without_tasks)


if __name__=='__main__':unittest.main()
