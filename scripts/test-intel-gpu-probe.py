import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch,Mock
import intel_gpu_probe as p
import intel_gpu_fixture as fixture

class RuntimeLifecycle(unittest.TestCase):
    def test_desktop_requires_compared_frames_in_input_order(self):
        states = ['-1,-1 bounds=200,180,360,240', '230,198 bounds=200,180,360,240',
                  '310,246 bounds=280,228,360,240', '635,463 bounds=280,228,360,240',
                  '699,495 bounds=280,228,424,272']
        rows = [f'AluminOS: Intel desktop presented={i} anv-pixels=2457600 pointer={s}'
                for i,s in enumerate(states,1)]
        mode = 'AluminOS: Intel HDMI selected=1920x1280 clock-hz=158000000 pll=available scanout=not-started'
        serial = '\n'.join([mode] + rows + ['AluminOS: Intel desktop frames=5 shutdown=true'])
        alternate = serial.replace('1920x1280','1920x1080').replace('2457600','2073600')
        self.assertEqual(fixture.verify_desktop(alternate)['compared_pixels_per_frame'], 2073600)
        self.assertEqual(fixture.verify_desktop(serial)['frames'], 5)
        for bad in [serial.replace('2457600','0'), serial.replace(rows[2],rows[3]),
                    serial.replace('424,272','360,240'), serial.replace('frames=5','frames=4')]:
            with self.assertRaises(ValueError): fixture.verify_desktop(bad)

    def test_shutdown_uses_real_key_events_and_requires_ordered_native_retirement(self):
        qmp=Mock();fixture.request_shutdown(qmp)
        self.assertEqual(len(qmp.call.call_args_list),2)
        for call,down,keys in zip(qmp.call.call_args_list,[True,False],[['ctrl','alt','delete'],['delete','alt','ctrl']]):
            self.assertEqual(call.args[0],'input-send-event')
            events=call.args[1]['events']
            self.assertEqual([e['data']['key']['data'] for e in events],keys)
            self.assertTrue(all(e['data']['down']==down for e in events))
        rows=[
            'AluminOS: Intel ANV render generation=0 extent=64x64 pixels=4096 verified=1',
            'AluminOS: Intel ANV render generation=1 extent=96x64 pixels=6144 verified=1',
            'AluminOS: Intel ANV render generation=0 extent=64x64 pixels=4096 verified=1',
            'AluminOS: Intel ANV render generation=1 extent=96x64 pixels=6144 verified=1',
        'AluminOS: Intel offscreen runtime=ready c-owner=verified gpu-value=0xc0a11c01 allocations=released triangle=verified',
            'AluminOS: Intel offscreen shutdown-command=ctrl-alt-delete',
            'AluminOS: Intel ANV instance=verified physical-devices=1 properties=verified logical-device=verified queue=verified destroyed=true',
            'AluminOS: Intel offscreen shutdown=verified context=retired input=joined',
            'AluminOS: EXT4 C program owner=stopped mount=clean',
            'AluminOS: CXX entry=0 constructors=1 tls=512 thread=1 returned=true',
            'AluminOS: TEST PASS']
        serial='\n'.join(rows)
        with patch.object(fixture,'verify',return_value={'enabled':True}):
            self.assertTrue(fixture.verify_runtime(33,serial)['triangle'])
            for code,text in [(0,serial),(33,serial+'\nAluminOS: TEST FAIL'),(33,'\n'.join(reversed(rows)))]+[(33,serial.replace(row,'')) for row in rows]+[(33,serial+'\n'+row) for row in rows]:
                with self.assertRaises(ValueError):fixture.verify_runtime(code,text)
        with patch.object(fixture,'verify',return_value={'enabled':False}):
            with self.assertRaises(ValueError):fixture.verify_runtime(33,serial)

class IntelFixture(unittest.TestCase):
    def setUp(self):
        # The synthetic serial and recovery receipts use an i915 host by default.
        pci = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(p, 'PCI', pci))
        (pci/'device').write_text('0x7d51')

