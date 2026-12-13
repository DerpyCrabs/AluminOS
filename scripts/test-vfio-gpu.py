import importlib.util
import io
import tarfile
from pathlib import Path
import unittest
import subprocess
import json
import tempfile
from unittest.mock import patch, Mock

spec = importlib.util.spec_from_file_location('vfio', Path(__file__).with_name('vfio-gpu.py'))
v = importlib.util.module_from_spec(spec)
spec.loader.exec_module(v)


def motion_fixture():
    rows = []
    for i in range(1200):
        r, f = divmod(i, 300); start = 1_000_000_000 + i*16_666_667
        rows.append(f'AluminOS: MESA motion round={r} frame={f} start={start} captured={start+1000} submitted={start+100_000} retired={start+16_000_000} stamp={i+100} polls=10')
    rows.extend(f'AluminOS: MESA motion-memory round={r} free=4096 baseline-free=8192 context-bytes=8192 baseline-context=4096 memory=0 vram=0 views=0 baseline-memory=0 baseline-vram=0 baseline-views=0 payload-bytes=0 baseline-payload=0' for r in range(4))
    rows.append('AluminOS: MESA motion-done rounds=4 frames=300 extent=1920x1080 upload-bytes=0 final-pixels=verified close=reclaimed vram-restored=1 sysmem=payload-reclaimed pool=plateau polling=busy')
    return '\n'.join(rows)

class StaticDesktop(unittest.TestCase):
    def test_graphics_receipts_cover_the_entire_interval(self):
        for final, success in [((8, 3), True), ((9, 3), False), ((8, 4), False)]:
            with self.subTest(final=final), tempfile.TemporaryDirectory() as tmp:
                rows = (f'graphics-idle seq=10 ns=10000000000 submits=8 flips=3\n'
                        f'graphics-idle seq=11 ns=70000000000 submits={final[0]} flips={final[1]}\n')
                read = Mock(side_effect=['', rows])
                with patch.object(v.time, 'monotonic', return_value=0):
                    if success:
                        v.measure_static_desktop(read, 100, Path(tmp))
                    else:
                        with self.assertRaisesRegex(RuntimeError, 'issued graphics work'):
                            v.measure_static_desktop(read, 100, Path(tmp))
                measured = json.loads((Path(tmp)/'static-desktop.json').read_text())
                self.assertEqual(measured, dict(elapsed_ns=60000000000,
                    gpu_submits=final[0]-8, page_flips=final[1]-3))

