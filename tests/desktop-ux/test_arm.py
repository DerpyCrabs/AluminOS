"""ARM provisioning safety controls; no emulator or personal display is used."""
import importlib.util
import json
import os
import re
import signal
import socket
import subprocess
import tempfile
import threading
import time
from pathlib import Path
import unittest
from unittest.mock import Mock,patch

spec=importlib.util.spec_from_file_location('desktop_ux_arm',Path(__file__).with_name('arm.py'))
arm=importlib.util.module_from_spec(spec);spec.loader.exec_module(arm)

class ArmProvisioning(unittest.TestCase):
    def test_alarm_handler_restores_even_if_cancellation_is_interrupted(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=arm.Session.__new__(arm.Session);session.run=Path(temporary);session.adapter=Mock()
            session.adapter.call.return_value='PC=ffffffff80001234';handler=signal.getsignal(signal.SIGALRM)
            with patch.object(arm.signal,'setitimer',side_effect=[None,TimeoutError('cancellation interrupted')]):
                session.diagnose_failure(['text'])
            self.assertEqual(signal.getsignal(signal.SIGALRM),handler)
            self.assertEqual(signal.getitimer(signal.ITIMER_REAL),(0,0))
            self.assertIsNone(session.adapter)
            receipt=json.loads((session.run/'failure-registers.json').read_text())
            self.assertIn('cancellation interrupted',receipt['error']);self.assertTrue(receipt['transport_retired'])
    def test_existing_alarm_owner_is_preserved_without_qmp_io(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=arm.Session.__new__(arm.Session);session.run=Path(temporary);session.adapter=Mock()
            handler=signal.getsignal(signal.SIGALRM)
            self.assertEqual(signal.getitimer(signal.ITIMER_REAL),(0,0))
            signal.setitimer(signal.ITIMER_REAL,30)
            try:
                session.diagnose_failure(['text'])
                self.assertGreater(signal.getitimer(signal.ITIMER_REAL)[0],20)
                self.assertEqual(signal.getsignal(signal.SIGALRM),handler)
            finally:signal.setitimer(signal.ITIMER_REAL,0)
            session.adapter.call.assert_not_called();session.adapter.close.assert_not_called()
            session.adapter.socket.settimeout.assert_not_called()
            receipt=json.loads((session.run/'failure-registers.json').read_text())
            self.assertIn('alarm already owned',receipt['error']);self.assertFalse(receipt['transport_retired'])
    def test_nonmain_diagnostic_is_rejected_before_qmp_io(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=arm.Session.__new__(arm.Session);session.run=Path(temporary);session.adapter=Mock()
            worker=threading.Thread(target=lambda:session.diagnose_failure(['text']))
            worker.start();worker.join(timeout=2);self.assertFalse(worker.is_alive())
            session.adapter.call.assert_not_called();session.adapter.close.assert_not_called()
            session.adapter.socket.settimeout.assert_not_called()
            receipt=json.loads((session.run/'failure-registers.json').read_text())
            self.assertIn('main thread',receipt['error']);self.assertFalse(receipt['transport_retired'])
    def test_qmp_traffic_cannot_extend_the_diagnostic_deadline(self):
        for mode in ('events','partial'):
            with self.subTest(mode=mode),tempfile.TemporaryDirectory() as temporary:
                session=arm.Session.__new__(arm.Session);session.run=Path(temporary)
                peer,server=socket.socketpair();peer.settimeout(10)
                flow=arm.load_flow();adapter=flow.Session.__new__(flow.Session)
                adapter.socket=peer;adapter.stream=peer.makefile('rwb');adapter.sequence=0;session.adapter=adapter
                stop=threading.Event();observed=[]
                def unfinished_reply():
                    with server:
                        wire=server.makefile('rwb',buffering=0)
                        try:
                            observed.append(json.loads(wire.readline()))
                            if mode=='partial':wire.write(b'{"return":"')
                            deadline=time.monotonic()+6
                            while time.monotonic()<deadline and not stop.is_set():
                                wire.write(b'{"event":"NOTICE"}\n' if mode=='events' else b' ')
                                stop.wait(.02)
                        except OSError:pass # Expected when the bounded owner retires its peer.
                        finally:wire.close()
                worker=threading.Thread(target=unfinished_reply,daemon=True);worker.start()
                handler=signal.getsignal(signal.SIGALRM);started=time.monotonic()
                try:session.diagnose_failure(['text'])
                finally:stop.set();worker.join(timeout=2)
                self.assertLess(time.monotonic()-started,5)
                self.assertFalse(worker.is_alive());self.assertIsNone(session.adapter)
                self.assertEqual(observed[0]['execute'],'human-monitor-command')
                self.assertEqual(signal.getsignal(signal.SIGALRM),handler)
                self.assertEqual(signal.getitimer(signal.ITIMER_REAL),(0,0))
                receipt=json.loads((session.run/'failure-registers.json').read_text())
                self.assertIn('deadline',receipt['error']);self.assertTrue(receipt['transport_retired'])
    def test_real_partial_qmp_reply_times_out_and_owned_cleanup_still_reaps(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=arm.Session.__new__(arm.Session);session.run=Path(temporary)
            session.closed=False;session.files=[];session.mode_peer=None
            peer,server=socket.socketpair();peer.settimeout(10)
            flow=arm.load_flow();adapter=flow.Session.__new__(flow.Session)
            adapter.socket=peer;adapter.stream=peer.makefile('rwb');adapter.sequence=0;session.adapter=adapter
            observed=[]
            def partial_reply():
                with server:
                    server.settimeout(6);wire=server.makefile('rwb',buffering=0)
                    observed.append(json.loads(wire.readline()));wire.write(b'{"return":"partial')
                    observed.append(wire.read(1));wire.close()
            worker=threading.Thread(target=partial_reply,daemon=True);worker.start()
            started=time.monotonic();session.diagnose_failure(['text']);elapsed=time.monotonic()-started
            worker.join(timeout=2);self.assertFalse(worker.is_alive());self.assertLess(elapsed,5)
            self.assertIsNone(session.adapter);self.assertEqual(observed[0]['execute'],'human-monitor-command');self.assertEqual(observed[1],b'')
            process=Mock();process.poll.return_value=None;process.returncode=0
            process.wait.side_effect=[subprocess.TimeoutExpired('owned',10),0];session.process=process
            session.close();process.terminate.assert_called_once();process.kill.assert_not_called()
            cleanup=json.loads((session.run/'cleanup.json').read_text())
            self.assertTrue(cleanup['terminated']);self.assertFalse(cleanup['qmp_quit_ack'])
    def test_failure_registers_use_only_existing_peer_and_restore_timeout(self):
        with tempfile.TemporaryDirectory() as temporary:
            session=arm.Session.__new__(arm.Session);session.run=Path(temporary)
            adapter=Mock();adapter.socket.gettimeout.return_value=10
            adapter.call.return_value='PC=ffffffff80001234';session.adapter=adapter
            session.diagnose_failure(['text-display-edit-attempt'])
            adapter.call.assert_called_once_with('human-monitor-command',{'command-line':'info registers'})
            self.assertEqual(adapter.socket.settimeout.call_args_list, [unittest.mock.call(3),unittest.mock.call(10)])
            adapter.close.assert_not_called();self.assertIs(session.adapter,adapter)
            receipt=json.loads((session.run/'failure-registers.json').read_text())
            self.assertEqual(receipt['registers'],'PC=ffffffff80001234');self.assertFalse(receipt['transport_retired'])
    def test_diagnostic_timeout_retires_poisoned_peer_without_reconnect(self):
        for close_error in (None,OSError('reader poisoned')):
            with self.subTest(close_error=close_error),tempfile.TemporaryDirectory() as temporary:
                session=arm.Session.__new__(arm.Session);session.run=Path(temporary)
                adapter=Mock();adapter.call.side_effect=TimeoutError('timed out');adapter.close.side_effect=close_error;session.adapter=adapter
                session.diagnose_failure(['text'])
                self.assertIsNone(session.adapter);adapter.close.assert_called_once();adapter.socket.close.assert_called_once()
                adapter.socket.shutdown.assert_called_once_with(socket.SHUT_RDWR)
                receipt=json.loads((session.run/'failure-registers.json').read_text())
                self.assertTrue(receipt['transport_retired']);self.assertIn('TimeoutError',receipt['error'])
    def test_explicit_reserve_candidate_preserves_default_and_rejects_wrong_hash(self):
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':'ambient-unaccepted','ALUMINOS_ARM_TRIAL_STORE':'/ambient'}):
            selected,store=arm.selection()
        self.assertEqual(selected,arm.CANDIDATE)
        self.assertEqual(store,arm.PLATFORM/'target/cxx-trials')
        self.assertEqual(arm.selection(arm.RESERVE_COMMIT_CANDIDATE,Path('/owned/store')),
                         (arm.RESERVE_COMMIT_CANDIDATE,Path('/owned/store')))
        for value in ['', 'missing-hash',arm.RESERVE_COMMIT_CANDIDATE.replace('a809','a808'),
                      arm.RESERVE_COMMIT_CANDIDATE.upper(),
                      'presentationhandoff01@55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4']:
            with self.subTest(value=value),self.assertRaises(ValueError):arm.selection(value,Path('/owned/store'))
        with self.assertRaises(ValueError):arm.selection(arm.RESERVE_COMMIT_CANDIDATE)
        with self.assertRaises(ValueError):arm.selection(arm.RESERVE_COMMIT_CANDIDATE,Path('relative'))
        rust=(arm.ROOT/'xtask/src/desktop_media.rs').read_text()
        for name in ['CANDIDATE','RESERVE_COMMIT_CANDIDATE','MEMORY_RUNTIME_CANDIDATE','MEMORY_RESERVE_CANDIDATE','IDLE_RETIREMENT_CANDIDATE','DOCUMENT_JOIN_CANDIDATE','PARSER_ABORT_CANDIDATE','GC_ENUMERATION_CANDIDATE']:
            self.assertEqual(re.search(r'pub const '+name+r':&str="([^"]+)"',rust)[1],getattr(arm,name))

    def test_memory05_exact_pair_needs_store_and_preserves_allocator_labels(self):
        for candidate,policy in [(arm.MEMORY_RUNTIME_CANDIDATE,'eager'),(arm.MEMORY_RESERVE_CANDIDATE,'reserve/commit'),(arm.IDLE_RETIREMENT_CANDIDATE,'reserve/commit'),(arm.DOCUMENT_JOIN_CANDIDATE,'reserve/commit'),(arm.PARSER_ABORT_CANDIDATE,'reserve/commit'),(arm.GC_ENUMERATION_CANDIDATE,'reserve/commit')]:
            self.assertEqual(arm.selection(candidate,Path('/owned/store')),(candidate,Path('/owned/store')))
            self.assertEqual(arm.allocator_policy(candidate),policy)
            for store in [None,Path('relative')]:
                with self.assertRaises(ValueError):arm.selection(candidate,store)
            for bad in [candidate.upper(),candidate[:-1]+'0',candidate.split('@')[0],candidate.replace('01@','02@')]:
                with self.assertRaises(ValueError):arm.selection(bad,Path('/owned/store'))
        self.assertEqual(arm.allocator_policy(arm.CANDIDATE),'eager')
        self.assertEqual(arm.allocator_policy(arm.RESERVE_COMMIT_CANDIDATE),'reserve/commit')

    def test_idle_retirement_is_exact_opt_in_without_ambient_default_change(self):
        self.assertEqual(arm.IDLE_RETIREMENT_CANDIDATE,'idle-retirement099-draft01@9671dfa1e2ff070f66ec3b0950ad9e519bdcc206639c6a277117bdc256302384')
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':arm.IDLE_RETIREMENT_CANDIDATE,'ALUMINOS_ARM_TRIAL_STORE':'/owned/store'}):
            self.assertEqual(arm.selection(),(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials'))
        for bad in [arm.IDLE_RETIREMENT_CANDIDATE+'@extra',arm.IDLE_RETIREMENT_CANDIDATE.replace('draft01','draft02')]:
            with self.assertRaises(ValueError):arm.selection(bad,Path('/owned/store'))

    def test_document_join_is_exact_opt_in_without_ambient_default_change(self):
        candidate='document-join9671-draft01@745cf09858e838b50cc3e06350f5aa2c0b9113a97f24d099e8c6d09df37bde37'
        self.assertEqual(arm.selection(candidate,Path('/owned/store')),(candidate,Path('/owned/store')))
        self.assertEqual(arm.DOCUMENT_JOIN_CANDIDATE,candidate)
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':arm.DOCUMENT_JOIN_CANDIDATE,'ALUMINOS_ARM_TRIAL_STORE':'/owned/store'}):
            self.assertEqual(arm.selection(),(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials'))
        for bad in [arm.DOCUMENT_JOIN_CANDIDATE+'@extra',arm.DOCUMENT_JOIN_CANDIDATE.replace('draft01','draft02')]:
            with self.assertRaises(ValueError):arm.selection(bad,Path('/owned/store'))

    def test_parser_abort_is_exact_opt_in_without_ambient_default_change(self):
        candidate='parser-abort745-draft01@0cdfaa87f122bd8c38582b778b7f95bd5af1885ed3ae5fc13ae374151d84179f'
        self.assertEqual(arm.PARSER_ABORT_CANDIDATE,candidate)
        self.assertEqual(arm.selection(candidate,Path('/owned/store')),(candidate,Path('/owned/store')))
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':candidate,'ALUMINOS_ARM_TRIAL_STORE':'/owned/store'}):
            self.assertEqual(arm.selection(),(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials'))
        for bad in [candidate+'@extra',candidate.replace('draft01','draft02')]:
            with self.assertRaises(ValueError):arm.selection(bad,Path('/owned/store'))

    def test_gc_enumeration_is_exact_opt_in_without_ambient_default_change(self):
        candidate='gc-enumeration0cdf-draft01@238df6324a417e6950f72108a9de1287bb55ac231a6c6a2d236c1a668de4b0ad'
        self.assertEqual(arm.GC_ENUMERATION_CANDIDATE,candidate)
        self.assertEqual(arm.selection(candidate,Path('/owned/store')),(candidate,Path('/owned/store')))
        with patch.dict(os.environ,{'ALUMINOS_ARM_BROWSER_CANDIDATE':candidate,'ALUMINOS_ARM_TRIAL_STORE':'/owned/store'}):
            self.assertEqual(arm.selection(),(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials'))
        for bad in [candidate+'@extra',candidate.replace('draft01','draft02')]:
            with self.assertRaises(ValueError):arm.selection(bad,Path('/owned/store'))

    def test_wrong_isa_and_descriptor_hash_reject_before_kvm_or_build(self):
        for candidate in [arm.RESERVE_COMMIT_CANDIDATE,arm.MEMORY_RUNTIME_CANDIDATE,arm.MEMORY_RESERVE_CANDIDATE,arm.IDLE_RETIREMENT_CANDIDATE,arm.DOCUMENT_JOIN_CANDIDATE,arm.PARSER_ABORT_CANDIDATE,arm.GC_ENUMERATION_CANDIDATE]:
            with patch.object(arm.platform,'machine',return_value='x86_64'),patch.object(arm,'sha') as digest:
                with self.assertRaises(RuntimeError):arm.inspect('/assets',candidate=candidate,trial_store=Path('/owned/store'))
                digest.assert_not_called()
            with patch.object(arm.platform,'machine',return_value='aarch64'),patch.object(arm,'inputs',return_value={'candidate':Path('/descriptor')}),patch.object(arm,'sha',return_value='0'*64),patch.object(arm.os,'open') as kvm:
                with self.assertRaisesRegex(ValueError,'input mismatch: candidate'):
                    arm.inspect('/assets',candidate=candidate,trial_store=Path('/owned/store'))
                kvm.assert_not_called()
        with patch.object(arm,'inspect') as inspect,patch.object(arm,'ignored') as output:
            with self.assertRaises(ValueError):arm.build('/assets','/output',candidate='wrong')
            inspect.assert_not_called();output.assert_not_called()

    def test_actual_build_plan_forwards_explicit_candidate_and_equal_legacy_policy(self):
        for candidate,store in [(arm.CANDIDATE,arm.PLATFORM/'target/cxx-trials')]+[
                (candidate,Path('/owned/immutable-store')) for candidate in
                [arm.RESERVE_COMMIT_CANDIDATE,arm.MEMORY_RUNTIME_CANDIDATE,arm.MEMORY_RESERVE_CANDIDATE,arm.IDLE_RETIREMENT_CANDIDATE,arm.DOCUMENT_JOIN_CANDIDATE,arm.PARSER_ABORT_CANDIDATE,arm.GC_ENUMERATION_CANDIDATE]]:
            with tempfile.TemporaryDirectory(dir=arm.ROOT/'target',prefix='arm-candidate-plan-') as directory:
                with patch.dict(os.environ,{'CARGO_HOME':'/owned/cache','ALUMINOS_NATIVE_IDLE_POLICY':'deadline'}),patch.object(arm,'inspect',return_value={}) as inspect,patch.object(arm.subprocess,'run',side_effect=RuntimeError('captured plan')) as child:
                    with self.assertRaisesRegex(RuntimeError,'captured plan'):
                        arm.build('/assets',Path(directory)/'build',candidate=candidate,trial_store=store)
                env=child.call_args.kwargs['env']
                self.assertEqual(env['ALUMINOS_ARM_BROWSER_CANDIDATE'],candidate)
                self.assertEqual(env['ALUMINOS_ARM_TRIAL_STORE'],str(store))
                self.assertEqual(env['ALUMINOS_NATIVE_IDLE_POLICY'],'legacy')
                self.assertEqual(env['ALUMINOS_DESKTOP_MEDIA_IDLE_COUNTERS'],'0')
                self.assertEqual(env['ALUMINOS_AUDIO_BROWSER_MEMORY'],'8192')
                self.assertEqual(env['CARGO_BUILD_JOBS'],'2')
                self.assertEqual(env['CARGO_HOME'],'/owned/cache')
                inspect.assert_called_once_with('/assets',arm.PLATFORM,candidate,store)

    def test_closed_hardware_uses_kvm_headless_physical_input_and_unix_endpoints(self):
        args=arm.build_command('/owned/runtime','/owned/run','/owned/fat')
        def value(name):return args[args.index(name)+1]
        self.assertEqual(value('-accel'),'kvm');self.assertEqual(value('-cpu'),'host')
        self.assertEqual(value('-m'),'8192M');self.assertEqual(value('-smp'),'4')
        single=arm.build_command('/owned/runtime','/owned/run','/owned/fat',cpus=1)
        self.assertEqual(single[single.index('-smp')+1],'1')
        self.assertEqual(value('-display'),'none');self.assertIn('-S',args)
        self.assertIn('virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=1920,yres=1080',args)
        self.assertIn('virtio-keyboard-pci,disable-legacy=on,disable-modern=off',args)
        self.assertIn('virtio-tablet-pci,disable-legacy=on,disable-modern=off',args)
        self.assertEqual(value('-qmp'),'unix:/owned/run/qmp.sock,server=on,wait=off')
        self.assertEqual(value('-vnc'),'unix:/owned/run/vnc.sock')
        self.assertIn('if=pflash,format=raw,file=/owned/run/VARS.fd',args)
        self.assertIn('format=raw,readonly=on,file=fat:ro:/owned/fat',args)
        self.assertFalse(any('gtk' in value or 'vfio' in value for value in args))
    def test_invalid_gpu_protocol_extents_are_rejected(self):
        for width,height in [(0,1080),(1920,0),(-1,1080),(1<<32,1080),(1920,1<<32)]:
            with self.subTest(width=width,height=height),self.assertRaises(ValueError):arm.build_command('/runtime','/run','/fat',width,height)
        self.assertIn('virtio-gpu-pci,id=gpu,disable-legacy=on,disable-modern=off,xres=4294967295,yres=1',arm.build_command('/runtime','/run','/fat',0xffffffff,1))
    def test_child_environment_cannot_inherit_personal_display_or_loader_injection(self):
        with patch.dict(os.environ,{'DISPLAY':':0','WAYLAND_DISPLAY':'personal','DBUS_SESSION_BUS_ADDRESS':'personal',
                'LD_PRELOAD':'inject.so','LD_AUDIT':'audit.so','LD_LIBRARY_PATH':'/foreign','QEMU_MODULE_DIR':'/foreign'}):
            env=arm.environment(Path('/owned/runtime'))
        for key in ('DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','LD_PRELOAD','LD_AUDIT','QEMU_MODULE_DIR'):self.assertNotIn(key,env)
        self.assertEqual(env['LD_LIBRARY_PATH'],'/owned/runtime')

if __name__=='__main__':unittest.main()