class Evidence(IntelFixture):
    def test_xe_recovery_uses_the_captured_driver_and_display_manager(self):
        (p.PCI/'device').write_text('0xb080')
        (p.PCI/'config').write_bytes(bytes.fromhex('868080b0'))
        p.check_live_identity(p.PCI)
        _, driver, manager, _ = p.host_igd_profile()
        self.assertEqual((driver, manager), ('xe', 'sddm.service'))
        p.write_json(p.PCI/'host-before.json', dict(gdm=True,host_driver=driver,dm_service=manager))
        with patch.object(p,'driver',return_value='xe'), patch.object(p,'syswrite'), patch.object(p,'run') as run, patch.object(p,'active',return_value=True), patch.object(p,'validate_serial',return_value={}):
            p.recover(p.PCI)
            self.assertEqual(run.call_args_list[0].args, ('systemctl','start','sddm.service'))


    def test_live_identity_rejects_post_flr_all_ones_and_short_reads(self):
        with tempfile.TemporaryDirectory() as tmp:
            device = Path(tmp)
            for identity in ['ffffffff', '8680', '8680507d']:
                (device/'config').write_bytes(bytes.fromhex(identity))
                with self.assertRaisesRegex(ValueError, 'PCI configuration'):
                    p.check_live_identity(device)
            (device/'config').write_bytes(bytes.fromhex('8680517d0000'))
            p.check_live_identity(device)

    def serial(self):
        return '\n'.join(['IGD DEVICE vendor=8086 device=7d51 type=1 name=Intel Arc',
            'IGD FILL cycle=0 bytes=1048576 pattern=12345678 verified=1',
            'IGD FILL cycle=1 bytes=1048576 pattern=a5c39e17 verified=1',
            'IGD FILL cycle=2 bytes=1048576 pattern=deadbeef verified=1',
            'IGD GPU PASS operations=3 bytes=3145728','IGD GUEST status=0','IGD POWEROFF','[10.0] reboot: Power down'])
    def test_submission_mode_is_explicit_and_rejects_arbitrary_kernel_arguments(self):
        self.assertEqual(p.submission_arguments('guc'),'')
        self.assertEqual(p.submission_arguments('execlists'),' i915.enable_guc=0')
        with self.assertRaises(ValueError):p.submission_arguments('iommu=off')

    def test_runner_rejects_wrong_host_before_ssh(self):
        for arguments in [('--machine','spark-3'),('--target','x86_64')]:
            result=subprocess.run(['bash',str(p.ROOT/'scripts/remote.sh'),'intel-gpu-check',*arguments],capture_output=True,text=True)
            self.assertEqual(result.returncode,2)
            self.assertIn('requires --machine mind',result.stderr)
    def test_gpu_switch_rejects_wrong_actions_hosts_and_values_before_ssh(self):
        for arguments in [('build','--machine','mind','--gpu','intel'),
            ('run','--machine','spark-3','--gpu','intel'),('run','--machine','mind','--gpu','both')]:
            result=subprocess.run(['bash',str(p.ROOT/'scripts/remote.sh'),*arguments],capture_output=True,text=True)
            self.assertEqual(result.returncode,2)
            self.assertIn('--gpu requires',result.stderr)
    def test_host_readback_does_not_require_guest_shutdown(self):
        serial=self.serial().split('IGD GUEST')[0]
        result=p.validate_serial(serial,guest=False)
        self.assertFalse(result['shutdown'])
        with self.assertRaises(ValueError):p.validate_serial(serial)

    def test_host_only_runs_on_the_current_driver_without_assignment(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp)
            def run(probe, *, env, stdout, stderr, timeout):
                self.assertEqual(probe,directory/'gpu-probe')
                self.assertEqual(env['VK_DRIVER_FILES'],'/usr/share/vulkan/icd.d/intel_icd.json')
                stdout.write(self.serial().split('IGD GUEST')[0])
            with patch.object(p,'driver',return_value='i915'),patch.object(p,'run',side_effect=run),patch.object(p,'syswrite') as write:
                self.assertEqual(p.probe_host(directory)['verified_bytes'],3145728)
                write.assert_not_called()
            with patch.object(p,'driver',return_value='vfio-pci'),patch.object(p,'run') as command:
                with self.assertRaisesRegex(ValueError,'i915'):p.probe_host(directory)
                command.assert_not_called()

    def test_hardware_readback_and_shutdown(self):
        result=p.validate_serial(self.serial());self.assertEqual(result['verified_bytes'],3145728);self.assertTrue(result['shutdown'])
    def test_software_wrong_device_missing_duplicate_reordered_and_gpu_fault_reject(self):
        s=self.serial()
        bad=[s.replace('type=1','type=4'),s.replace('device=7d51','device=1234'),s.replace('status=0','status=1'),
             s.replace('deadbeef','00000000'),s.replace('reboot: Power down',''),s+'\nIGD GPU PASS operations=3 bytes=3145728',
             s+'\n[drm] GPU HANG',s.replace('IGD POWEROFF','IGD GUEST status=0')]
        lines=s.splitlines();lines[1],lines[2]=lines[2],lines[1];bad.append('\n'.join(lines))
        for serial in bad:
            with self.subTest(serial=serial),self.assertRaises(ValueError):p.validate_serial(serial)
    def test_host_default_domain_is_not_the_vfio_domain(self):
        state=dict(default_domain='identity',noiommu='disabled',unsafe_interrupts='N',iommu='/sys/devices/virtual/iommu/dmar0')
        p.validate_dma(state)
        for field,value in [('noiommu','enabled'),('noiommu','unknown'),('unsafe_interrupts','Y'),('iommu',''),('default_domain','unknown')]:
            with self.subTest(field=field),self.assertRaises(ValueError):p.validate_dma(dict(state,**{field:value}))

    def test_recovery_restores_driver_before_display_and_is_idempotent(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);p.write_json(directory/'host-before.json',dict(gdm=True))
            for initial in ('vfio-pci','i915'):
                state={'driver':initial};calls=[]
                def write(path,value):
                    calls.append((str(path),value))
                    if str(path).endswith('/unbind'):state['driver']=None
                    if str(path).endswith('/drivers_probe'):state['driver']='i915'
                def run(*args,**kwargs):
                    self.assertEqual(state['driver'],'i915');calls.append(args)
                with patch.object(p,'driver',side_effect=lambda:state['driver']),patch.object(p,'syswrite',side_effect=write),patch.object(p,'run',side_effect=run),patch.object(p,'active',return_value=True),patch.object(p,'validate_serial',return_value={}):
                    p.recover(directory)
                self.assertTrue((directory/'host-restored.json').is_file())
                self.assertEqual(calls[-2],('systemctl','start','gdm.service'))
                self.assertEqual(calls[-1],(directory/'gpu-probe',))
    def test_failed_host_gpu_check_keeps_display_restored_but_fails_qualification(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);p.write_json(directory/'host-before.json',dict(gdm=True))
            with patch.object(p,'driver',return_value='i915'),patch.object(p,'syswrite'),patch.object(p,'active',return_value=True),patch.object(p,'run') as run,patch.object(p,'validate_serial',side_effect=ValueError('readback failed')):
                with self.assertRaisesRegex(ValueError,'readback'):p.recover(directory)
                self.assertEqual(run.call_args_list[0].args,('systemctl','start','gdm.service'))
            self.assertFalse((directory/'host-restored.json').exists())

    def test_failed_rebind_does_not_claim_recovery(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);p.write_json(directory/'host-before.json',dict(gdm=True))
            with patch.object(p,'driver',return_value=None),patch.object(p,'syswrite'),patch.object(p,'run') as run:
                with self.assertRaisesRegex(RuntimeError,'restore'):p.recover(directory)
                run.assert_not_called()
            self.assertFalse((directory/'host-restored.json').exists())