class EthernetDiscovery(unittest.TestCase):
    def test_controller_of_nested_hub(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            controller = root / 'pci0000:00' / '0000:00:14.0'
            endpoint = controller / 'usb4' / '4-2' / '4-2.2' / '4-2.2.1'
            endpoint.mkdir(parents=True)
            (root / endpoint.name).symlink_to(endpoint)
            (endpoint.parent / 'bDeviceClass').write_text('09')
            (controller / 'class').write_text('0x0c0330')
            self.assertEqual(v.ethernet_controller(endpoint.name, root), controller)
            (controller / 'class').write_text('0x028000')
            with self.assertRaises(ValueError):
                v.ethernet_controller(endpoint.name, root)

    def test_guest_branch_requires_every_hub_on_one_root_port(self):
        serial = ('AluminOS: USB device root-port=4 route=0x0 id=1111:1111\n'
                  'AluminOS: USB device root-port=4 route=0x3 id=2222:2222\n'
                  'AluminOS: USB device root-port=4 route=0x23 id=3333:3333\n')
        branch = [(0, '1111:1111'), (3, '2222:2222'), (0x23, '3333:3333')]
        v.verify_guest_hub_branch(branch, serial)
        with self.assertRaises(RuntimeError):
            v.verify_guest_hub_branch(branch, serial.replace('4 route=0x3', '9 route=0x3'))

    def test_port_selection(self):
        with tempfile.TemporaryDirectory() as tmp:
            devices = Path(tmp)
            def add(port, name):
                iface = devices / port / (port + ':1.0') / 'net' / name
                iface.mkdir(parents=True)
                (iface / 'type').write_text('1')
                return iface
            (add('1-2', 'wlan0') / 'wireless').mkdir()
            with self.assertRaises(ValueError):
                v.ethernet_port('auto', devices)
            add('3-1.2', 'eth0')
            self.assertEqual(v.ethernet_port('auto', devices), '3-1.2')
            add('3-2', 'eth1')
            with self.assertRaises(ValueError):
                v.ethernet_port('auto', devices)
            self.assertEqual(v.ethernet_port('3-2', devices), '3-2')

class RuntimeKind(unittest.TestCase):
    def test_compositor_backend_from_guest(self):
        for backend in ('anv', 'nvk'):
            line=f'AluminOS: browser-native gpu-compositor backend={backend} owner=dedicated native-locks=none'
            self.assertEqual(v.browser_gpu_marker([line]).group(1),backend)

    def test_runtime_reports_preserve_device_and_application_identity(self):
        for mode,expected in [('intel','intel-offscreen-runtime'),('game','vkquake-timedemo'),
                              ('mesa','nvidia-mesa-runtime'),('browser','nvidia-browser-startup'),
                              ('retained','nvidia-retained-display'),('compute','nvidia-native-dma'),
                              (True,'nvidia-native-dma'),(False,'vfio-assignment-only')]:
            self.assertEqual(v.native_probe_kind(mode),expected)

class DeviceShutdown(unittest.TestCase):
    def test_nvme_uses_normal_shutdown_once_and_profile_owns_its_shutdown(self):
        v.sys.path.insert(0,str(Path(v.__file__).resolve().parents[1]/'tests/desktop-ux'))
        for usb,nvme,profile,already in [(False,True,False,False),(True,True,False,False),
                                       (False,False,False,False),(False,True,True,False),
                                       (False,True,False,True)]:
            with self.subTest(usb=usb,nvme=nvme,profile=profile,already=already), \
                 patch('usb_input.enabled',return_value=usb),patch('nvme_fixture.enabled',return_value=nvme), \
                 patch('usb_input.verify_pen') as pen,patch('usb_input.controllers_stopped',return_value=True), \
                 patch('usb_input.verify_service'),patch('browser_profile.shutdown') as shutdown:
                read=Mock(return_value='system-shutdown completed' if already else '')
                qmp=Mock();trace=Mock();directory=Path('/fixture')
                v.finish_device_diagnostics(qmp,trace,read,123,directory,profile)
                if (usb or nvme) and not profile and not already:
                    shutdown.assert_called_once_with(qmp,trace,directory,123)
                else:shutdown.assert_not_called()
                self.assertEqual(pen.call_count,int(usb and not profile and not already))


    def test_managed_desktop_returns_after_orderly_shutdown(self):
        with patch('browser_profile.shutdown') as shutdown:
            directory=Path('/fixture'); qmp=Mock(); trace=Mock()
            v.finish_device_diagnostics(qmp,trace,lambda:'',123,directory,False,managed=True)
            shutdown.assert_called_once_with(qmp,trace,directory,123)

    def test_intel_browser_retires_gpu_before_host_stop(self):
        with patch('intel_gpu_fixture.enabled',return_value=True),patch('browser_profile.shutdown') as shutdown:
            qmp,trace,directory=Mock(),Mock(),Path('/fixture')
            v.finish_device_diagnostics(qmp,trace,lambda:'',123,directory,False)
            shutdown.assert_called_once_with(qmp,trace,directory,123)


class BrowserCycles(unittest.TestCase):
    def test_usb_workflow_collects_during_every_wait_and_flushes_on_failure(self):
        import usb_input
        from contextlib import ExitStack
        for fail in (False,True):
            with tempfile.TemporaryDirectory() as tmp,ExitStack() as stack:
                directory=Path(tmp);(directory/'https').mkdir();(directory/'https/https-nonce').write_text('nonce\n')
                trace=Mock();calls=[]
                def read():
                    self.assertEqual(trace.collect.call_count,len(calls)+1)
                    calls.append('read');return 'serial'
                def work(*args):
                    progress=next(arg for arg in args if callable(arg))
                    for _ in range(10):self.assertEqual(progress(),'serial')
                for name in ('exercise_storage','hotplug','network_reconnect','verify_leds','type_text','exercise_composite','exercise_audio'):
                    stack.enter_context(patch.object(usb_input,name,side_effect=work))
                if fail:stack.enter_context(patch.object(usb_input,'exercise_audio',side_effect=RuntimeError('audio failure')))
                if fail:
                    with self.assertRaisesRegex(RuntimeError,'audio failure'):v.exercise_usb_with_trace(None,trace,read,100,directory)
                else:v.exercise_usb_with_trace(None,trace,read,100,directory)
                self.assertEqual(len(calls),60 if fail else 70)
                self.assertTrue(all(call.kwargs=={'defer':True} for call in trace.collect.call_args_list))
                trace.flush.assert_called_once_with()

    def test_trace_serial_reports_guest_assertion_before_observation_timeout(self):
        self.assertEqual(v.checked_native_serial('boot\nready\n'),'boot\nready\n')
        for failure in ('VERIFICATION FAILED: error == 0', 'UNEXPECTED ERROR: failed',
                        'AluminOS: TEST FAIL', 'AluminOS: MESA GPU initialization failed: device'):
            with self.assertRaisesRegex(RuntimeError,'guest failure:') as caught:
                v.checked_native_serial('boot\n'+failure+'\n')
            self.assertIn(failure,str(caught.exception))

    def test_qmp_call_timing_covers_reply_and_failure(self):
        for failure in (False,True):
            qmp=v.QMP.__new__(v.QMP);qmp.log=io.StringIO()
            qmp.exchange=Mock(side_effect=RuntimeError('failed') if failure else None,return_value={'ok':1})
            with patch.object(v.time,'monotonic_ns',side_effect=[100,400]):
                if failure:
                    with self.assertRaisesRegex(RuntimeError,'failed'):qmp.call('screendump',{'filename':'capture.ppm'})
                else:self.assertEqual(qmp.call('screendump',{'filename':'capture.ppm'}),{'ok':1})
            qmp.exchange.assert_called_once_with('screendump',{'filename':'capture.ppm'})
            self.assertEqual(json.loads(qmp.log.getvalue()),{'host_call':{
                'command':'screendump','begin_ns':100,'end_ns':400,'success':not failure}})

    def test_cycle_publishes_usb_owner_join_only_after_validation(self):
        import usb_input
        good='USB owners registered count=1\nHTTP worker job published home=1\nUSB service started home=0\nusb-shutdown completed\nUSB service joined=1 result=PASS'
        for serial in (good,good.replace('PASS','FAIL')):
            with tempfile.TemporaryDirectory() as temporary:
                directory=Path(temporary)
                (directory/'serial.log').write_text(serial)
                (directory/'gpu-startup-scanout.json').write_text('{}')
                for name in ('usb-hotplug','usb-typing','usb-leds'):
                    (directory/(name+'.json')).write_text('{"verified":true}')
                volume=Mock(read_diagnostic=False,profile=False,image_identity={'source_digest':'current'})
                with patch.object(v,'vm',return_value=None),patch.object(v,'preflight'),patch.object(v,'require_reserved'),patch.object(v,'dma_environment'),patch.object(v,'validate_browser_gpu_stop',return_value=True),patch.object(usb_input,'enabled',return_value=True),patch.object(usb_input,'verify_storage',return_value=None),patch.object(usb_input,'pointer_model',return_value='usb-mouse'):
                    if serial==good:v.run_cycle(directory,90,native_probe='browser',root_volume=volume)
                    else:
                        with self.assertRaises(RuntimeError):v.run_cycle(directory,90,native_probe='browser',root_volume=volume)
                outcome=json.loads((directory/'outcome.json').read_text())
                if serial==good:self.assertTrue(outcome['usb_service']['verified'])
                else:
                    self.assertNotIn('usb_service',outcome)
                    self.assertFalse(outcome['success'])

    def test_qmp_records_deletion_before_return_and_clears_reused_id(self):
        qmp=v.QMP.__new__(v.QMP);qmp.log=io.StringIO()
        qmp.file=io.BytesIO();qmp.deleted_devices={'usb-disk'}
        qmp.read=Mock(side_effect=[{'return':{}},
            {'event':'DEVICE_DELETED','data':{'device':'unrelated'}},
            {'event':'DEVICE_DELETED','data':{'device':'usb-disk'}}, {'return':{}}])
        qmp.call('device_del',{'id':'usb-disk'})
        self.assertNotIn('usb-disk',qmp.deleted_devices)
        qmp.call('query-status')
        self.assertIn('usb-disk',qmp.deleted_devices)


    def test_serial_chronology_records_only_first_milestones_and_preserves_text(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory=Path(temporary)
            chronology=v.SerialChronology(directory)
            chronology.mark('qmp-cont-requested')
            prefix='firmware noise\nAluminOS: BOOT-STATE v1 arch=x86_64\n'
            (directory/'serial.log').write_text(prefix)
            self.assertEqual(chronology.read(),prefix)
            chronology.read()
            tail='AluminOS: OWNED-MEMORY roots=1\nAluminOS: boot-startup stage=network-ready ns=1\nAluminOS: boot-startup stage=graphics-probed ns=2\nCreating pipelines\ntimedemo-timing-end\nAluminOS: native-application shutdown=verified\n'
            (directory/'serial.log').write_text(prefix+tail)
            self.assertEqual(chronology.read(),prefix+tail)
            chronology.read();chronology.mark('qmp-cont-requested')
            records=[json.loads(line) for line in (directory/'serial-events.jsonl').read_text().splitlines()]
            self.assertEqual([row['event'] for row in records],
                             ['qmp-cont-requested','kernel-entry','kernel-takeover','boot-network-ready','boot-graphics-probed',
                              'game-pipelines','timedemo-complete','application-shutdown'])
            self.assertEqual([row['elapsed_ns'] for row in records],
                             sorted(row['elapsed_ns'] for row in records))
            self.assertTrue(all(row['unix_ns']>0 and 'serial' not in row for row in records))

    def test_chronology_records_guest_engine_revision(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            chronology = v.SerialChronology(directory)
            revision = '1234567890' * 4
            line = f'AluminOS: current-browser engine={revision} network=kernel presentation=gpu web-owner=dedicated'
            chronology.observe(line[:-4])
            chronology.observe(line)
            chronology.observe(line)
            record = json.loads((directory/'serial-events.jsonl').read_text())
            self.assertEqual((record['event'], record['revision'], record['presentation']),
                             ('browser-engine', revision, 'gpu'))

    def test_timedemo_quits_without_interactive_work(self):
        qmp=Mock();read=Mock();hold=Mock()
        with patch('input_check.exercise') as exercise,patch('input_check.send_command') as command:
            v.finish_game(qmp,read,Path('/unused'),False,hold)
            exercise.assert_not_called();hold.assert_not_called();read.assert_not_called()
            command.assert_called_once_with(qmp,'quit')

    def test_failed_interactive_check_still_requests_shutdown(self):
        qmp=Mock();hold=Mock()
        with patch('input_check.exercise',side_effect=RuntimeError('input failed')),patch('input_check.send_command') as command:
            with self.assertRaisesRegex(RuntimeError,'input failed'):
                v.finish_game(qmp,Mock(),Path('/unused'),True,hold)
            hold.assert_not_called();command.assert_called_once_with(qmp,'quit')

    def test_successful_game_publishes_without_full_gpu_coverage_claim(self):
        volume=Mock()
        outcomes=[dict(success=True,gpu_rendering_verified=False,gpu_presentation_verified=False)]
        self.assertFalse(v.gpu_cycles_verified(outcomes,expected=1))
        v.publish_verified_root(volume,outcomes,1)
        volume.commit.assert_called_once_with()

    def test_failed_or_missing_cycle_never_publishes(self):
        for outcomes in ([],[dict(success=False)],[dict(success=True),dict(success=False)]):
            volume=Mock()
            with self.assertRaisesRegex(RuntimeError,'validators incomplete'):
                v.publish_verified_root(volume,outcomes,1)
            volume.commit.assert_not_called()

    def test_explicit_diagnostic_does_not_change_default_reset_gate(self):
        self.assertEqual(v.gpu_cycle_count(True,False,None),2)
        self.assertEqual(v.gpu_cycle_count(False,False,None,mesa=True),2)
        self.assertEqual(v.gpu_cycle_count(False,False,1,mesa=True),1)
        self.assertEqual(v.gpu_cycle_count(False,False,2,mesa=True),2)
        for value in (0,3,True,"1"):
            with self.assertRaises(ValueError):v.gpu_cycle_count(False,False,value,mesa=True)
        self.assertEqual(v.gpu_cycle_count(True,False,1),1)
        self.assertEqual(v.gpu_cycle_count(True,False,2),2)
        self.assertEqual(v.gpu_cycle_count(True,True,None),1)
        self.assertEqual(v.gpu_cycle_count(True,True,1),1)
        for args in [(False,False,1),(True,True,2),(True,False,0),(True,False,3),(True,False,True)]:
            with self.subTest(args=args),self.assertRaises(ValueError):v.gpu_cycle_count(*args)


class BlockTraceArguments(unittest.TestCase):
    def test_only_native_game_timing_selects_block_tracing(self):
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as temp:
            directory=Path(temp)
            for volume in [None, SimpleNamespace(game=False,gpu_timing=False),
                           SimpleNamespace(game=False,gpu_timing=True),
                           SimpleNamespace(game=True,gpu_timing=False)]:
                with self.subTest(volume=volume):
                    self.assertEqual(v.qemu_block_trace_arguments(directory,volume),[])
                    self.assertEqual(list(directory.iterdir()),[])

    def test_diagnostic_writes_exact_events_and_invocation_paths(self):
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as temp:
            directory=Path(temp)/'cycle-1';directory.mkdir()
            args=v.qemu_block_trace_arguments(directory,SimpleNamespace(game=True,gpu_timing=True))
            self.assertEqual(args,['-msg','timestamp=on','-trace',f'events={directory}/qemu-block-events,file={directory}/qemu-block.trace'])
            self.assertEqual((directory/'qemu-block-events').read_text().splitlines(),
                ['virtio_blk_handle_read','virtio_blk_rw_complete','virtio_blk_req_complete'])
            self.assertEqual(list(directory.iterdir()),[directory/'qemu-block-events'])


class AssignmentTests(unittest.TestCase):
    def test_physical_gpu_selection_never_assigns_intel_and_nvidia_together(self):
        import os
        import intel_gpu_fixture
        for selection in ('0','1'):
            with patch.dict(os.environ,ALUMINOS_INTEL_GPU=selection),patch.object(intel_gpu_fixture,'_active',Path('/owned')):
                args=v.base_arguments(Path('/run/test'),Path('/run/test/qmp'))
                devices=[args[i+1] for i,a in enumerate(args[:-1]) if a=='-device']
                physical=[d for d in devices if d.startswith('vfio-pci,')]
                if selection=='1':
                    self.assertEqual(physical,intel_gpu_fixture.arguments()[1:])
                    self.assertFalse(any('gpuport' in d for d in devices))
                else:
                    self.assertEqual(len(physical),2)
                    self.assertIn('host='+v.GPU+',',physical[0]);self.assertIn('host='+v.AUDIO+',',physical[1])
                    self.assertFalse(any('host=0000:00:02.0,' in d for d in physical))

    def test_basic_browser_exits_only_after_motion_input_and_optional_shutdown(self):
        import sys
        sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tests/desktop-ux'))
        with patch('scanout_drag.inspect') as motion, patch.object(v,'validate_browser_input') as inputs, patch.object(v,'validate_browser_gpu_stop') as shutdown:
            self.assertTrue(v.basic_browser_complete('boot\ninput',[],{},5))
            for validator,error in [(motion,ValueError('not returned')), (inputs,RuntimeError('missing release')), (shutdown,RuntimeError('not retired'))]:
                validator.side_effect=error
                self.assertFalse(v.basic_browser_complete('boot\ninput',[],{},5))
                validator.side_effect=None
    def test_native_status_only_tolerates_qmp_disconnect_after_process_exit(self):
        proc, qmp = Mock(), Mock()
        qmp.call.return_value = {'running': True}
        self.assertEqual(v.native_vm_status(proc, qmp), {'running': True})
        proc.wait.assert_not_called()
        for error in [ConnectionResetError('closed'), EOFError('QMP closed')]:
            qmp.call.side_effect = error
            proc.wait.side_effect = None
            proc.wait.return_value = 33
            self.assertIsNone(v.native_vm_status(proc, qmp))
            proc.wait.assert_called_with(timeout=1)
            proc.wait.side_effect = subprocess.TimeoutExpired('qemu', 1)
            with self.assertRaises(type(error)): v.native_vm_status(proc, qmp)
        qmp.call.side_effect = RuntimeError('invalid QMP response')
        proc.reset_mock()
        with self.assertRaises(RuntimeError): v.native_vm_status(proc, qmp)
        proc.wait.assert_not_called()

    def test_display_cadence_distinguishes_independent_refresh_rates(self):
        lines=['AluminOS: NVIDIA output id=0x400 signal=DisplayPort resource=2:0',
               'AluminOS: NVIDIA raster id=0x200 head=0 refresh-millihz=60000 end',
               'AluminOS: NVIDIA raster id=0x400 head=1 refresh-millihz=119998 end']
        hdmi='AluminOS: NVIDIA cadence id=0x200 host-ns=800000016 periods-ns='+json.dumps([16666667]*48)
        dp='AluminOS: NVIDIA cadence id=0x400 host-ns=400006608 periods-ns='+json.dumps([8333471]*48)
        self.assertEqual(set(v.validate_display_cadence(lines+[hdmi,dp])),{512,1024})
        for records in [[hdmi],[dp],[hdmi,dp,dp],[hdmi,dp.replace('8333471','16666667')],
                        [hdmi,dp.replace('400006608','0')],[hdmi,dp.replace('8333471','true')]]:
            with self.assertRaises(RuntimeError):v.validate_display_cadence(lines+records)

    def test_current_presentation_requires_unique_gpu_owner_lifecycle(self):
        prefix = ('current-presentation: webcontent-ipc=verified compositor=verified '
                  'native-surfaces=retained pixels=verified buffer-release=owner-only shutdown=joined backing=')
        good = prefix+'gpu'
        self.assertTrue(v.validate_current_presentation(good))
        for bad in ('', good.replace(prefix+'gpu', ''), good+'\n'+prefix+'gpu',
                    good.replace('backing=gpu', 'backing=cpu'), good.replace('pixels=verified', 'pixels=skipped')):
            with self.assertRaises(RuntimeError): v.validate_current_presentation(bad)

    def test_failure_snapshot_captures_secondary_cpu_stacks(self):
        qmp=Mock()
        qmp.call.side_effect=['RSP=00004000 RBP=00005000','secondary stack','secondary frame']
        state={'query-cpus-fast':[{'cpu-index':0},{'cpu-index':2}]}
        v.capture_failure_stacks(qmp,state)
        self.assertEqual(state['secondary-cpus']['2']['stack-rsp'],'secondary stack')
        self.assertEqual(qmp.call.call_args_list[0].args,
            ('human-monitor-command',{'command-line':'info registers','cpu-index':2}))
        self.assertTrue(all(call.args[1]['cpu-index']==2 for call in qmp.call.call_args_list))

    def test_failure_stacks_use_numeric_register_addresses(self):
        qmp = Mock()
        qmp.call.return_value = 'saved stack words'
        state = {'human-monitor-command': 'RSP=00000400000f6730 RBP=000000000000002d'}
        v.capture_failure_stacks(qmp, state)
        self.assertEqual(state['stack-rsp'], 'saved stack words')
        self.assertEqual(qmp.call.call_args_list[0].args,
            ('human-monitor-command', {'command-line': 'x /192gx 0x00000400000f6730', 'cpu-index': 0}))
        qmp.reset_mock()
        v.capture_failure_stacks(qmp, {'human-monitor-command': {'error': 'unavailable'}})
        qmp.call.assert_not_called()
        qmp.call.side_effect = RuntimeError('unmapped address')
        v.capture_failure_stacks(qmp, state)
        self.assertEqual(state['stack-rbp'], {'error': 'unmapped address'})

    @staticmethod
    def video_snapshot_markers():
        sample='AluminOS: SKIA video decode=ffmpeg-snapshot sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
        lifetime='AluminOS: SKIA video snapshots=8 bounded=1 decoder-close=survived reuse=1 cross-thread-release=1 cpu-upload=0 copy-submit-wait=0'
        decoder_sample=sample.replace('decode=ffmpeg-snapshot ', 'decode=ladybird-decoder ')
        decoder='AluminOS: VIDEO decoder=Ladybird-native owner=dispatched frames=9 seek=8 backpressure=verified wake=verified close=retained pool=released'
        return '\n'.join([sample]*8+[lifetime]+[decoder_sample]*8+[decoder])

    def test_video_sampling_requires_pixels_lease_and_finished_skia(self):
        marker='AluminOS: SKIA video decode=nvdec sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
        hardware=marker
        marker += '\n'+marker.replace('decode=nvdec ', 'decode=ffmpeg-nvdec ')
        marker += '\n'+self.video_snapshot_markers()
        finished='AluminOS: SKIA backend=ganesh-vulkan'
        self.assertTrue(v.validate_skia_video_result(marker+'\n'+finished))
        for bad in (hardware+'\n'+finished,marker.splitlines()[1]+'\n'+finished,finished,marker,marker+'\n'+marker+'\n'+finished,
                    finished+'\n'+marker,marker.replace('upload=0','upload=1')+'\n'+finished,
                    marker.replace('lease=released','lease=pending')+'\n'+finished,
                    marker.replace('reuse=1','reuse=0')+'\n'+finished,
                    marker.replace('cross-thread-release=1','cross-thread-release=0')+'\n'+finished,
                    marker.replace('decode=ffmpeg-snapshot','decode=omitted',1)+'\n'+finished,
                    marker.replace('backpressure=verified','backpressure=missing')+'\n'+finished,
                    marker.replace('decode=ladybird-decoder','decode=missing',1)+'\n'+finished):
            with self.assertRaises(RuntimeError): v.validate_skia_video_result(bad)

    def test_skia_requires_unique_render_and_reclamation_receipt(self):
        good='AluminOS: SKIA backend=ganesh-vulkan pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize'
        self.assertTrue(v.validate_skia_result(good))
        current = good.replace('ganesh-vulkan ', 'ganesh-vulkan version=148 ', 1)
        self.assertTrue(v.validate_skia_result(current))
        for bad in [current+'\n'+good, current.replace('uploads=0','uploads=1'),
                    current.replace('version=148','version=unknown')]:
            with self.assertRaises(RuntimeError):v.validate_skia_result(bad)
        for bad in ['',good+'\n'+good,good.replace('verified=1','verified=0'),good.replace('allocator-live=0','allocator-live=1'),good.replace('uploads=0','uploads=1'),good.replace('releases=2','releases=0'),good.replace('frames=3','frames=1'),good.replace('readback=final-scanout','readback=diagnostic')]:
            with self.assertRaises(RuntimeError):v.validate_skia_result(bad)

    def test_native_backing_requires_pixels_and_retained_resize(self):
        marker='AluminOS: SKIA backend=ganesh-vulkan version=148 pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize native-backing=retained'
        backing='current-backing: gpu-surfaces=2 shared-cpu-images=0 blocked-reuse=verified resize-retention=verified pixels=verified'
        self.assertTrue(v.validate_skia_result(marker+'\n'+backing))
        leased = marker + ' native-presentation=leased'
        receipt = 'current-gpu-presentation: cpu-copy=none lease-retirement=verified blocked-reuse=verified resize-retention=verified rejection=verified unbind-rebind=verified shutdown=verified'
        imported = 'current-gpu-import: native-presentation=leased consumer=scene final-scanout=verified release=after-consumer'
        self.assertTrue(v.validate_skia_result(leased+'\n'+backing+'\n'+receipt+'\n'+imported))
        for invalid in ['', imported+'\n'+imported, imported.replace('final-scanout=verified', 'final-scanout=failed')]:
            with self.assertRaises(RuntimeError):v.validate_skia_result(leased+'\n'+backing+'\n'+receipt+'\n'+invalid)
        for invalid in ['', receipt+'\n'+receipt, receipt.replace('rejection=verified', 'rejection=failed')]:
            with self.assertRaises(RuntimeError):v.validate_skia_result(leased+'\n'+backing+'\n'+invalid+'\n'+imported)
        for bad in [marker, marker+'\n'+backing+'\n'+backing,
                    marker+'\n'+backing.replace('shared-cpu-images=0','shared-cpu-images=2'),
                    marker+'\n'+backing.replace('resize-retention=verified','resize-retention=failed')]:
            with self.assertRaises(RuntimeError):v.validate_skia_result(bad)

    def test_native_terminal_assertion_does_not_wait_for_timeout(self):
        self.assertEqual(v.native_guest_failure('boot\nVERIFICATION FAILED: wrapper at Function.h:145\r\n'),
                         'VERIFICATION FAILED: wrapper at Function.h:145')
        fatal='../prepared-current/skia/src/gpu/vk/VulkanUtilsPriv.cpp:331: fatal error: "Vulkan 1.1 is required"'
        self.assertEqual(v.native_guest_failure('boot\n'+fatal+'\r\n'),fatal)
        panic='AluminOS: kernel panic at kernel.rs:42: rejected device access'
        self.assertEqual(v.native_guest_failure(panic+'\n'),panic)
        for prefix in ('', 'AluminOS: '):
            smp = prefix + 'native-smp error="idle dispatcher admission"'
            self.assertEqual(v.native_guest_failure('boot\n'+smp+'\r\n'), smp)
        early = 'panicked at kernel/src/example.rs:12:3:'
        self.assertEqual(v.native_guest_failure(early+'\nAluminOS: TEST PASS\n'),early)
        self.assertEqual(v.native_guest_failure('AluminOS: TEST FAIL\n'), 'AluminOS: TEST FAIL')
        failure='AluminOS: MESA GPU initialization failed: -4'
        self.assertEqual(v.native_guest_failure('boot\n'+failure+'\n'),failure)
        self.assertEqual(v.native_guest_failure('boot\nUNEXPECTED ERROR: Invalid argument (EINVAL) at component.cpp:50\n'),
                         'UNEXPECTED ERROR: Invalid argument (EINVAL) at component.cpp:50')
        self.assertIsNone(v.native_guest_failure('AluminOS: COMPONENT cycle=1 caught=1\nAluminOS: TEST PASS\n'))

    def test_controlled_motion_preserves_slow_and_incomplete_results(self):
        serial = motion_fixture(); result = v.summarize_mesa_motion(serial)
        self.assertAlmostEqual(result['observed_presentations_per_second'],60,places=4)
        self.assertEqual(result['intervals_over_16_9_ms'],0)
        self.assertEqual(v.summarize_mesa_motion(serial.replace('free=4096','free=0'))['process_pool_growth_bytes'],8192)
        existing = serial.replace(' memory=0',' memory=1').replace(' baseline-memory=0',' baseline-memory=1')
        self.assertEqual(v.summarize_mesa_motion(existing)['frames'],1200)
        self.assertEqual(len(result['round_rates']),4)
        self.assertTrue(all(abs(rate-60)<0.0001 for rate in result['round_rates']))
        slow = serial
        for field in ('start','captured','submitted','retired'):
            slow = v.re.sub(field+r'=(\d+)',lambda m:field+'='+str(int(m[1])*2),slow)
        self.assertAlmostEqual(v.summarize_mesa_motion(slow)['observed_presentations_per_second'],30,places=4)
        for bad in ['\n'.join(serial.splitlines()[1:]),serial+'\n'+serial.splitlines()[0],serial.replace('frame=1 ','frame=0 '),serial.replace('polls=10','polls=0'),serial.replace(' memory=0',' memory=1'),serial.replace(' payload-bytes=0',' payload-bytes=4096'),serial.replace('round=3 free=4096','round=3 free=0'),serial.replace('round=3 free=4096 baseline-free=8192 context-bytes=8192','round=3 free=0 baseline-free=8192 context-bytes=12288'),serial.replace('upload-bytes=0','upload-bytes=4'),serial.replace('submitted=1000100000','submitted=999999999')]:
            with self.subTest(bad=bad[:100]),self.assertRaises(RuntimeError):v.summarize_mesa_motion(bad)

    def test_explicit_drag_duration_rejects_invalid_or_unrelated_runs(self):
        for args in [ ['--drag-seconds','0','--browser'], ['--drag-seconds','16','--seconds','15','--browser'],
                     ['--observation-video','missing.mp4'], ['--browser','--browser-observe','motion','--observation-video','missing.mp4'], ['--browser','--browser-observe','audio','--observation-video','missing.mp4'],
                     ['--video-stability','missing.json'], ['--browser','--browser-video','--video-stability','missing.json','--cycles','2','--seconds','260'], ['--browser','--browser-video','--video-stability','missing.json','--cycles','1','--seconds','90'], ['--browser-video'], ['--browser-video','--browser','--browser-scroll'], ['--browser-video','--browser','--browser-observe'], ['--browser-scroll'], ['--browser-scroll','--browser','--browser-animation'], ['--browser-scroll','--browser','--browser-observe'], ['--browser-scroll','--browser','--browser-windows','--seconds','180'], ['--require-skia'], ['--browser-animation'], ['--browser-observe'], ['--browser-windows'], ['--browser-windows','--browser','--seconds','90'], ['--drag-seconds','10'], ['--drag-seconds','-1','--browser'] ]:
            with patch('sys.argv',['vfio-gpu.py']+args),patch.object(v,'preflight') as preflight:
                with self.assertRaises(SystemExit) as error:v.main()
                self.assertEqual(error.exception.code,2);preflight.assert_not_called()

    def test_terminal_result_must_match_requested_diagnostic(self):
        for requested, returned, accepted in (
            (None, {'diagnostic':'nvidia-inventory'}, False),
            ('nvidia-inventory', None, False),
            ('nvidia-inventory', {'diagnostic':'nvidia-retained'}, False),
            ('nvidia-retained', {'diagnostic':'nvidia-retained','guest_exit_status':33}, True),
        ):
            with self.subTest(requested=requested,returned=returned), tempfile.TemporaryDirectory() as tmp:
                directory=Path(tmp)
                with patch.object(v,'diagnostic_request',return_value=requested),patch.object(v,'vm',return_value=returned),patch.object(v,'preflight'),patch.object(v,'require_reserved'),patch.object(v,'dma_environment'):
                    if accepted:
                        v.run_cycle(directory,90,native_probe='browser')
                    else:
                        with self.assertRaises(RuntimeError):
                            v.run_cycle(directory,90,native_probe='browser')
                outcome=json.loads((directory/'outcome.json').read_text())
                self.assertEqual(outcome['success'],accepted)
                if accepted:
                    self.assertFalse(outcome['ext4_volume_verified'])

    def test_damaged_root_volume_fails_cycle_outcome(self):
        with tempfile.TemporaryDirectory() as temporary:
            out=Path(temporary)
            volume=Mock(profile=False,image_identity={'source_digest':'current'})
            volume.verify.side_effect=RuntimeError('damaged volume')
            with patch.object(v,'vm',return_value=None),patch.object(v,'preflight'),patch.object(v,'require_reserved'),patch.object(v,'dma_environment'):
                with self.assertRaisesRegex(RuntimeError,'damaged volume'):
                    v.run_cycle(out,90,None,'browser',None,1,root_volume=volume)
            self.assertFalse(json.loads((out/'outcome.json').read_text())['success'])

    def test_skia_gate_controls_cycle_outcome(self):
        parent=Path(__file__).resolve().parents[1]/'target/vfio-host-tests';parent.mkdir(parents=True,exist_ok=True)
        marker='AluminOS: SKIA backend=ganesh-vulkan pixels=36864 verified=1 allocator-live=0 readback=final-scanout imports=1 frames=3 uploads=0 releases=2 scene=retained producer=painting-surface pool=bounded-reuse-resize'
        video='AluminOS: SKIA video decode=nvdec sample=nv12-same-device pixels=16384 verified=1 upload=0 lease=released'
        video += '\n'+video.replace('decode=nvdec ', 'decode=ffmpeg-nvdec ')
        video += '\n'+self.video_snapshot_markers()
        for text,accepted in [('',False),(marker,False),(video+'\n'+marker,True)]:
            out=Path(tempfile.mkdtemp(dir=parent));(out/'serial.log').write_text(text)
            with patch.object(v,'vm',return_value=None),patch.object(v,'preflight'),patch.object(v,'require_reserved'),patch.object(v,'dma_environment'):
                if accepted:v.run_cycle(out,180,native_probe='mesa',require_skia=True)
                else:
                    with self.assertRaises(RuntimeError):v.run_cycle(out,180,native_probe='mesa',require_skia=True)
            result=json.loads((out/'outcome.json').read_text())
            self.assertEqual(result['success'],accepted)
            self.assertEqual(result.get('gpu_video_sampling_verified',False),accepted)

    def test_observation_motion_repeats_and_returns_to_origin(self):
        import sys
        sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tests/desktop-ux'))
        layout={'focused':1,'windows':{1:(32,72,1856,1152)},'output':(1920,1280)}
        motion=v.observation_motion(layout)
        with patch.object(v.time,'monotonic_ns',side_effect=[0,500_000_000,8_000_000_000,8_100_000_000]):
            begin=motion();moved=motion();end=motion();again=motion()
        self.assertNotEqual(begin[0],moved[0])
        self.assertEqual(begin[:2],end[:2])
        self.assertFalse(end[-1]['data']['down'])
        self.assertEqual(begin,again)

    def test_observation_moves_on_both_monitors_using_layout_coordinates(self):
        import sys
        sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tests/desktop-ux'))
        from scanout_drag import point_events
        layout={'focused':1,'windows':{1:(32,72,1856,1152)},'output':(4480,1600)}
        motion=v.observation_motion(layout,[(0,0,1920,1280),(1920,0,2560,1600)])
        with patch.object(v.time,'monotonic_ns',side_effect=[0,1_000_000_000,10_000_000_000,11_000_000_000,20_000_000_000]):
            begin=motion();first=motion();second=motion();second_moved=motion();returned=motion()
        self.assertTrue(begin[-1]['data']['down'])
        self.assertEqual(first,point_events(68,90,(4480,1600)))
        self.assertEqual(second,point_events(1972,90,(4480,1600)))
        self.assertNotEqual(second,second_moved)
        self.assertEqual(returned,begin[:2])

    def test_observation_resizes_to_small_monitor_before_moving(self):
        from types import SimpleNamespace
        layout={'sequence':10,'focused':1,'windows':{1:(32,72,1856,1152)},'output':(3200,1280)}
        trace=SimpleNamespace(layouts=SimpleNamespace(current=layout));calls=[]
        def collect(force=False):
            trace.layouts.current=dict(layout,sequence=11,windows={1:(32,72,1216,624)})
        trace.collect=collect
        qmp=SimpleNamespace(call=lambda command,args:calls.append((command,args)))
        parent=Path(__file__).resolve().parents[1]/'target/vfio-host-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as temp,patch.object(v.time,'sleep'):
            motion=v.prepare_observation_motion(qmp,trace,[(0,0,1920,1280),(1920,0,1280,720)],Path(temp))
            saved=json.loads((Path(temp)/'observation-resize.json').read_text())
            self.assertEqual(saved['target'],[32,72,1216,624]);self.assertEqual(len(calls),4)
            self.assertFalse(calls[-1][1]['events'][0]['data']['down'])
            with patch.object(v.time,'monotonic_ns',side_effect=[0,10_000_000_000]):
                motion();second=motion()
            from scanout_drag import point_events
            self.assertEqual(second,point_events(1972,86,(3200,1280)))

    def test_observation_requires_explicit_release_and_live_processes(self):
        from types import SimpleNamespace
        parent=Path(__file__).resolve().parents[1]/'target/vfio-host-tests'
        parent.mkdir(parents=True,exist_ok=True)
        def directory():return Path(tempfile.mkdtemp(dir=parent))
        live=SimpleNamespace(pid=123,poll=lambda:None)
        dead=SimpleNamespace(pid=123,poll=lambda:1)
        qmp=SimpleNamespace(call=lambda command:{'running':True})
        out=directory();ticks=[]
        def tick(_):
            self.assertTrue((out/'observation-ready.json').exists())
            self.assertFalse((out/'observation-ended.json').exists())
            ticks.append(1)
            if len(ticks)==3:(out/'observation-release').touch()
        with patch.object(v.time,'sleep',side_effect=tick):
            v.hold_vm_observation(out,live,live,qmp)
        self.assertEqual(len(ticks),3)
        out=directory();calls=[]
        def moving_call(command,args=None):
            calls.append((command,args))
            if command=='input-send-event':(out/'observation-release').touch()
            return {'running':True}
        with patch.object(v.time,'sleep'):
            v.hold_vm_observation(out,live,live,SimpleNamespace(call=moving_call),lambda:[{'type':'abs'}])
        self.assertEqual(calls[0][0],'cont')
        self.assertEqual(calls[-1][1]['events'][0]['data'],{'button':'left','down':False})
        self.assertFalse(json.loads((out/'observation-ended.json').read_text())['physical_visual_verified'])
        out=directory();(out/'observation-release').touch()
        with self.assertRaisesRegex(RuntimeError,'before readiness'):v.hold_vm_observation(out,live,live,qmp)
        for proc,fixture in [(dead,live),(live,dead)]:
            out=directory()
            with self.assertRaisesRegex(RuntimeError,'exited before'):v.hold_vm_observation(out,proc,fixture,qmp)
            self.assertFalse((out/'observation-ready.json').exists())
        out=directory();polls=iter([None,None,1])
        dying=SimpleNamespace(pid=123,poll=lambda:next(polls))
        with patch.object(v.time,'sleep'),self.assertRaisesRegex(RuntimeError,'exited during'):
            v.hold_vm_observation(out,dying,live,qmp)
        self.assertFalse((out/'observation-ended.json').exists())
        out=directory();stopped=SimpleNamespace(call=lambda command:{'running':False})
        with self.assertRaisesRegex(RuntimeError,'not running'):v.hold_vm_observation(out,live,live,stopped)
        self.assertFalse((out/'observation-ready.json').exists())
        out=directory();states=iter([{'running':True},{'running':False}])
        stopping=SimpleNamespace(call=lambda command:next(states) if command=='query-status' else {})
        with self.assertRaisesRegex(RuntimeError,'stopped during'):v.hold_vm_observation(out,live,live,stopping)
        self.assertFalse((out/'observation-ended.json').exists())

    def test_observation_cleanup_preserves_original_failure(self):
        from types import SimpleNamespace
        parent=Path(__file__).resolve().parents[1]/'target/vfio-host-tests'
        parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent));states=iter([True,False])
        def call(command,args=None):
            if command=='query-status':return {'running':next(states)}
            if command=='input-send-event':raise BrokenPipeError('cleanup socket closed')
            return {}
        with self.assertRaisesRegex(RuntimeError,'stopped during'):
            v.hold_vm_observation(out,SimpleNamespace(pid=123,poll=lambda:None),None,
                                  SimpleNamespace(call=call),lambda:[])
        self.assertFalse((out/'observation-ended.json').exists())

    def test_game_observation_keeps_vm_running_and_restores_console(self):
        from types import SimpleNamespace
        parent=Path(__file__).resolve().parents[1]/'target/vfio-host-tests'
        parent.mkdir(parents=True,exist_ok=True)
        out=Path(tempfile.mkdtemp(dir=parent));calls=[]
        def call(command,args=None):
            calls.append((command,args))
            if command=='input-send-event' and args['events'][0]['type']=='rel':
                self.assertTrue((out/'observation-ready.json').exists())
                (out/'observation-release').touch()
            return {'running':True}
        with patch.object(v.time,'sleep'):
            v.hold_game_observation(out,SimpleNamespace(pid=123,poll=lambda:None),SimpleNamespace(call=call))
        self.assertFalse(any(c in ('quit','cont','stop') for c,_ in calls))
        keys=[a['events'][0]['data']['down'] for c,a in calls if c=='input-send-event' and a['events'][0]['type']=='key']
        self.assertEqual(keys,[True,False,True,False])
        self.assertFalse(json.loads((out/'observation-ended.json').read_text())['physical_visual_verified'])

    def test_affinity_uses_stopped_owned_qmp_identities(self):
        from types import SimpleNamespace
        class Qmp:
            def __init__(self,running=False):self.calls=[];self.running=running
            def call(self,name):
                self.calls.append(name)
                return {'running':self.running,'status':'running' if self.running else 'prelaunch'} if name=='query-status' else [{'cpu-index':0,'thread-id':77}]
        qmp=Qmp()
        with patch.object(v,'apply_affinity') as apply:
            v.pin_owned_qemu(SimpleNamespace(pid=55),qmp,'0:1',Path('/tmp/run'))
            apply.reset_mock()
            with self.assertRaises(RuntimeError):v.pin_owned_qemu(SimpleNamespace(pid=55),Qmp(True),'0:1',Path('/tmp/run'))
            with self.assertRaises(ValueError):v.pin_owned_qemu(SimpleNamespace(pid=55),Qmp(),'invalid',Path('/tmp/run'))
            apply.assert_not_called()

    def test_scheduler_admission_requires_paused_owned_child(self):
        from types import SimpleNamespace
        proc=SimpleNamespace(pid=55,args=['/pinned/qemu-system-x86_64'])
        class Qmp:
            def __init__(self,running):self.running=running
            def call(self,name):
                assert name=='query-status'
                return {'running':self.running,'status':'running' if self.running else 'prelaunch'}
        with patch.object(v,'normalize_scheduler') as apply:
            with self.assertRaises(RuntimeError):
                v.normalize_owned_qemu_scheduler(proc,Qmp(True),Path('/tmp/run'))
            apply.assert_not_called()

    def test_benchmark_starts_normal_scheduler_before_qemu_threads(self):
        from types import SimpleNamespace
        args=['/pinned/qemu-system-x86_64','-S','-machine','q35']
        launch=v.qemu_launch_command(args,benchmark=True)
        self.assertEqual(launch,['/usr/bin/chrt','--other','0',*args])
        self.assertEqual(args,['/pinned/qemu-system-x86_64','-S','-machine','q35'])
        self.assertEqual(v.qemu_launch_command(args),args)
        proc=SimpleNamespace(pid=55,args=launch)
        class Qmp:
            def call(self,name):
                assert name=='query-status'
                return {'running':False,'status':'prelaunch'}
        with patch.object(v,'normalize_scheduler') as apply:
            v.normalize_owned_qemu_scheduler(proc,Qmp(),Path('/tmp/run'))
            apply.assert_called_once_with(55,v.os.getpid(),args[0],Path('/tmp/run/host-scheduling.json'))

    def test_shared_native_linux_ram_preallocation_preserves_machine_contract(self):
        base=v.base_arguments(Path('/tmp/run'),Path('/tmp/qmp.sock'))
        for relative in (False,True):
            args=v.browser_arguments(base,relative_pointer=relative)
            self.assertEqual(args.count('-mem-prealloc'),1)
            self.assertEqual(args[args.index('-m')+1],'8192')
            for option in ('-machine','-cpu','-smp'):
                self.assertEqual(args[args.index(option)+1],base[base.index(option)+1])
            for device in (v.GPU,v.AUDIO):
                self.assertEqual([a for a in args if 'host='+device in a],
                                 [a for a in base if 'host='+device in a])
            self.assertNotIn('-mem-path',args)
            self.assertFalse(any('memory-backend' in a for a in args))
        self.assertNotIn('-mem-prealloc',base)

    def test_peer_dma_exception_never_accepts_guest_ram_or_other_devices(self):
        inventory=[{'devices':[{'id':{'vendor':0x10de,'device':0x2531},
            'regions':[{'bar':1,'type':'memory','address':0x38000000000,'size':0x10000000}]}]}]
        message='qemu-system-x86_64: VFIO_MAP_DMA failed: Invalid argument\nqemu-system-x86_64: vfio_dma_map(0x123, 0x38000000000, 0x10000000, 0x456) = -22 (Invalid argument)\n'
        self.assertEqual(v.classify_peer_dma(message,inventory)['peer_bar_dma_unavailable'],[{'address':0x38000000000,'bytes':0x10000000}])
        self.assertEqual(v.classify_peer_dma('',inventory)['peer_bar_dma_unavailable'],[])
        for text,devices in [(message,[]),(message.replace('0x38000000000','0x100000000'),inventory),
                             (message.replace('0x10000000','0x20000000'),inventory),
                             (message.replace('-22','-12'),inventory),(message.splitlines()[0],inventory)]:
            with self.assertRaises(RuntimeError): v.classify_peer_dma(text,devices)

    def test_browser_input_requires_completed_motion_and_both_key_edges(self):
        prefix='AluminOS: browser-native input-dispatch command='
        pointer=prefix+'ViewPointer { window: Some(WindowId(NodeId(3))), kind: 2, x: 1408, y: 852, button: 0, buttons: 0, modifiers: 0 } result=Ok(Completed)'
        pressed=prefix+'ViewKey { window: Some(WindowId(NodeId(3))), key: LeftShift, state: Pressed, modifiers: 1 } result=Ok(Completed)'
        released=pressed.replace('Pressed','Released').replace('modifiers: 1','modifiers: 0')
        good='\n'.join([pointer,pressed,released])
        v.validate_browser_input(good)
        for bad in [good.replace(pointer,''),good.replace(pressed,''),good.replace(released,''),
                    good.replace('Ok(Completed)','Ok(Busy)'), '\n'.join([pointer,released,pressed])]:
            with self.assertRaises(RuntimeError): v.validate_browser_input(bad)
        from scanout_drag import point_events
        for extent,x in [((1920,1080),30),((4480,1600),2040)]:
            layout=dict(output=extent,focused=2,windows={1:(0,0,320,240),2:(x,100,800,600)})
            events=v.browser_input_events(layout)
            self.assertEqual(events[:2],point_events(x+399,399,extent))
        self.assertEqual([e['data']['axis'] for e in events[:2]],['x','y'])
        self.assertTrue(all(0<=e['data']['value']<=32767 for e in events[:2]))
        self.assertEqual([e['data']['down'] for e in events[2:]],[True,False])

    def test_browser_placement_finishes_before_first_input(self):
        for pinning in (None,'0,2,4,6:8'):
            calls=[]
            qmp=Mock()
            qmp.call.side_effect=lambda command,*args:calls.append(command)
            with tempfile.TemporaryDirectory() as temporary, patch.object(v,'pin_owned_qemu',side_effect=lambda *args:calls.append('affinity')):
                directory=Path(temporary)
                v.inject_browser_input(Mock(),qmp,pinning,directory,123,dict(output=(1920,1280),focused=1,windows={1:(10,10,800,600)}))
                self.assertEqual(calls,(['stop','affinity','cont'] if pinning else [])+['input-send-event']*3)
                self.assertEqual(json.loads((directory/'input-injection.json').read_text())['serial_offset'],123)

    def test_browser_requires_shell_pixels_and_subsequent_presentation(self):
        proof='AluminOS: browser-native shell-overlay view=2 source=1234567890abcdef output=1234567890abcdef samples=512 nonuniform=true regions=[(0, 0, 640, 480)]'
        present='AluminOS: browser-native surface-composition damage-rectangles=1 scanout-copy-bytes=2457600'
        prefix='AluminOS: LAUNCH contract=verified\nAluminOS: BROWSER entry-result=0 startup=ready\nAluminOS: browser-native shell-start status=0\n'
        revision = (Path(__file__).resolve().parents[1]/'toolchains/cxx/current/source.lock').read_text().split()[2].rsplit('/', 1)[1]
        engine = f'AluminOS: current-browser engine={revision} network=kernel presentation=cpu web-owner=dedicated\n'
        prefix += engine
        good=prefix+proof+'\n'+present+'\n'
        v.validate_browser_startup(good)
        for bad in [good.replace(engine,''), good.replace(revision,'0'*40), prefix, prefix+present+'\n'+proof, good.replace('nonuniform=true','nonuniform=false'),
                    good.replace('output=1234567890abcdef','output=0000000000000000'),
                    good.replace('view=2','view=1'),good.replace('scanout-copy-bytes=2457600','scanout-copy-bytes=0'),
                    good+'AluminOS: TEST FAIL\n',good+'panic: presentation failed\n',good+prefix]:
            with self.subTest(serial=bad), self.assertRaises(RuntimeError):
                v.validate_browser_startup(bad)

    def test_gpu_cycle_summary_uses_verified_outcomes_not_profile_name(self):
        good=dict(success=True,gpu_rendering_verified=True,gpu_presentation_verified=True)
        offscreen=dict(good,gpu_presentation_verified=False)
        self.assertTrue(v.gpu_cycles_verified([offscreen,offscreen],presentation=False))
        self.assertFalse(v.gpu_cycles_verified([offscreen,dict(offscreen,success=False)],presentation=False))
        self.assertFalse(v.gpu_cycles_verified([offscreen,dict(offscreen,gpu_rendering_verified=False)],presentation=False))
        self.assertFalse(v.gpu_cycles_verified([offscreen],presentation=False))
        self.assertTrue(v.gpu_cycles_verified([good,good]))
        self.assertTrue(v.gpu_cycles_verified([good],expected=1))
        self.assertFalse(v.gpu_cycles_verified([],expected=1))
        self.assertFalse(v.gpu_cycles_verified([good,good],expected=1))
        for rows in [[],[good],[good,dict(good,success=False)],[good,dict(good,gpu_presentation_verified=False)],
                     [dict(success=True),dict(success=True)]]:
            self.assertFalse(v.gpu_cycles_verified(rows))

    def test_gpu_browser_requires_actual_shell_scanout_verification(self):
        prefix='AluminOS: LAUNCH contract=verified\nAluminOS: BROWSER entry-result=0 startup=ready\nAluminOS: browser-native shell-start status=0\n'
        revision = (Path(__file__).resolve().parents[1]/'toolchains/cxx/current/source.lock').read_text().split()[2].rsplit('/', 1)[1]
        engine = f'AluminOS: current-browser engine={revision} network=kernel presentation=gpu web-owner=dedicated\n'
        prefix += engine
        backend='AluminOS: browser-native gpu-compositor backend=nvk owner=dedicated native-locks=none'
        proof='AluminOS: browser-native gpu-native-capture frame=1 virtual=0x1000 width=640 height=480 pitch=2560 bytes=1228800 hash=1234567890abcdef'
        present='AluminOS: browser-native gpu-composition stamp=1234 upload-bytes=0 textures=3 draws=7 cpu-compose=0'
        good=prefix+'\n'.join([backend,proof,present])
        v.validate_browser_startup(good)
        for bad in [good.replace(proof,''),good+'\n'+proof,good.replace('frame=1','frame=0'),
                    good.replace('bytes=1228800','bytes=0'),good.replace('draws=7','draws=0'),
                    good.replace(present,''),prefix+'\n'.join([backend,present,proof]),good+'\n'+backend]:
            with self.subTest(serial=bad),self.assertRaises(RuntimeError):v.validate_browser_startup(bad)

    def test_gpu_browser_stop_requires_complete_ordered_reclamation(self):
        markers=['AluminOS: browser-native gpu-stop-qualification enabled',
                 'AluminOS: browser-native gpu-stop-qualification requested',
                 'AluminOS: browser-native gpu-compositor stopped buffers=8 bytes=4096 pending=0',
                 'AluminOS: browser-native gpu-stop-qualification completed owner=alive']
        good='\n'.join(markers)
        self.assertFalse(v.validate_browser_gpu_stop(''))
        self.assertTrue(v.validate_browser_gpu_stop(good))
        for bad in [*(good.replace(m,'') for m in markers),good+'\n'+markers[2],
                    '\n'.join(reversed(markers)),good.replace('bytes=4096','bytes=0'),
                    good+'\nAluminOS: browser-native gpu-composition stamp=1234 upload-bytes=0 textures=3 draws=7 cpu-compose=0']:
            with self.assertRaises(RuntimeError):v.validate_browser_gpu_stop(bad)

    def test_normal_shutdown_requires_clean_filesystem_and_retired_gpu(self):
        rows=['AluminOS: browser-native system-shutdown requested',
              'AluminOS: browser-native gpu-compositor stopped buffers=4 bytes=4096 pending=0',
              'AluminOS: browser-native ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes=30 flushes=12',
              'AluminOS: browser-native system-shutdown completed']
        self.assertTrue(v.validate_browser_gpu_stop('\n'.join(rows)))
        for bad in [rows[:-1],rows[:2]+rows[3:],rows[::-1],
                    [row.replace('dirty=0','dirty=1') for row in rows],
                    rows+['AluminOS: browser-native gpu-stop-qualification enabled']]:
            with self.subTest(serial=bad),self.assertRaises(RuntimeError):v.validate_browser_gpu_stop('\n'.join(bad))

    def test_skia_release_precedes_native_device_shutdown(self):
        start='AluminOS: SKIA browser-backend started'
        release='AluminOS: SKIA released publications=0 allocator-live=0 context=destroyed'
        markers=['AluminOS: browser-native gpu-stop-qualification enabled',start,
                 'AluminOS: browser-native gpu-stop-qualification requested',release,
                 'AluminOS: browser-native gpu-compositor stopped buffers=8 bytes=4096 pending=0',
                 'AluminOS: browser-native gpu-stop-qualification completed owner=alive']
        good='\n'.join(markers)
        self.assertTrue(v.validate_browser_gpu_stop(good))
        for bad in [good.replace(release,''),good+'\n'+release,good+'\n'+start,
                    good.replace('allocator-live=0','allocator-live=4096'),
                    '\n'.join([markers[0],start,release,markers[2],*markers[4:]]),
                    '\n'.join([*markers[:3],markers[4],release,markers[5]])]:
            with self.subTest(serial=bad),self.assertRaises(RuntimeError):v.validate_browser_gpu_stop(bad)

    def test_verified_root_adoption_preserves_original_and_publication_identity(self):
        from types import SimpleNamespace
        v.sys.path.insert(0,str(Path(v.__file__).resolve().parents[1]/'toolchains/ext4'))
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);original=root/'before.raw';extracted=root/'root-after.raw'
            for path,payload in ((original,b'before'),(extracted,b'after!')):
                with path.open('wb') as stream:
                    stream.write(payload);stream.truncate(134217728)
            volume=v.SystemVolume.__new__(v.SystemVolume)
            volume.fault_sequence=None
            volume.path=original;volume.identity=volume._identity()
            volume.root=Path(v.__file__).resolve().parents[1]
            volume.boot_path=root/'disk';volume.manifest=root/'manifest'
            volume.profile=volume.game=volume.read_diagnostic=False
            volume.desktop_media_origin=None
            volume.files={};volume.digest='digest';volume.verified=False
            volume.arguments=lambda:None
            with patch.object(v,'run',return_value=SimpleNamespace(stdout=b'',stderr=b'')), \
                 patch('browser_volume.verify'),patch('system_root_store.retire_command'):
                volume.verify(root)
            self.assertTrue(volume.verified)
            self.assertEqual(volume.path,extracted)
            with original.open('rb') as stream:self.assertEqual(stream.read(6),b'before')
            with extracted.open('rb') as stream:self.assertEqual(stream.read(6),b'after!')
            volume.store=SimpleNamespace(publish=unittest.mock.Mock())
            volume.commit()
            self.assertEqual(volume.store.publish.call_args.args[0],extracted)
            extracted.unlink();extracted.symlink_to(original)
            with self.assertRaises(RuntimeError):volume.commit()

    def test_browser_volume_reuses_one_owned_disk_and_rejects_substitution(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);esp=root/'esp';esp.mkdir()
            with tarfile.open(esp/'browser-resources.tar','w') as archive:
                item=tarfile.TarInfo('res/a');item.size=1
                archive.addfile(item,io.BytesIO(b'x'))
            import hashlib
            digest = hashlib.sha256((esp/'browser-resources.tar').read_bytes()).hexdigest()
            (root/'build.json').write_text(json.dumps(dict(source_digest='current',
                files={'browser-resources.tar': digest})))
            def create(*args):
                with Path(args[-1]).open('xb') as file:file.truncate(134217728)
            with patch.object(v,'run',side_effect=create) as launch:
                volume=v.SystemVolume(Path(v.__file__).resolve().parents[1],esp,root)
            self.assertEqual(launch.call_count,0)
            self.assertEqual(volume.image_identity['source_digest'], 'current')
            with self.assertRaises(RuntimeError):volume.arguments()
            def prepare(*args,**kwargs):
                image=Path(args[args.index('--output')+1]);image.write_bytes(b'GPT image')
                self.assertEqual(args[args.index('--arch')+1],'BOOTX64.EFI')
                return type('Result',(),dict(stdout=b'{}',stderr=b''))()
            with patch.object(v,'run',side_effect=prepare):volume.prepare_boot(esp,root)
            first=volume.arguments()
            self.assertEqual(volume.arguments(boot_first=True)[-1], first[-1] + ",bootindex=1")
            self.assertIn('boot-disk.raw',first[1])
            self.assertEqual(volume.boot_path.stat().st_uid,root.stat().st_uid)
            self.assertEqual(volume.boot_path.stat().st_gid,root.stat().st_gid)
            self.assertNotIn('browser-root.raw',first[1])
            self.assertEqual(volume.arguments(),first)
            with volume.path.open('r+b') as image:image.truncate(4096)
            with self.assertRaises(RuntimeError):volume.arguments()
            with volume.path.open('r+b') as image:image.truncate(134217728)
            replacement=root/'replacement.raw'
            with replacement.open('xb') as image:image.truncate(134217728)
            replacement.replace(volume.path)
            with self.assertRaises(RuntimeError):volume.arguments()
            volume.path.unlink();volume.path.symlink_to(esp/'browser-resources.tar')
            with self.assertRaises(RuntimeError):volume.arguments()

    def test_desktop_control_is_scoped_to_vm_and_forwarded_on_loopback(self):
        with tempfile.TemporaryDirectory() as directory:
            esp=Path(directory)
            args=['-netdev','user,id=net0']
            (esp/'limine.conf').write_text('')
            peer=v.stage_control(esp, args, '127.0.0.1:48782')
            self.assertEqual(peer, bytes([10,0,2,2])+int(48782).to_bytes(2,'big'))
            self.assertEqual((esp/'journal-peer').read_bytes(),peer)
            self.assertEqual((esp/'journal-key').stat().st_mode & 0o777,0o600)
            self.assertEqual(len((esp/'journal-key').read_bytes()),32)
            self.assertEqual(args[-1],'user,id=net0,hostfwd=tcp:127.0.0.1:48782-:48782')

    def test_boot_generation_changes_preserve_deployment_root(self):
        with tempfile.TemporaryDirectory() as directory:
            deployment = Path(directory)
            published = deployment / 'fat'
            for generation in ('first', 'second'):
                esp = deployment / 'generations' / generation / 'fat'
                esp.mkdir(parents=True)
                published.unlink(missing_ok=True)
                published.symlink_to(esp, target_is_directory=True)
                self.assertEqual(v.deployment_paths(published), (esp, deployment))

    def test_browser_rejects_retained_probe_contract(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(__file__).resolve().parents[1]
            esp=Path(tmp)
            (esp/'launch-contract').write_bytes((root/'board/qemu-q35/nvidia-launch-contract.txt').read_bytes())
            with self.assertRaisesRegex(RuntimeError,'exact NVIDIA launch contract'):
                v.validate_native_esp(esp,root,True)

    def test_browser_esp_authenticates_the_closed_boot_file_set(self):
        import hashlib
        import os
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp); esp=root/'esp'; (esp/'EFI/BOOT').mkdir(parents=True)
            (root/'board/qemu-q35').mkdir(parents=True)
            real_root=Path(__file__).resolve().parents[1]
            contract=(real_root/'board/qemu-q35/system-launch-contract.txt').read_text()
            (root/'board/qemu-q35/system-launch-contract.txt').write_text(contract)
            (esp/'launch-contract').write_text(contract)
            config='timeout: 0\n\n/AluminOS\n    protocol: limine\n    path: boot():/kernel\n'
            modules=[('launch-contract','aluminos-launch-v3'),('boot-time','aluminos-time-v1'),
                ('https-root.der','aluminos-https-root-v1'),('https-nonce','aluminos-https-nonce-v1'),
                ('browser-resources.tar','aluminos-browser-resources-v1')]
            for name,marker in modules:
                config+=f'    module_path: boot():/{name}\n    module_string: {marker}\n'
                if name!='launch-contract': (esp/name).write_bytes(b'fixture')
            (esp/'limine.conf').write_text(config+'    resolution: 1024x768x32\n')
            (esp/'kernel').write_bytes(b'kernel')
            (esp/'EFI/BOOT/BOOTX64.EFI').write_bytes(b'pinned-test-artifact')
            with (esp/'LICENCE.iwlwifi_firmware').open('w') as licence:
                licence.write('Redistributable firmware notice')
            self.assertIn('LICENCE.iwlwifi_firmware', v.validate_native_esp(esp,root,True))
            (esp/'LICENCE.iwlwifi_firmware').unlink()
            self.assertIn('kernel',v.validate_native_esp(esp,root,True))
            import nvme_fixture
            base=(esp/'limine.conf').read_text()
            for mode,payload in nvme_fixture.REQUESTS.items():
                with self.subTest(nvme=mode),patch.dict(os.environ,ALUMINOS_NVME=mode):
                    v.stage_application_request(esp,'browser');nvme_fixture.stage_request(esp)
                    admitted=v.validate_native_esp(esp,root,True,application='browser',nvme_request=payload)
                    self.assertIn('nvme-write-request',admitted)
                    with self.assertRaisesRegex(RuntimeError,'boot configuration'):
                        v.validate_native_esp(esp,root,True,application='browser')
                    (esp/'nvme-write-request').write_bytes(b'wrong request')
                    with self.assertRaisesRegex(RuntimeError,'request mismatch'):
                        v.validate_native_esp(esp,root,True,application='browser',nvme_request=payload)
                    with self.assertRaisesRegex(RuntimeError,'Invalid NVMe'):
                        v.validate_native_esp(esp,root,True,application='browser',nvme_request=b'wrong request')
                    (esp/'nvme-write-request').unlink();(esp/'application-request').unlink()
                    (esp/'limine.conf').write_text(base)
            import intel_gpu_fixture
            with patch.dict(os.environ,ALUMINOS_INTEL_GPU='1'):
                v.stage_application_request(esp,'browser')
                admitted=v.validate_native_esp(esp,root,True,application='browser')
                self.assertNotIn('intel-gpu-request',admitted)
                (esp/'intel-gpu-request').write_bytes(b'wrong request')
                with self.assertRaisesRegex(RuntimeError,'Unexpected native probe ESP contents'):
                    v.validate_native_esp(esp,root,True,application='browser')
                (esp/'intel-gpu-request').unlink();(esp/'application-request').unlink()
                (esp/'launch-contract').write_text(contract)
                (esp/'limine.conf').write_text(base)
            (esp/'unreviewed').write_text('extra')
            with self.assertRaisesRegex(RuntimeError,'ESP contents'): v.validate_native_esp(esp,root,True)
            (esp/'unreviewed').unlink()
            (esp/'kernel').unlink(); (esp/'kernel').symlink_to(esp/'https-root.der')
            with self.assertRaisesRegex(RuntimeError,'symlinks'): v.validate_native_esp(esp,root,True)
            (esp/'kernel').unlink(); (esp/'kernel').write_bytes(b'kernel')
            # Mesa uses the same pinned VFIO/network machine, with no browser archive.
            (esp/'browser-resources.tar').unlink()
            mesa_config=config.replace('    module_path: boot():/browser-resources.tar\n    module_string: aluminos-browser-resources-v1\n','')+'    resolution: 1024x768x32\n'
            (esp/'limine.conf').write_text(mesa_config)
            self.assertEqual(len(v.validate_native_esp(esp,root,mesa=True)),7)
            with self.assertRaisesRegex(RuntimeError,'boot configuration'):v.validate_native_esp(esp,root,True)
            (esp/'browser-resources.tar').write_bytes(b'fixture')
            (esp/'limine.conf').write_text(config+'    resolution: 1024x768x32\n')

    def test_mesa_runtime_requires_gpu_owner_compiler_tls_and_orderly_completion(self):
        gpu='AluminOS: MESA-GPU owner=retained tls=active gr=514 memory=12 nvkmd=pdev-budget-recreate exec=batch-split-wrap-readback engines=gr-compute-copy va=nvkmd-alias-rebind-reuse vram=nvkmd-roundtrip-fetch-release sync=binary-timeout-wake-reset shutdown=verified vulkan=scanout'
        compiler='AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false'
        entry='AluminOS: CXX entry=0 constructors=3 tls=256 thread=1 returned=true'
        topology='AluminOS: MESA topology=gsp sm=86 tpc=13 mp-per-tpc=2 warps=48 gpc=3'
        identity='AluminOS: MESA identity=pci-gsp chipset=176 device=2531 pci=0000:01:00.0 classes=c6b5,902d,c797,a140,c7c0,c56f'
        memory='AluminOS: MESA memory=fb-info-v2 physical=6442450944 heap=5368709120 free=4294967296 mappable=6442450944 native-heap=4294967296 native-free=4294901760 cpu-vram=false'
        frontend=[f'AluminOS: MESA Vulkan physical generation={i} device=2531 heaps=2 types=2 shared=49152 valid=1' for i in range(2)]
        worker_compiler='AluminOS: MESA compiler-workers=3 compilations=6 stack-admission=automatic verified=1'
        owner='AluminOS: MESA owner-concurrency workers=3 allocations=24 gpu-submissions=24 verified=1'
        execution='AluminOS: MESA execute=queued submissions=8 pending-free=denied pending-bind=denied receipts=stable fence=deferred'
        queued='AluminOS: MESA queued-hardware batches=32 inflight=8 pushes=32 descriptors=1056 wrap=verified gr=verified compute=verified ce=verified backpressure=verified refs=baseline'
        callbacks='AluminOS: MESA queued-callbacks capacity=8 prefix=verified backpressure=retry engine-switch=drained refs=retired loss=terminal'
        loss='AluminOS: MESA context-loss=wait-device-lost,wait-timeout,partial-signal terminal=verified'
        sync='AluminOS: MESA sync=timeline64 monotonic=verified wake=verified lost-wait=bounded binary=preserved'
        deferred='AluminOS: MESA sync-deferred pending=separate binary-move=retained timeline64=verified poll-lock=free lost=propagated'
        metadata='AluminOS: MESA metadata-concurrency workers=3 alias-copies=36 dependency=verified reclaimed=1'
        devices=[f'AluminOS: MESA Vulkan device generation={i} fill-copy-bytes=65536 verified=1 destroyed=true' for i in range(2)]
        renders=[f'AluminOS: MESA Vulkan render generation={i} extent={64 + 32*i}x64 pixels={(64 + 32*i)*64} verified=1' for i in range(2)]
        presents=[f'AluminOS: MESA Vulkan present generation={i} extent=1920x1080 pitch=7680 pixels=2073600 stamp={i+1} cpu-copy=0 verified=1' for i in range(2)]
        presents=[line+f'\nAluminOS: MESA Vulkan outputs=1 generation={i} readback=each-scanout verified=1' for i,line in enumerate(presents)]
        resources=[f'AluminOS: MESA Vulkan resources generation={i} vram-restored=1' for i in range(2)]
        scanout='AluminOS: MESA scanout-import=exclusive alias-retained cancel-recreate=verified flip-retire=verified cpu-map=false'
        split='AluminOS: MESA scanout-submit=split pending-release=denied completion=once redundant-gr-fence=0'
        composite='AluminOS: MESA composite frames=3 draws=12 alpha=verified motion=verified pixels=2304 upload-bytes=1056'
        texture='AluminOS: MESA texture retained=1 updates=3 upload-bytes=1056 pixels=verified'
        desktop=[f'AluminOS: MESA desktop frame={i} extent=1920x1080 upload-bytes={4096 if i in (0,2) else 0} textures={3 if i<2 else 2 if i<4 else 0} draws=7 pixels=verified stamp={i+3}' for i in range(5)]
        transient='AluminOS: MESA desktop-transient frames=2 clipped=verified motion=zero-upload clear=reclaimed'
        handoff='AluminOS: MESA desktop-handoff frames=5 producer=independent inputs=released-before-retirement'
        queue='AluminOS: MESA desktop-queue frames=5 submit=deferred commands=retained retirement=fence-poll'
        desktop_done='AluminOS: MESA desktop frames=5 upload-bytes=8192 motion=zero-upload resize=zero-upload close=reclaimed scanout=verified vram-restored=1'
        multi='AluminOS: MESA desktop-outputs count=1 rounds=12 overlap=0 upload-bytes=4096 textures=shared pixels=verified'

        direct='AluminOS: MESA direct-scanout frames=4 logical-pixels=1 restored=1 physical-visual=unverified'
        video='AluminOS: MESA H264 decode=nvk-nvdec extent=128x128 planes=NV12 bytes=24576 pixels=verified'
        good='AluminOS: SMP ONLINE cpus=4 mask=0xf\nAluminOS: CXX SMP workers-mask=0xe retired=6\n'+'\n'.join([scanout,split,topology,memory,identity,owner,worker_compiler,execution,callbacks,loss,queued,deferred,sync,metadata,frontend[0],direct,composite,texture,renders[0],presents[0],devices[0],video,resources[0],frontend[1],direct,composite,texture,renders[1],presents[1],devices[1],resources[1],multi,*desktop,transient,handoff,queue,desktop_done,motion_fixture(),gpu,compiler,entry,'AluminOS: TEST PASS'])
        bar1='AluminOS: GPU BAR1 CPU-to-CE/CE-to-CPU bytes=131072 pages=2 verified=1'
        good+='\n'+bar1
        for bad in [good.replace(direct,''),good+'\n'+direct,good.replace('logical-pixels=1','logical-pixels=0'),good.replace('restored=1 physical-visual','restored=0 physical-visual'),good.replace(bar1,''),good+'\n'+bar1,good.replace('bytes=131072','bytes=65536')]:
            with self.assertRaises(RuntimeError):v.validate_mesa_result(33,bad)
        v.validate_mesa_result(33,good)
        for text in [good.replace(queued,''),good+'\n'+queued,good.replace(callbacks,''),good.replace('inflight=8','inflight=1'),good.replace(worker_compiler,''),good+'\n'+worker_compiler,good.replace('compilations=6','compilations=0'),good.replace(video,''),good+'\n'+video,good.replace('decode=nvk-nvdec','decode=cpu'),good.replace('bytes=24576','bytes=1'),good.replace(multi,''),good+'\n'+multi,good.replace('overlap=0','overlap=12'),good.replace('textures=shared','textures=duplicated'),good.replace(transient,''),good+'\n'+transient,good.replace('textures=3','textures=2'),good.replace(handoff,''),good+'\n'+handoff,good.replace('producer=independent','producer=borrowed'),good.replace(queue,''),good+'\n'+queue,good.replace('commands=retained','commands=released'),good.replace(deferred,''),good+'\n'+deferred,good.replace('binary-move=retained','binary-move=lost'),good.replace(execution,''),good+'\n'+execution,good.replace('receipts=stable','receipts=reused'),good.replace(split,''),good+'\n'+split,good.replace('pending-release=denied','pending-release=allowed'),good.replace(desktop[0],''),good.replace(desktop_done,''),good.replace('textures=0','textures=2'),good.replace('motion=zero-upload','motion=uploaded'),good.replace('stamp=7','stamp=6'),good.replace(composite,''),good+'\n'+composite,good.replace('alpha=verified','alpha=failed'),good.replace('pixels=2304','pixels=768'),good.replace(texture,''),good+'\n'+texture,good.replace('upload-bytes=1056','upload-bytes=3072'),good.replace(metadata,''),good+'\n'+metadata,good.replace('alias-copies=36','alias-copies=0'),good.replace('dependency=verified','dependency=failed'),good.replace(owner,''),good+'\n'+owner,good.replace('gpu-submissions=24','gpu-submissions=0'),good.replace(loss,''),good+'\n'+loss,good.replace('terminal=verified','terminal=failed'),good.replace(presents[0],''),good+'\n'+presents[1],good.replace('stamp=2','stamp=1'),good.replace('pitch=7680','pitch=7681'),good.replace('pixels=2073600','pixels=1'),good.replace('cpu-copy=0','cpu-copy=1'),good.replace(scanout,''),good+'\n'+scanout,good.replace('flip-retire=verified','flip-retire=failed'),good.replace(resources[0],''),good+'\n'+resources[1],good.replace('vram-restored=1','vram-restored=0'),good.replace(renders[0],''),good+'\n'+renders[1],good.replace('pixels=4096','pixels=1'),good.replace('extent=96x64','extent=64x64'),good.replace(sync,''),good+'\n'+sync,good.replace(devices[0],''),good+'\n'+devices[1],good.replace('verified=1','verified=0'),good.replace('fill-copy-bytes=65536','fill-copy-bytes=4'),good.replace('destroyed=true','destroyed=false'),good.replace(frontend[0],''),good+'\n'+frontend[1],good.replace('valid=1','valid=0'),good.replace('heaps=2','heaps=1'),good.replace('shared=49152','shared=0'),good.replace('generation=1','generation=0'),good.replace(memory,''),good+'\n'+memory,good.replace('heap=5368709120','heap=0'),
                     good.replace('free=4294967296','free=6442450944'),good.replace('mappable=6442450944','mappable=1'),good.replace('native-free=4294901760','native-free=5000000000'),
                     good.replace('cpu-vram=false','cpu-vram=true'),good.replace(identity,''),good+'\n'+identity,good.replace(topology,''),good+'\n'+topology,good.replace('tpc=13','tpc=0'),
                     good.replace(gpu,''),good+'\n'+gpu,good.replace(compiler,''),good.replace('gr=514','gr=1'),
                     good.replace('tls=active','tls=absent'),good.replace(entry,''),good.replace('constructors=3','constructors=0'),
                     good+'\nAluminOS: TEST FAIL','\n'.join([compiler,gpu,entry,'AluminOS: TEST PASS'])]:
            with self.subTest(text=text),self.assertRaises(RuntimeError):v.validate_mesa_result(33,text)
        with self.assertRaises(RuntimeError):v.validate_mesa_result(35,good)

    def test_direct_game_requires_complete_receipt_retirement(self):
        row=lambda sent,retired:f'AluminOS: WSI direct-scanout submitted={sent} retired={retired} image-copies=0 teardown=verified'
        good=row(1,1)+'\n'+row(1000,1000)
        result=v.validate_game_direct(good,969)
        self.assertEqual(result,{'connections':2,'submitted':1001,'retired':1001,'image_copies':0})
        self.assertIsNone(v.validate_game_direct('',969))
        for bad in [row(1000,999),row(10,10),good.replace('image-copies=0','image-copies=1'),good.replace('teardown=verified','teardown=failed')]:
            with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_game_direct(bad,969)

    def test_foreign_input_reports_guest_failure_before_waiting_for_qmp(self):
        from runtime_diagnostics import exercise_input
        from time import monotonic
        qmp=Mock()
        with patch('runtime_diagnostics.subprocess.check_output', return_value=b'[]'):
            with self.assertRaisesRegex(ValueError,'SMP-FOREIGN error="input baseline"'):
                exercise_input(qmp,'input',lambda:'AluminOS: SMP-FOREIGN error="input baseline"\n',monotonic()+1)
        qmp.call.assert_not_called()

    def test_input_diagnostic_waits_for_pointer_settled_before_keyboard_events(self):
        from runtime_diagnostics import exercise_input
        from time import monotonic
        import json as _json
        commands = [{'execute': 'input-send-event', 'arguments': {'events': [{'idx': i}]}} for i in range(13)]
        serial_lines = ['AluminOS: INPUT ready keyboard=1 pointer=1']
        sent = []
        class FakeQmp:
            def call(self, execute, arguments):
                idx = arguments['events'][0]['idx']
                sent.append(idx)
                if idx == 8:
                    serial_lines.append('AluminOS: input pointer settled')
                if idx == 12:
                    serial_lines.append('AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220')
        with patch('runtime_diagnostics.subprocess.check_output', return_value=_json.dumps(commands).encode()):
            exercise_input(FakeQmp(), 'input', lambda: '\n'.join(serial_lines) + '\n', monotonic() + 2)
        self.assertEqual(sent, list(range(13)))
        # Without the settled marker, keyboard event index 9 must not be sent.
        blocked_sent = []
        class BlockingQmp:
            def call(self, execute, arguments):
                blocked_sent.append(arguments['events'][0]['idx'])
        with patch('runtime_diagnostics.subprocess.check_output', return_value=_json.dumps(commands).encode()):
            with self.assertRaisesRegex(TimeoutError, 'input pointer settled'):
                exercise_input(BlockingQmp(), 'input', lambda: 'AluminOS: INPUT ready keyboard=1 pointer=1\n', monotonic() + 0.05)
        self.assertEqual(blocked_sent, list(range(9)))

    def test_network_diagnostic_requires_this_boot_response(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory)
            nonce = 'a' * 32
            (fixture/'https-nonce').write_text(nonce)
            receipt = 'AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce='+nonce
            v.validate_diagnostic(receipt, 'network', fixture)
            for serial in ('', receipt[:-1]+'b', receipt+'\n'+receipt):
                with self.subTest(serial=serial), self.assertRaises(ValueError):
                    v.validate_diagnostic(serial, 'network', fixture)

    def test_browser_diagnostic_request_is_closed_and_unique(self):
        with tempfile.TemporaryDirectory() as directory:
            esp=Path(directory)
            (esp/'limine.conf').write_text('kernel\n')
            for application, diagnostic in [('vkquake','owner-ledger'),('browser','bad')]:
                with self.assertRaises(ValueError): v.stage_diagnostic(esp,application,diagnostic)
            v.stage_diagnostic(esp,'browser','owner-ledger')
            self.assertEqual((esp/'diagnostic-request').read_bytes(),b'owner-ledger\n')
            self.assertEqual((esp/'limine.conf').read_text(),'kernel\n'+v.DIAGNOSTIC_MODULE)
            with self.assertRaises(ValueError): v.stage_diagnostic(esp,'browser','owner-ledger')
            with self.assertRaises(ValueError): v.validate_diagnostic('AluminOS: OWNER-LEDGER PASS','owner-ledger')

    def test_runtime_application_request_never_replaces_kernel_or_resources(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp=Path(tmp)
            (esp/'kernel').write_bytes(b'one complete system')
            (esp/'browser-resources.tar').write_bytes(b'resources for both sessions')
            base='timeout: 0\n/AluminOS\n    path: boot():/kernel\n'
            (esp/'limine.conf').write_text(base)
            with self.assertRaises(ValueError):v.stage_application_request(esp,'other')
            self.assertFalse((esp/'application-request').exists())
            v.stage_application_request(esp,'vkquake')
            self.assertEqual((esp/'kernel').read_bytes(),b'one complete system')
            self.assertEqual((esp/'browser-resources.tar').read_bytes(),b'resources for both sessions')
            self.assertEqual((esp/'application-request').read_bytes(),b'vkquake\n')
            self.assertEqual((esp/'limine.conf').read_text(),base+v.APPLICATION_MODULE)
            with self.assertRaises(ValueError):v.stage_application_request(esp,'browser')

    def test_native_application_requires_actual_secondary_execution(self):
        good='AluminOS: SMP ONLINE cpus=4 mask=0xf\nAluminOS: CXX SMP workers-mask=0xe retired=6'
        v.validate_native_application_smp(good)
        v.validate_native_application_smp(good.replace('workers-mask=0xe','workers-mask=0xf'))
        for bad in ['', good+'\n'+good, good.replace('workers-mask=0xe','workers-mask=0x1'),
                    good.replace('workers-mask=0xe','workers-mask=0x10'), good.replace('retired=6','retired=0'),
                    good.replace('cpus=4 mask=0xf','cpus=1 mask=0x1')]:
            with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_native_application_smp(bad)

    def test_vulkan_outputs_require_every_output_and_generation(self):
        total=lambda g:f'AluminOS: MESA Vulkan outputs=2 generation={g} readback=each-scanout verified=1'
        output=lambda g:f'AluminOS: MESA Vulkan output=1 generation={g} extent=2560x1600 pitch=10240 pixels=4096000 stamp={100+g} cpu-copy=0 verified=1'
        good='\n'.join([output(0),total(0),output(1),total(1)])
        v.validate_vulkan_outputs(good)
        for bad in [good.replace(output(0),''),good+'\n'+output(0),good.replace('stamp=101','stamp=100'),good.replace('pitch=10240','pitch=10241'),good.replace('pixels=4096000','pixels=1'),good.replace('outputs=2 generation=1','outputs=1 generation=1'),good.replace('output=1','output=2'),good.replace('verified=1','verified=0')]:
            with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_vulkan_outputs(bad)

    def test_retained_requires_post_prepare_presentations_and_source_release(self):
        line='AluminOS: NVIDIA retained mode=1920x1280 frames=1026 source-release=verified lifetime=after-prepare'
        upload='AluminOS: NVIDIA uploads engine=ce frames=1026 readbacks=1026 staging=owned-dma cpu-copies=1 total-ns=10000 max-ns=100'
        stop='AluminOS: NVIDIA shutdown pending-source=released reclaimed-buffers=24 reclaimed-bytes=98304 firmware=unloaded reset=verified dma=disabled'
        gr='AluminOS: NVIDIA retained-gr class=c797 vm=independent submissions=1026 ce-scanout=coexisting'
        memory='AluminOS: NVIDIA retained-memory allocations=12 cpu-map=direct commands=resident free-reuse=verified stale=denied'
        outputs='AluminOS: NVIDIA retained-outputs count=2 rounds=12 overlap=12 duplicate=denied pending-free=denied stale=denied reacquire=independent'
        audio='AluminOS: HDA retained restarts=2 pcm=refilled stopped=true'
        vram='AluminOS: NVIDIA retained-vram views=verified tiled=verified raw-compressed=verified'
        good=audio+'\n'+outputs+'\n'+vram+'\n'+memory+'\n'+line+'\n'+gr+'\n'+upload+'\n'+stop+'\nAluminOS: TEST PASS\n'
        v.validate_retained_result(33,good)
        v.validate_retained_result(33,good.replace('count=2 rounds=12 overlap=12','count=1 rounds=12 overlap=0'))
        for code,text in [(33,good.replace(audio,'')),(33,good+'\n'+audio),(33,good.replace(outputs,'')),(33,good+'\n'+outputs),
                          (33,good.replace('overlap=12','overlap=0')),(33,good.replace('count=2','count=0')),
                          (33,good.replace('pending-free=denied','pending-free=allowed')),
                          (35,good),(33,'AluminOS: TEST PASS'),(33,good+line),
                          (33,good+'AluminOS: TEST FAIL'),(33,good.replace(gr,'')),(33,good+'\n'+gr),
                          (33,good.replace(gr+'\n','').replace(stop,gr+'\n'+stop)),
                          (33,good.replace('frames=1026','frames=2')),
                          (33,good.replace(memory,'')),(33,good+'\n'+memory),(33,good.replace(vram,'')),(33,good+'\n'+vram),
                          (33,good.replace('1920x1280','0x1280')),
                          (33,good.replace('verified lifetime','pending lifetime')),
                          (33,good.replace(upload,'')),(33,good+'\n'+upload),
                          (33,good.replace('readbacks=1026','readbacks=1')),
                          (33,good.replace('max-ns=100','max-ns=0')),
                          (33,good.replace('total-ns=10000','total-ns=99')),
                          (33,good.replace(stop,'')),(33,good+'\n'+stop),
                          (33,good.replace('reclaimed-buffers=24','reclaimed-buffers=0')),
                          (33,good.replace('reclaimed-bytes=98304','reclaimed-bytes=1')),
                          (33,good.replace('dma=disabled','dma=enabled')),
                          (33,good.replace('pending-source=released','pending-source=retained')),
                          (33,good.replace(stop+'\nAluminOS: TEST PASS','AluminOS: TEST PASS\n'+stop))]:
            with self.subTest(code=code,text=text),self.assertRaises(RuntimeError):
                v.validate_retained_result(code,text)

    def test_scanout_requires_two_ordered_presentations_and_disable(self):
        window = 'AluminOS: NVIDIA window id=0x800 window=3'
        line = 'AluminOS: NVIDIA scanout id=0x800 window=3 buffers=2 upload=verified timestamps=100,200,300 presentation=non-tearing notifier=begun disabled=verified'
        v.validate_display_presentations([window, line])
        v.validate_display_presentations([])
        for lines in [[window], [window, line, line], [line],
                      [window, line.replace('window=3', 'window=2')],
                      [window, line.replace('100,200,300', '100,100,300')],
                      [window, line.replace('non-tearing', 'tearing')],
                      [window, line.replace('disabled=verified', 'disabled=false')]]:
            with self.assertRaises(RuntimeError):
                v.validate_display_presentations(lines)

    def test_display_mode_check_matches_full_configuration(self):
        line = 'AluminOS: NVIDIA mode-check heads=2 windows=2 possible=verified min-vpstate=0 min-pstate=8'
        v.validate_display_mode_check([line], 2)
        for lines, count in [([], 2), ([line, line], 2), ([line], 1),
                             ([line.replace('windows=2', 'windows=1')], 2),
                             ([line.replace('verified', 'false')], 2),
                             ([line.replace('min-vpstate=0', 'min-vpstate=4294967296')], 2)]:
            with self.assertRaises(RuntimeError):
                v.validate_display_mode_check(lines, count)

    def test_firmware_preparer_rejects_unpinned_extractor_before_execution(self):
        path = Path(__file__).with_name('prepare-nvidia-firmware.py')
        spec = importlib.util.spec_from_file_location('prepare_nvidia', path)
        prepare = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(prepare)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'nouveau').mkdir()
            (root/'nouveau/extract-firmware-nouveau.py').write_text('raise Exception("executed")')
            with self.assertRaisesRegex(ValueError, 'pinned NVIDIA'):
                prepare.prepare(root, root/'package', root/'work')
            self.assertFalse((root/'work').exists())

    def test_dma_environment_requires_translated_group_and_safe_interrupts(self):
        good = {'group_type': 'DMA', 'unsafe_interrupts': 'N', 'noiommu': 'disabled', 'iommu': '/sys/devices/virtual/iommu/dmar1'}
        v.validate_dma_environment(good)
        for key, value in [('group_type', 'identity'), ('group_type', 'blocked'),
                           ('unsafe_interrupts', 'Y'), ('noiommu', 'enabled'), ('noiommu', 'unknown'), ('iommu', '')]:
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                v.validate_dma_environment(dict(good, **{key: value}))

    def test_hda_completion_requires_unique_real_codec_and_stopped_dma(self):
        good='AluminOS: HDA codec-vendors=['+', '.join(['10de009f']+['0']*14)+'] command-dma=stopped'
        self.assertEqual(v.validate_hda_commands(good),[0x10de009f]+[0]*14)
        for bad in ['',good+'\n'+good,good.replace('10de009f','0'),good.replace('10de009f','ffffffff'),
                    good.replace('10de009f','80860000'),good.replace('stopped','running'),good.replace(', 0','',1)]:
            with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_hda_commands(bad)

    def test_hda_routes_cannot_reference_missing_or_foreign_widgets(self):
        vendor='AluminOS: HDA codec-vendors=['+', '.join(['10de009f']+['0']*14)+'] command-dma=stopped'
        converter='AluminOS: HDA widget codec=0 group=1 node=2 caps=201 pcm=20040 formats=1 pin=0 config=0 connections=[]'
        pin='AluminOS: HDA widget codec=0 group=1 node=3 caps=400300 pcm=0 formats=0 pin=94 config=18560010 connections=[2]'
        good='\n'.join([vendor,converter,pin])
        self.assertEqual(v.validate_hda_topology(good)['routes'],[{'codec':0,'pin':3,'converter':2,'selector':0}])
        for bad in [good.replace('connections=[2]','connections=[7]'),good.replace('group=1 node=2','group=4 node=2'),
                    good.replace('caps=201','caps=1'),good+'\n'+pin,vendor]:
            with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_hda_topology(bad)

    def test_eld_binding_rejects_unknown_pins_duplicates_and_bad_lengths(self):
        topology={'routes':[{'codec':0,'pin':4}]}
        good='AluminOS: HDA output display=0x800 codec=0 pin=4 eld-bytes=36 eld-readback=verified'
        with patch.object(v,'validate_hda_topology',return_value=topology):
            self.assertEqual(v.validate_hda_outputs(good),{0x800:{'codec':0,'pin':4,'eld_bytes':36}})
            for bad in ['',good+'\n'+good,good.replace('pin=4','pin=5'),good.replace('36','35'),
                        good.replace('0x800','0x801'),good.replace('verified','untested'),
                        good+'\n'+good.replace('0x800','0x200')]:
                with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_hda_outputs(bad)

    def test_pcm_requires_link_progress_rate_binding_and_stop(self):
        good='AluminOS: HDA PCM display=0x800 frames=47952 elapsed-ns=1000000000 refills=46 silent=true stopped=true'
        with patch.object(v,'validate_hda_outputs',return_value={0x800:{}}):
            self.assertIn(0x800,v.validate_hda_pcm(good))
            for bad in ['',good+'\n'+good,good.replace('47952','0'),good.replace('47952','96000'),good.replace('refills=46','refills=0'),
                        good.replace('0x800','0x200'),good.replace('stopped=true','stopped=false')]:
                with self.subTest(bad=bad),self.assertRaises(RuntimeError):v.validate_hda_pcm(bad)

    def test_shutdown_status_requires_reaped_process_before_exit_validation(self):
        proc=Mock();proc.wait.return_value=33
        qmp=Mock();qmp.call.return_value={'status':'shutdown','running':False}
        self.assertIsNone(v.native_vm_status(proc,qmp))
        proc.wait.assert_called_once_with(timeout=1)
        proc.wait.side_effect=subprocess.TimeoutExpired('qemu',1)
        self.assertEqual(v.native_vm_status(proc,qmp),{'status':'shutdown','running':False})

    def test_native_result_requires_guest_inventory_and_normal_exit(self):
        lines = ['AluminOS: HDA codec-vendors=['+', '.join(['10de009f']+['0']*14)+'] command-dma=stopped',
                 'AluminOS: LAUNCH contract=verified',
                'AluminOS: NVIDIA GSP init-status=0 static-bytes=896 hs-executions=1 suspend=verified unload=verified',
                 'AluminOS: NVIDIA inventory=verified reset=flr mmio=ga106 windows=verified native-dma=falcon-256b-verified firmware=booter-upload-verified vbios=fwsec-located fwsec=frts-verified gsp=init-unload-verified',
                 'AluminOS: NVIDIA CE bytes=65536 ram-vram-ram=verified fence=a2000001 input=unchanged guard=verified pramin=copy-verified',
                'AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified',
                 'AluminOS: TEST PASS']
        lines.append('AluminOS: HDA PCM display=0x800 frames=47952 elapsed-ns=1000000000 refills=46 silent=true stopped=true')
        lines.append('AluminOS: HDA output display=0x800 codec=0 pin=3 eld-bytes=36 eld-readback=verified')
        lines.extend([
            'AluminOS: HDA widget codec=0 group=1 node=2 caps=201 pcm=20040 formats=1 pin=0 config=0 connections=[]',
            'AluminOS: HDA widget codec=0 group=1 node=3 caps=400300 pcm=0 formats=0 pin=94 config=18560010 connections=[2]'])
        lines.insert(1, 'AluminOS: NVIDIA RM objects=19 alloc-free=verified invalid-class=22 gpu-vm=copy-translation-verified pramin=64k-two-patterns vram-offset=0x172da0000 vram-bytes=131072')
        lines.insert(2, 'AluminOS: NVIDIA channel=alloc-free-verified class=c56f ce=c7b5 engine=copy2 schedule=enable-submit-disable token=0x10001 method-bytes=20480')
        lines.append('AluminOS: NVIDIA GR graphics=c797 compute=c7c0 completions=2 fence=system-visible guards=unchanged alloc-free=verified submissions=1028 ring-wrap=verified admission=exclusive')
        lines.append('AluminOS: NVIDIA CE IRQ source=gsp-table vector=7 delivered=1 acknowledged=verified')
        lines.append('AluminOS: NVIDIA recovery fault=unmapped-input va=0x300000 mmu-events=1 fence-timeout=verified polls=10000000 elapsed-ns=1000 buffers=unchanged vram=unchanged channel=recreated retry=copy-fence-irq-verified')
        lines.append('AluminOS: NVIDIA displays supported=0xff00 connected=0x0')
        lines.append('AluminOS: NVIDIA display-core class=c67d memory=owned-coherent-ram bytes=4096 commands=100 get=100 updates=2 notifier=finished guards=unchanged alloc-free=verified')
        lines.append('AluminOS: NVIDIA mode-check heads=0 windows=0 possible=verified min-vpstate=0 min-pstate=0')
        lines.append('AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=4 common-caps=0x2f engine-caps=0x24 alloc-free=verified')
        serial = '\n'.join(lines)
        v.validate_native_result(33, serial)
        nak='AluminOS: NVIDIA NAK sm=86 qmd=3 nop=1 stores=2 code-va-bits=39 push=resident split=true ring-wrap=true rebind=allocate-unmap-map grow=verified va-recycle=verified results=verified guards=unchanged compiler=host gpu-executed=true'
        v.validate_native_result(33, serial+'\n'+nak, require_nak=True)
        for text in [serial, serial+'\n'+nak+'\n'+nak,
                     serial+'\n'+nak.replace('stores=2','stores=1'),
                     serial+'\n'+nak.replace(' va-recycle=verified',''),
                     serial+'\n'+nak.replace('gpu-executed=true','gpu-executed=false'),
                     serial+'\n'+nak.replace('guards=unchanged','guards=corrupted')]:
            with self.assertRaises(RuntimeError): v.validate_native_result(33,text,require_nak=True)
        with self.assertRaises(RuntimeError): v.validate_native_result(33,serial+'\n'+nak)

        for code, text in [(0, serial), (35, serial), (None, serial),
                           (33, '\n'.join(lines[1:])), (33, '\n'.join(lines[::2])),
                           (33, serial.replace('init-status=0', 'init-status=64')),
                           (33, serial.replace('completions=2', 'completions=1')),
                           (33, serial.replace('submissions=1028', 'submissions=2')),
                           (33, serial.replace('ring-wrap=verified', 'ring-wrap=untested')),
                           (33, serial.replace('admission=exclusive', 'admission=unchecked')),
                           (33, serial.replace('fence=system-visible', 'fence=not-tested')),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA GR '))),
                           (33, serial.replace('commands=100 get=100', 'commands=100 get=0')),
                           (33, serial.replace('updates=2', 'updates=1')),
                           (33, serial.replace('notifier=finished', 'notifier=begun')),
                           (33, serial.replace('guards=unchanged', 'guards=corrupted')),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA display-core '))),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA display-core '))),
                           (33, serial.replace('hs-executions=1', 'hs-executions=0')),
                           (33, serial.replace('invalid-class=22', 'invalid-class=0')),
                           (33, serial.replace('class=c56f ce=c7b5', 'class=c56f ce=c6b5')),
                           (33, serial.replace('enable-submit-disable', 'not-scheduled')),
                           (33, serial.replace('fence=a2000001', 'fence=0')),
                           (33, serial.replace('delivered=2', 'delivered=0')),
                           (33, serial.replace('vector=7', 'vector=256')),
                           (33, serial.replace('mmu-events=1', 'mmu-events=0')),
                           (33, serial.replace('polls=10000000', 'polls=0')),
                           (33, serial.replace('polls=10000000', 'polls=10000001')),
                           (33, serial.replace('polls=10000000', 'polls=1')),
                           (33, serial.replace('buffers=unchanged', 'buffers=corrupted')),
                           (33, serial.replace('vram=unchanged', 'vram=corrupted')),
                           (33, serial.replace('channel=recreated', 'channel=not-recreated')),
                           (33, serial.replace('retry=copy-fence-irq-verified', 'retry=not-tested')),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA recovery '))),
                           (33, serial.replace('delivered=1', 'delivered=0')),
                           (33, serial.replace('acknowledged=verified', 'acknowledged=not-tested')),
                           (33, serial+'\n'+lines[-1]),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA recovery '))),
                           (33, serial+'\n'+next(line for line in lines if line.startswith('AluminOS: NVIDIA CE IRQ '))),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA CE IRQ '))),
                           (33, serial.replace('masked=verified', 'masked=not-tested')),
                           (33, serial.replace('ack-rearm=verified', 'ack-rearm=not-tested')),
                           (33, serial.replace('disabled=verified', 'disabled=not-tested')),
                           (33, serial+'\n'+'AluminOS: NVIDIA MSI source=gpu-leaf-trigger delivered=2 masked=verified ack-rearm=verified disabled=verified'),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA MSI '))),
                           (33, serial.replace('input=unchanged', 'input=corrupted')),
                           (33, serial.replace('guard=verified', 'guard=corrupted')),
                           (33, serial.replace('pramin=copy-verified', 'pramin=not-tested')),
                           (33, serial.replace('method-bytes=20480', 'method-bytes=0')),
                           (33, serial.replace('method-bytes=20480', 'method-bytes=1048577')),
                           (33, serial+'\n'+lines[2]),
                           (33, '\n'.join(line for line in lines if not line.startswith('AluminOS: NVIDIA channel='))),
                           (33, serial.replace('gpu-vm=copy-translation-verified', 'gpu-vm=not-bound')),
                           (33, serial.replace('vram-bytes=131072', 'vram-bytes=4096')),
                           (33, serial.replace('0x172da0000', '0x172da0001')),
                           (33, serial+'\nAluminOS: TEST FAIL'),
                           (33, serial+'\nAluminOS: TEST PASS')]:
            with self.subTest(code=code, text=text), self.assertRaises(RuntimeError):
                v.validate_native_result(code, text)

    def test_display_inventory_requires_unique_edid_for_each_connected_display(self):
        inventory = 'AluminOS: NVIDIA displays supported=0xff00 connected=0x200'
        monitor = ('AluminOS: NVIDIA monitor id=0x200 edid-bytes=256 checksum=verified digital=true '
                   'detailed-modes=2 preferred=1280x720 pixel-clock=74250000 refresh-millihz=60000')
        output = ('AluminOS: NVIDIA output id=0x200 signal=Tmds resource=2:4294967295 '
                  'protocol=1 dcb=3 clock-limit=165000000 dongle-flags=0x13 dongle-clock=165000000')
        v.validate_display_inventory([inventory, monitor, output])
        for bad in [output.replace('id=0x200', 'id=0x400'),
                    output.replace('clock-limit=165000000', 'clock-limit=165000001'),
                    output.replace('clock-limit=165000000', 'clock-limit=0'),
                    output.replace('signal=Tmds', 'signal=DisplayPort'),
                    output.replace('dongle-flags=0x13', 'dongle-flags=0x23'),
                    output.replace('resource=2:4294967295', 'resource=2:4294967296')]:
            with self.subTest(output=bad), self.assertRaises(RuntimeError):
                v.validate_display_inventory([inventory, monitor, bad])
        with self.assertRaises(RuntimeError):
            v.validate_display_inventory([inventory, monitor, output, output])
        with self.assertRaises(RuntimeError):
            v.validate_display_inventory([inventory, monitor])
        v.validate_display_inventory(['AluminOS: NVIDIA displays supported=0xff00 connected=0x0'])
        for lines in [[inventory], [inventory, monitor, monitor], [inventory, inventory, monitor],
                      [inventory.replace('connected=0x200', 'connected=0x1'), monitor],
                      [inventory, monitor.replace('id=0x200', 'id=0x300')],
                      [inventory, monitor.replace('edid-bytes=256', 'edid-bytes=255')],
                      [inventory, monitor.replace('edid-bytes=256', 'edid-bytes=2176')],
                      [inventory, monitor.replace('checksum=verified', 'checksum=bad')],
                      [inventory, monitor.replace('detailed-modes=2', 'detailed-modes=95')],
                      [inventory, monitor.replace('pixel-clock=74250000', 'pixel-clock=0')]]:
            with self.subTest(lines=lines), self.assertRaises(RuntimeError):
                v.validate_display_inventory([*lines, output])

    def test_display_engine_requires_unique_complete_routes(self):
        engine = 'AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=2 common-caps=0x8 engine-caps=0x0 alloc-free=verified'
        inventory = 'AluminOS: NVIDIA displays supported=0xff00 connected=0x600'
        a = 'AluminOS: NVIDIA route id=0x200 sor=3 assignment=readback-verified'
        b = 'AluminOS: NVIDIA route id=0x400 sor=1 assignment=readback-verified'
        v.validate_display_engine([engine, inventory, a, b])
        for lines in [[inventory, a, b], [engine, engine, inventory, a, b],
                      [engine, inventory, a], [engine, inventory, a, a, b],
                      [engine, inventory, a, b.replace('sor=1', 'sor=3')],
                      [engine, inventory, a, b.replace('sor=1', 'sor=4')],
                      [engine, inventory, a, b.replace('id=0x400', 'id=0x800')],
                      [engine.replace('heads=2', 'heads=0'), inventory, a, b],
                      [engine.replace('heads=2', 'heads=9'), inventory, a, b],
                      [engine.replace('common-caps=0x8', 'common-caps=0x100'), inventory, a, b]]:
            with self.subTest(lines=lines), self.assertRaises(RuntimeError):
                v.validate_display_engine(lines)

    def test_staged_raster_requires_output_limit_and_unique_head(self):
        base = ['AluminOS: NVIDIA display-engine class=c670 core-class=c67d heads=2 common-caps=0x8 engine-caps=0x0 alloc-free=verified',
                'AluminOS: NVIDIA output id=0x800 signal=Tmds resource=2:0 protocol=1 dcb=2 clock-limit=165000000 dongle-flags=0x13 dongle-clock=165000000']
        raster = 'AluminOS: NVIDIA raster id=0x800 head=1 mode=1280x720 clock=74250000 refresh-millihz=60000 pipeline=rgb-direct assembly=readback-verified active=false'
        v.validate_display_rasters(base+[raster])
        for bad in [raster.replace('head=1', 'head=2'), raster.replace('id=0x800', 'id=0x400'),
                    raster.replace('clock=74250000', 'clock=165000001'), raster.replace('mode=1280', 'mode=0'),
                    raster.replace('active=false', 'active=true')]:
            with self.subTest(raster=bad), self.assertRaises(RuntimeError):
                v.validate_display_rasters(base+[bad])
        for extra in [[], [raster, raster]]:
            with self.assertRaises(RuntimeError):
                v.validate_display_rasters(base+extra)

    def test_scanout_surface_matches_raster_and_owned_extent(self):
        raster = 'AluminOS: NVIDIA raster id=0x800 head=1 mode=257x129 clock=10000000 refresh-millihz=60000 pipeline=rgb-direct assembly=readback-verified active=false'
        window = 'AluminOS: NVIDIA window id=0x800 window=3 size=257x129 pitch=1088 bytes=143360 format=argb8888 memory=owned-vram pipeline=rgb-direct assembly=readback-verified active=false'
        self.assertEqual(v.validate_display_windows([raster, window]), 1)
        self.assertEqual(v.validate_display_windows([]), 0)
        for bad in [window.replace('pitch=1088', 'pitch=1028'), window.replace('bytes=143360', 'bytes=139264'),
                    window.replace('window=3', 'window=32'), window.replace('id=0x800', 'id=0x400'),
                    window.replace('size=257x129', 'size=256x129')]:
            with self.subTest(window=bad), self.assertRaises(RuntimeError):
                v.validate_display_windows([raster, bad])
        with self.assertRaises(RuntimeError):
            v.validate_display_windows([raster, window, window])
        with self.assertRaises(RuntimeError):
            v.validate_display_windows([raster])

    def test_native_probe_rejects_other_boot_contract_before_artifact_access(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp)
            (esp/'launch-contract').write_text('AluminOS trusted launch v2\npassthrough=none\n')
            with self.assertRaisesRegex(RuntimeError, 'exact NVIDIA launch contract'):
                v.validate_native_esp(esp, Path(__file__).resolve().parents[1])

    def test_native_probe_rejects_extra_boot_modules(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp = Path(tmp)
            root = Path(__file__).resolve().parents[1]
            (esp/'launch-contract').write_bytes((root/'board/qemu-q35/nvidia-launch-contract.txt').read_bytes())
            (esp/'limine.conf').write_text('module_path: boot():/unreviewed\n')
            with self.assertRaisesRegex(RuntimeError, 'boot configuration'):
                v.validate_native_esp(esp, root)

    def test_group_rejects_unrelated_endpoint(self):
        members = {v.GPU: '0x030000', v.AUDIO: '0x040300', '0000:03:01.0': '0x060400'}
        v.validate_members(members)
        with self.assertRaises(RuntimeError):
            v.validate_members(dict(members, **{'0000:05:00.0': '0x010802'}))
        with self.assertRaises(RuntimeError):
            v.validate_members({v.GPU: '0x030000'})

    def test_qmp_nested_bridge_inventory(self):
        self.assertEqual(v.pci_ids([{'devices': [{'pci_bridge': {'devices': [
            {'id': {'vendor': 0x10de, 'device': 0x2531}},
            {'id': {'vendor': 0x10de, 'device': 0x228e}}]}}]}]),
            {(0x10de, 0x2531), (0x10de, 0x228e)})

    def test_reserved_mode_rejects_host_drivers(self):
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'nouveau', v.AUDIO: 'snd_hda_intel'}})
        with self.assertRaises(RuntimeError):
            v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'snd_hda_intel'}})
        v.require_reserved({'drivers': {v.GPU: 'vfio-pci', v.AUDIO: 'vfio-pci'}})

    def test_remote_rejects_unsupported_modes_before_ssh(self):
        script = str(Path(__file__).with_name('remote.sh'))
        for args in [[], ['--target', 'aarch64'],
                     ['--target', 'x86_64', '--case', 'pass'],
                     ['--target', 'x86_64', '--timeout', '301'],
                     ['--target', 'x86_64', '--timeout', 'bad']]:
            result = subprocess.run(['bash', script, 'vfio', *args], capture_output=True)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn(b'Runner:', result.stdout)

    def test_failed_cycle_retains_failure_outcome(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm', side_effect=RuntimeError('QMP timeout')):
            directory = Path(tmp)/'cycle'
            with self.assertRaisesRegex(RuntimeError, 'QMP timeout'):
                v.run_cycle(directory, 1)
            outcome = json.loads((directory/'outcome.json').read_text())
            self.assertFalse(outcome['success'])
            self.assertEqual(outcome['error'], 'QMP timeout')

    def test_cycle_rejects_loss_of_vfio_ownership(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(v, 'vm'), \
                patch.object(v, 'preflight', return_value={'drivers': {v.GPU: 'nouveau'}}):
            directory = Path(tmp)/'cycle'
            with self.assertRaises(RuntimeError):
                v.run_cycle(directory, 1)
            self.assertFalse(json.loads((directory/'outcome.json').read_text())['success'])


class RuntimeBrowserUrl(unittest.TestCase):
    def test_url_changes_launch_request_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);(root/'limine.conf').write_text('boot\n')
            (root/'kernel').write_bytes(b'one system kernel')
            v.stage_browser_url(root,'https://aluminos.test/browser')
            self.assertEqual((root/'kernel').read_bytes(),b'one system kernel')
            self.assertEqual((root/'browser-url').read_bytes(),b'https://aluminos.test/browser')
            self.assertTrue((root/'limine.conf').read_text().endswith(v.BROWSER_URL_MODULE))
            with self.assertRaises(ValueError):v.stage_browser_url(root,'https://example.com/')
    def test_malformed_url_never_creates_request(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);(root/'limine.conf').write_text('boot\n')
            for url in ['', 'file:///etc/passwd', 'https://a/\n', 'https://a/\0', 'https://a/'+'a'*2048]:
                with self.assertRaises(ValueError):v.stage_browser_url(root,url)
                self.assertFalse((root/'browser-url').exists())
            self.assertEqual((root/'limine.conf').read_text(),'boot\n')

if __name__ == '__main__':
    unittest.main()