class Assignment(unittest.TestCase):
    def exercise(self, body_error=False, recovery_error=False, guard_error=False, bind_error=False):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);(directory/'gpu-probe').touch();events=[]
            def run(*args,**kwargs):
                events.append(args)
                if args[0]=='systemd-run' and guard_error:raise RuntimeError('guard failure')
            def write(path,value):
                events.append(('syswrite',str(path),value))
                if str(path).endswith('/unbind') and bind_error:raise RuntimeError('unbind failure')
            def recover(path):
                events.append(('recover',path))
                if recovery_error:raise RuntimeError('recovery failure')
            error=None
            with patch.object(p,'VBT',directory/'host.vbt'),patch.object(p,'inspect',return_value={'gdm':True}),patch.object(p,'run',side_effect=run),patch.object(p,'syswrite',side_effect=write),patch.object(p,'driver',return_value='vfio-pci'),patch.object(p,'recover',side_effect=recover):
                try:
                    with p.assigned(directory,30):
                        events.append(('body',))
                        if body_error:raise RuntimeError('VM failure')
                except RuntimeError as caught:error=str(caught)
            outcome=json.loads((directory/'ownership-outcome.json').read_text()) if (directory/'ownership-outcome.json').exists() else None
            return events,error,outcome

    def test_guard_precedes_mutation_and_cleanup_follows_vm(self):
        events,error,outcome=self.exercise()
        self.assertIsNone(error);self.assertTrue(outcome['success'])
        self.assertEqual(events[0][0],'systemd-run')
        self.assertIn('--on-active=150s',events[0])
        self.assertEqual(events[1],('systemctl','stop','gdm.service'))
        names=[e[0] for e in events]
        self.assertLess(names.index('body'),names.index('recover'))
        self.assertEqual(events[-2][0:2],('systemctl','stop'))
        self.assertEqual(events[-1][0],'journalctl')

    def test_vm_and_partial_bind_failure_always_recover(self):
        for options in ({'body_error':True},{'bind_error':True}):
            events,error,outcome=self.exercise(**options)
            self.assertIsNotNone(error);self.assertFalse(outcome['success'])
            self.assertEqual(sum(e[0]=='recover' for e in events),1)

    def test_failed_guard_never_mutates_host(self):
        events,error,outcome=self.exercise(guard_error=True)
        self.assertEqual(error,'guard failure');self.assertIsNone(outcome)
        self.assertEqual(len(events),1)

    def test_failed_recovery_keeps_guard_armed_and_fails_result(self):
        events,error,outcome=self.exercise(recovery_error=True)
        self.assertEqual(error,'recovery failure');self.assertFalse(outcome['success'])
        self.assertEqual(outcome['recovery_error'],error)
        self.assertEqual(events[-1][0],'recover')

class RetainedOwnership(IntelFixture):
    def test_interrupted_hold_before_receipt_restores_linux(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(p,'HOLD',Path(tmp)/'absent.json'):
            directory=Path(tmp)
            p.write_json(directory/'host-before.json',dict(gdm=True,retain_vfio=True,capture_hold=True))
            with patch.object(p,'driver',return_value='i915'),patch.object(p,'syswrite'),patch.object(p,'run') as run,patch.object(p,'active',return_value=True),patch.object(p,'validate_serial',return_value={}):
                p.recover(directory)
                self.assertEqual(run.call_args_list[0].args,('systemctl','start','gdm.service'))
            self.assertTrue((directory/'host-restored.json').exists())

    def test_held_cleanup_does_not_rebind_or_start_linux(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp)
            p.write_json(directory/'host-before.json',dict(gdm=True,retain_vfio=True))
            with patch.object(p,'driver',return_value='vfio-pci'),patch.object(p,'syswrite') as write,patch.object(p,'run') as run:
                p.recover(directory)
                write.assert_not_called();run.assert_not_called()
            self.assertTrue(json.loads((directory/'host-retained.json').read_text())['success'])
            self.assertFalse((directory/'host-restored.json').exists())

    def test_lost_held_device_does_not_claim_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp)
            p.write_json(directory/'host-before.json',dict(retain_vfio=True))
            with patch.object(p,'driver',return_value='i915'),self.assertRaisesRegex(RuntimeError,'lost retained'):
                p.recover(directory)
            self.assertFalse((directory/'host-retained.json').exists())

    def test_held_vm_failure_keeps_guard_and_vfio_cleanup_without_host_mutations(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);(directory/'gpu-probe').touch()
            with patch.object(p,'VBT',directory/'host.vbt'),patch.object(p,'inspect',return_value=dict(gdm=False,retain_vfio=True)),patch.object(p,'driver',return_value='vfio-pci'),patch.object(p,'run') as run,patch.object(p,'syswrite') as write:
                with self.assertRaisesRegex(RuntimeError,'guest failed'):
                    with p.assigned(directory,30):raise RuntimeError('guest failed')
                write.assert_not_called()
                self.assertEqual(run.call_args_list[0].args[0],'systemd-run')
                self.assertFalse(any('gdm.service' in call.args for call in run.call_args_list))
            self.assertTrue((directory/'host-retained.json').exists())
            self.assertFalse(json.loads((directory/'ownership-outcome.json').read_text())['success'])

    def test_hold_receipt_cannot_escape_archive_or_select_another_device(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(p,'HOLD',Path(tmp)/'hold.json'),patch.object(p,'ROOT',Path(tmp)):
            directory=Path(tmp)/'target/xtask/logs/run-test';directory.mkdir(parents=True)
            p.write_json(directory/'host-before.json',dict(device=p.DEVICE,retain_vfio=True))
            p.write_json(p.HOLD,dict(device=p.DEVICE,directory=str(directory)))
            self.assertEqual(p.held_directory(),directory)
            for receipt in [dict(device='0000:04:00.0',directory=str(directory)),dict(device=p.DEVICE,directory=tmp)]:
                p.write_json(p.HOLD,receipt)
                with self.assertRaises(ValueError):p.held_directory()

    def test_release_failure_keeps_receipt_and_retry_restores_original_session(self):
        with tempfile.TemporaryDirectory() as tmp,patch.object(p,'HOLD',Path(tmp)/'hold.json'),patch.object(p,'ROOT',Path(tmp)):
            directory=Path(tmp)/'target/xtask/logs/run-test';directory.mkdir(parents=True)
            p.write_json(directory/'host-before.json',dict(device=p.DEVICE,retain_vfio=True,gdm=True))
            p.write_json(p.HOLD,dict(device=p.DEVICE,directory=str(directory)))
            with patch.object(p,'inspect'),patch.object(p,'recover',side_effect=RuntimeError('health failure')):
                with self.assertRaisesRegex(RuntimeError,'health failure'):p.release_device()
            self.assertTrue(p.HOLD.exists())
            with self.assertRaisesRegex(ValueError,'release pending'):p.inspect()
            with patch.object(p,'recover') as recover,patch.object(p.subprocess,'run',return_value=Mock(returncode=1)):
                self.assertFalse(p.release_device()['held']);recover.assert_called_once_with(directory)
            self.assertFalse(p.HOLD.exists())
            self.assertTrue(json.loads((directory/'host-before.json').read_text())['gdm'])

    def test_hold_and_release_reject_wrong_runner_before_ssh(self):
        for action in ['intel-gpu-hold','intel-gpu-release']:
            result=subprocess.run(['bash',str(p.ROOT/'scripts/remote.sh'),action,'--machine','spark-3'],capture_output=True,text=True)
            self.assertEqual(result.returncode,2)
            self.assertIn('requires --machine mind',result.stderr)

class NativeFixture(unittest.TestCase):
    def test_disabled_and_invalid_selection(self):
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'0'}):
            self.assertEqual(fixture.arguments(),[])
            self.assertEqual(fixture.verify(''),{'enabled':False})
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'yes'}),self.assertRaises(ValueError):fixture.enabled()

    def test_arguments_require_owner_and_keep_a2000_port_free(self):
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'}),patch.object(fixture,'_active',None):
            with self.assertRaises(RuntimeError):fixture.arguments()
            with patch.object(fixture,'_active',Path('/owned')):
                self.assertEqual(fixture.arguments(),['-device','vfio-pci,host=0000:00:02.0,bus=pcie.0,addr=0x6,x-igd-opregion=on,rombar=0,ats=off'])

    def test_stage_wiring_transfers_assigned_board_vbt(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {'ALUMINOS_INTEL_GPU': '1'}):
            owner = Path(tmp)
            esp = owner/'esp'
            esp.mkdir()
            config = esp/'limine.conf'
            config.write_text('/AluminOS\n')
            with patch.object(fixture, '_active', owner):
                (owner/'intel.vbt').write_bytes(b'invalid')
                with self.assertRaises(ValueError):
                    fixture.stage_wiring(esp)
                self.assertEqual(config.read_text(), '/AluminOS\n')
                data = b'$VBT' + bytes(32)
                (owner/'intel.vbt').write_bytes(data)
                fixture.stage_wiring(esp)
                self.assertEqual((esp/'intel.vbt').read_bytes(), data)
                self.assertIn('module_string: aluminos-intel-vbt-v1', config.read_text())

    def test_missing_qemu_fails_before_assignment(self):
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'}),patch.object(fixture,'QEMU',Path('/missing/qemu')),patch.object(p,'assigned') as assign:
            with self.assertRaisesRegex(ValueError,'Missing Intel QEMU executable'):
                with fixture.assignment(Path('/unused'),30):self.fail('unverified QEMU admitted')
            assign.assert_not_called()

    def test_real_pid_identity_retained_until_reaped(self):
        with tempfile.TemporaryDirectory() as tmp,patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'}),patch.object(fixture,'_active',Path(tmp)):
            process=Mock(pid=os.getpid());process.poll.return_value=None
            fixture.started(process);owner=Path(tmp)/'qemu-owner.json'
            self.assertEqual(json.loads(owner.read_text())['pid'],os.getpid())
            with self.assertRaises(RuntimeError):fixture.reaped(process)
            self.assertTrue(owner.exists())
            process.poll.return_value=0;fixture.reaped(process);self.assertFalse(owner.exists())

    def test_gpu_execution_requires_ppgtt_readback_and_context_event(self):
        claim='AluminOS: Intel PCI ownership=flr id=8086:7d51 bdf=00:06.0 bar0-bytes=16777216 command=0'
        ggtt='AluminOS: Intel GGTT initialized table-bytes=8388608 address-bytes=4294967296 readback=verified bme=admitted'
        backing='AluminOS: Intel GuC backing version=70.53.0 firmware-bytes=323584 signature-bytes=4096 ggtt=02000000,02100000 upload=not-started'
        discovery='AluminOS: Intel GuC discovery ads-bytes=8417280 log-bytes=16384 params=verified engines=1 upload=not-started'
        ready='AluminOS: Intel GuC firmware=ready version=70.53.0 status=0x8000f034 submissions=0'
        hwconfig='AluminOS: Intel GuC HWCONFIG bytes=36 data=Summary { entries: 3, max_slices: 2, max_dss: 8, max_eus_per_dss: 16 } response=verified\nAluminOS: Intel GuC HWCONFIG raw='+__import__('struct').pack('<9I',1,1,2,2,1,8,3,1,16).hex()
        ct='AluminOS: Intel GuC CTB enabled bytes=24576 pat=3 submissions=0'
        reply='AluminOS: Intel GuC CTB response=Reply { fence: 1, kind: Failure, data: 97, words: 2, next_head: 2 } gpu-commands=0'
        topology='AluminOS: Intel topology=Topology { raw: Raw { gmd: 51544068, geometry: 255, compute: 255, eu: 255 }, arch: 12, release: 74, step: 4, geometry_dss: 8, compute_dss: 8, eu_mask: 65535, total_eus: 128 }'
        registered='AluminOS: Intel RCS registration=Reply { fence: 2, kind: Success, data: 0, words: 2, next_head: 4 } context=1 scheduled=0'
        completed='AluminOS: Intel RCS scheduled=Reply { fence: 0, kind: Event, data: 4098, words: 4, next_head: 10 } context=1 completion=0x51c0ffee high=0 gpu-commands=1 log-pending=true'
        irq='AluminOS: Intel RCS IRQ count=1 identity=0x80000001 msi=disabled source=masked'
        retired='AluminOS: Intel RCS disabled=Reply { fence: 0, kind: Event, data: 4098, words: 4, next_head: 14 } deregistered=Reply { fence: 0, kind: Event, data: 17920, words: 3, next_head: 17 } context=1 backing=retained'
        spaces='AluminOS: Intel RCS fence-gpu=0x07400000 space=ggtt batch-space=ppgtt'
        repeated=[f'AluminOS: Intel RCS repeat={i} completion={0x51c0ffee+i-1:#x} high=0 irq-count=1 identity=0x80000001 tail={i*160} context=1' for i in (2,3)]
        batches=[f'AluminOS: Intel RCS batch={i} value={0xba7c0000+i:#x} gpu={0x101000+(i-1)*64:#x} ppgtt=read-only' for i in (1,2,3)]
        tlb=[f'AluminOS: Intel RCS tlb-before={i} sequence={i*3-1} reply=Reply {{ fence: 0, kind: Event, data: 28673, words: 3, next_head: {17+(i-2)*11} }} mode=heavy cache-flush=1' for i in (2,3)]
        remap=[f'AluminOS: Intel RCS remap={i} old-value={0xba7c0000+i-1:#x} disabled=Reply {{ fence: 0, kind: Event, data: 4098, words: 4, next_head: {14+(i-2)*11} }} resumed=Reply {{ fence: 0, kind: Event, data: 4098, words: 4, next_head: {21+(i-2)*11} }} ppgtt=cleaned backing=retained' for i in (2,3)]
        stream='AluminOS: Intel RCS stream count=40 sequence=0x100000028 tail=2880 wraps=1 fence-bits=64 irq=each batch-value=0xba7c0003'
        provider='AluminOS: Intel ANV provider address-space-switch=verified zero-bytes=8589934592 zero-ends=verified fallback=verified rebind=verified fence-irq=verified c-owner=not-started'
        serial='\n'.join([claim,ggtt,backing,discovery,ready,hwconfig,topology,ct,reply,registered,completed,irq,spaces,*tlb,*remap,*repeated,*batches,stream,provider,retired])
        with patch.dict(os.environ,{'ALUMINOS_INTEL_GPU':'1'}):
            self.assertEqual(fixture.verify(serial),{'enabled':True,'pci_claim':True,'ggtt_readback':True,'firmware_backing':True,'guc_ready':True,'hwconfig_readback':True,'topology_readback':True,'ctb_registered':True,'ctb_exchange':True,'rcs_registered':True,'gpu_commands':True,'rcs_irq':True,'rcs_retired':True,'rcs_batches':3,'rcs_tlb':2,'rcs_remaps':2,'rcs_stream':40,'rcs_wraps':1,'anv_provider':True})
            # GuC power control can use transport slots before RCS admission.
            shifted=serial.replace(reply,reply.replace('fence: 1','fence: 4').replace('next_head: 2','next_head: 10'))
            shifted=shifted.replace(registered,registered.replace('fence: 2','fence: 5').replace('next_head: 4','next_head: 12'))
            shifted=shifted.replace('sequence=8','sequence=11').replace('sequence=5','sequence=8')
            self.assertEqual(fixture.verify(shifted),fixture.verify(serial))
            for bad in ['',claim,ggtt,serial+'\n'+serial,serial+'\n'+ggtt,
                        serial.replace(stream,''),serial+'\n'+stream,
                        serial.replace(provider,''),serial+'\n'+provider,
                        serial.replace('address-space-switch=verified','address-space-switch=failed'),serial.replace('8589934592','4096'),
                        serial.replace('fallback=verified','fallback=missing'),serial.replace('zero-ends=verified','zero-ends=missing'),
                        serial.replace('rebind=verified','rebind=missing'),
                        serial.replace('count=40','count=39'),serial.replace('0x100000028','0x28'),
                        serial.replace('tail=2880','tail=5848'),serial.replace('wraps=1','wraps=0'),
                        serial.replace('irq=each','irq=missing'),
                        serial.replace('command=0','command=4'),serial.replace('06.0','02.0'),
                        serial.replace('8388608','2097152'),serial.replace('4294967296','1073741824'),
                        serial.replace('readback=verified','readback=failed'),serial.replace('bme=admitted','bme=off'),
                        serial.replace(backing,''),serial+'\n'+backing,serial.replace('323584','4096'),
                        serial.replace('70.53.0','70.52.0'),serial.replace(discovery,''),serial.replace(ready,''),
                        serial+'\n'+ready,serial.replace('0x8000f034','0x0000f034'),
                        serial.replace('0x8000f034','0x8000f035'),serial.replace('8417280','4096'),
                        serial.replace(hwconfig,''),serial+'\n'+hwconfig,serial.replace('bytes=36','bytes=40'),
                        serial.replace('entries: 3','entries: 4'),serial.replace('max_dss: 8','max_dss: 16'),
                        serial.replace(ct,''),serial+'\n'+ct,serial.replace('pat=3','pat=2'),
                        serial.replace('24576','4096'),serial.replace(reply,''),serial+'\n'+reply,
                        serial.replace('fence: 1','fence: 2'),serial.replace('kind: Failure','kind: Success'),
                        serial.replace('data: 97','data: 0'),serial.replace('data: 97','data: 4294967295'),
                        serial.replace('words: 2','words: 3'),serial.replace('next_head: 2','next_head: 4096'),
                        serial.replace(topology,''),serial+'\n'+topology,serial.replace('geometry: 255','geometry: 0'),
                        serial.replace('eu: 255','eu: 1'),serial.replace('total_eus: 128','total_eus: 64'),
                        serial.replace('release: 74','release: 70'),serial.replace(registered,''),serial+'\n'+registered,
                        serial.replace('context=1','context=2'),serial.replace('kind: Success','kind: Failure'),
                        serial.replace('fence: 2','fence: 0'),serial.replace('next_head: 4','next_head: 4096'),
                        serial.replace('data: 0','data: 1'),serial.replace('engines=1','engines=0'),
                        serial.replace(completed,''),serial+'\n'+completed,
                        serial.replace('0x51c0ffee','0x0'),serial.replace('high=0','high=1'),
                        serial.replace('data: 4098','data: 32771'),serial.replace('kind: Event','kind: Success'),
                        serial.replace('gpu-commands=1','gpu-commands=0'),serial.replace('next_head: 10','next_head: 4096'),
                        serial.replace('fence: 0','fence: 65536'),serial.replace(irq,''),serial+'\n'+irq,
                        serial.replace('count=1','count=0'),serial.replace('0x80000001','0x80010001'),
                        serial.replace('msi=disabled','msi=enabled'),serial.replace('source=masked','source=enabled'),serial.replace(retired,''),serial+'\n'+retired,
                        serial.replace('data: 17920','data: 4098'),serial.replace('next_head: 17','next_head: 4096'),
                        serial.replace('backing=retained','backing=reclaimed'),serial.replace(spaces,''),serial+'\n'+spaces,
                        serial.replace(repeated[0],''),serial+'\n'+repeated[1],serial.replace(batches[1],''),
                        serial.replace('0x51c0ffef','0x51c0ffee'),serial.replace('0xba7c0002','0xba7c0001'),
                        serial.replace('tail=320','tail=160'),serial.replace('0x101040','0x101000'),
                        serial.replace(tlb[0],''),serial+'\n'+tlb[1],serial.replace('sequence=8','sequence=5'),
                        serial.replace('cache-flush=1','cache-flush=0'),serial.replace('mode=heavy','mode=lite'),
                        serial.replace('data: 28673','data: 4098'),serial.replace('next_head: 28','next_head: 4096'),
                        serial.replace(remap[0],''),serial+'\n'+remap[1],serial.replace('old-value=0xba7c0002','old-value=0xba7c0003'),
                        serial.replace('ppgtt=cleaned','ppgtt=dirty'),serial.replace('resumed=Reply','resumed=Missing'),
                        serial.replace('ppgtt=read-only','ppgtt=read-write'),serial+'\n'+batches[0]]:
                with self.assertRaises(ValueError):fixture.verify(bad)

if __name__=='__main__':unittest.main()
