import json
from itertools import product
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch
import usb_input


class Usb(unittest.TestCase):
    def test_composite_pipewire_uses_invoking_session_under_sudo(self):
        with patch.object(usb_input.os,'getuid',return_value=0),patch.dict(os.environ,{'SUDO_UID':'1000'}):
            self.assertEqual(usb_input.composite_session_uid(),1000)
        with patch.object(usb_input.os,'getuid',return_value=1001),patch.dict(os.environ,{'SUDO_UID':'1000'}):
            self.assertEqual(usb_input.composite_session_uid(),1001)

    def test_composite_audio_accepts_already_drained_parallel_cycles_without_rewinding_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory=Path(tmp);https=directory/'https';https.mkdir();nonce='a'*32
            (https/'https-nonce').write_text(nonce)
            gate=https/'usb-audio-next.json';gate.write_text(json.dumps({'nonce':nonce,'cycle':3}))
            for cycle in range(1,4):
                (https/f'usb-audio-result-{cycle}.json').write_text(json.dumps({'nonce':nonce,'cycle':cycle,'ended':True}))
            text='USB audio closed submitted=24000 completed=24000 nonzero=1 result=0 clock=transfer\n'
            usb_input.exercise_audio(lambda:text*3,directory,time.monotonic()+1,composite=True)
            self.assertEqual(json.loads(gate.read_text()),{'nonce':nonce,'cycle':3})
            with self.assertRaises(ValueError):usb_input.exercise_audio(lambda:text*4,directory,time.monotonic()+1,composite=True)

    def test_pair_worker_selection_survives_sudo_environment_filtering(self):
        with patch.dict(os.environ,{},clear=True):
            command=usb_input.composite_worker_command('audio-storage-pair',1000,Path('/tmp/disk.raw'))
            self.assertEqual(command[:4],['sudo','-n','python3','-B'])
            self.assertEqual(command[-3:],['--serve','1000','--two-disks'])
            self.assertTrue(command[4].endswith('/usbip_worker.py'))
            single=usb_input.composite_worker_command('audio-storage',1000,Path('/tmp/disk.raw'))
            self.assertNotIn('--two-disks',single)
            gadget=usb_input.composite_worker_command('hid-storage',1000,Path('/tmp/disk.raw'))
            self.assertEqual(gadget[-1],'/tmp/disk.raw')

    def test_composite_interleaving_requires_audio_brackets_for_every_function(self):
        import copy
        events=[dict(order=i,time_ns=i*1_000_000,endpoint=ep,direction=d,bytes=n,nonzero=True)
                for i,(ep,d,n) in enumerate(((1,0,192),(2,0,512),(2,1,512),(3,1,8),(1,0,192)))]
        trace={'events':events,'overflow':False}
        self.assertTrue(usb_input.verify_composite_interleaving(trace)['verified'])
        with self.assertRaises(ValueError):usb_input.verify_composite_interleaving(trace,second=True)
        for mutation in range(7):
            bad=copy.deepcopy(trace)
            if mutation==0:bad['overflow']=True
            elif mutation==1:bad['events'][4]['time_ns']=101_000_000
            elif mutation==2:bad['events'][0]['nonzero']=False
            elif mutation==3:bad['events'][3]['bytes']=0
            elif mutation==4:bad['events'][2]['bytes']=13
            elif mutation==5:bad['events'][1]['order']=8
            else:bad['events'][1]['time_ns']=-1
            with self.subTest(mutation=mutation),self.assertRaises(ValueError):usb_input.verify_composite_interleaving(bad)

    def test_composite_pcm_requires_three_complete_clips(self):
        import math,struct
        clip=[round(round(8192*math.sin(2*math.pi*440*i/48000))*(.5*(1-math.cos(2*math.pi*i/960)) if i<480 else 1)) for i in range(96000)]
        cycle=bytes(256)+b''.join(struct.pack('<hh',v,-v) for v in clip)+bytes(256)
        self.assertTrue(usb_input.verify_composite_pcm(cycle*3)['sample_sequence_verified'])
        for bad in (cycle,cycle*2,cycle*3+b'x',cycle*2+cycle[:10000],cycle*3+struct.pack('<hh',8,-8)*256):
            with self.assertRaises(ValueError):usb_input.verify_composite_pcm(bad)

    def test_native_composite_owns_audio_and_storage(self):
        with patch.dict(os.environ, {'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_COMPOSITE':'audio-storage'}, clear=True):
            self.assertTrue(usb_input.composite_enabled())
            self.assertIn('qemu-xhci,id=usb,p2=6,p3=4',usb_input.arguments())
            for option in ('ALUMINOS_USB_AUDIO','ALUMINOS_USB_STORAGE'):
                with patch.dict(os.environ,{option:'1'}),self.assertRaises(ValueError):usb_input.arguments()

    def test_composite_reserves_dedicated_port_and_validates_option(self):
        with patch.dict(os.environ, {'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_COMPOSITE':'1'}, clear=True):
            self.assertIn('qemu-xhci,id=usb,p2=6,p3=4', usb_input.arguments())
            self.assertTrue(usb_input.composite_enabled())
        for value in ('2','true',''):
            with patch.dict(os.environ, {'ALUMINOS_USB_COMPOSITE':value}), self.assertRaises(ValueError):
                usb_input.composite_enabled()
        with patch.dict(os.environ, {'ALUMINOS_USB_INPUT':'0','ALUMINOS_USB_COMPOSITE':'1'}), self.assertRaises(ValueError):
            usb_input.composite_enabled()
        with patch.dict(os.environ, {}, clear=True):
            self.assertIsNone(usb_input.exercise_composite(None,None,None,None))

    def test_mixed_composite_owns_its_storage_workload(self):
        with patch.dict(os.environ, {'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_COMPOSITE':'hid-storage'}, clear=True):
            self.assertTrue(usb_input.composite_enabled())
            self.assertIn('qemu-xhci,id=usb,p2=6,p3=4',usb_input.arguments())
            with patch.dict(os.environ, {'ALUMINOS_USB_STORAGE':'1'}), self.assertRaises(ValueError):
                usb_input.arguments()

    def test_two_controllers_split_input_and_require_both_owners_to_join(self):
        with patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_CONTROLLERS':'2'},clear=True):
            args=usb_input.arguments()
            self.assertIn('qemu-xhci,id=usbkeys,p2=1,p3=0',args)
            self.assertIn('usb-kbd,id=usb-keyboard,bus=usbkeys.0,port=1',args)
            self.assertIn('usb-mouse,id=usb-pointer,bus=usb.0,port=2',args)
            starts='USB service started home=0\nUSB service started home=0\n'
            stops='usb-shutdown completed\nUSB service joined=1 result=PASS\n'
            self.assertEqual(usb_input.verify_service(starts+stops*2)['owners'],2)
            for count in (0,1,2,3):self.assertEqual(usb_input.controllers_stopped(stops*count),count==2)
            for bad in (starts+stops,starts.replace('USB service started home=0\n','',1)+stops,starts+stops*2+'USB service started home=1\n'):
                with self.assertRaises(RuntimeError):usb_input.verify_service(bad)
        for value in ('0','3','-1',''):
            with patch.dict(os.environ,{'ALUMINOS_USB_CONTROLLERS':value}),self.assertRaises(ValueError):usb_input.controller_count()
        with patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'0','ALUMINOS_USB_CONTROLLERS':'2'}),self.assertRaises(ValueError):usb_input.arguments()

    def test_network_selection_is_runtime_only_and_rejects_duplicate_or_invalid(self):
        for mode in ('auto','cdc','rndis'):
            with self.subTest(mode=mode),patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_NETWORK':'1','ALUMINOS_USB_NETWORK_MODE':mode}),tempfile.TemporaryDirectory() as tmp:
                esp=Path(tmp);config=esp/'limine.conf';config.write_text('base\n')
                usb_input.stage_network_selection(esp)
                self.assertEqual(config.read_text(),'base\n'+('' if mode=='auto' else usb_input.NETWORK_MODULE))
                if mode!='auto':
                    self.assertEqual((esp/'usb-network-selection').read_bytes(),(mode+'\n').encode())
                    with self.assertRaisesRegex(ValueError,'already installed'):usb_input.stage_network_selection(esp)
        for env in ({'ALUMINOS_USB_NETWORK_MODE':'invalid'},{'ALUMINOS_USB_NETWORK_MODE':'rndis','ALUMINOS_USB_NETWORK':'0'}):
            with patch.dict(os.environ,env),self.assertRaises(ValueError):usb_input.network_mode()

    def test_explicit_network_verification_checks_each_replacement_protocol(self):
        lifecycle='USB service started home=0\nusb-shutdown completed\nUSB service joined=1 result=PASS\n'
        prefix='USB owners registered count=1\nHTTP worker job published home=0\nHTTP network transport=usb home=0\n'
        with patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_NETWORK':'1','ALUMINOS_USB_NETWORK_MODE':'rndis','ALUMINOS_USB_AUDIO':'0'}):
            records=''.join(f'USB network client published device={i} mode=rndis\n' for i in range(4))
            self.assertTrue(usb_input.verify_service(prefix+records+lifecycle,http=True)['verified'])
            for bad in (records.replace('mode=rndis','mode=cdc',1),records.splitlines(True)[0],records+records):
                with self.assertRaisesRegex(RuntimeError,'protocol selection'):usb_input.verify_service(prefix+bad+lifecycle,http=True)

    def test_audio_sequence_rejects_lost_repeated_and_corrupted_samples(self):
        import math
        source=[round(8192*math.sin(2*math.pi*440*i/48000))*(.5*(1-math.cos(2*math.pi*i/960)) if i<480 else 1) for i in range(24000)]
        attenuated=[int(x*240/255) for x in source]
        good=[0]*96+attenuated+[0]*480
        result=usb_input.verify_audio_samples(good,[-x for x in good])
        self.assertTrue(result['sample_sequence_verified'])
        self.assertEqual((result['leading_silence_frames'],result['trailing_silence_frames']),(96,480))
        variants={
            'tail':attenuated[:-48],
            'tail_hidden_by_silence':attenuated[:-48]+[0]*480,
            'lost_packet':attenuated[:4800]+attenuated[4848:]+[0]*480,
            'repeated_packet':attenuated[:4800]+attenuated[4752:],
            'lost_whole_periods':attenuated[:4800]+attenuated[6000:]+[0]*1200,
            'repeated_whole_periods':attenuated[:4800]+attenuated[3600:],
            'silence_inside':attenuated[:4800]+[0]*48+attenuated[4800:],
            'wrong_phase':attenuated[1:]+attenuated[:1],
            'corrupt_sample':attenuated[:1234]+[30000]+attenuated[1235:],
        }
        for name,left in variants.items():
            with self.subTest(name=name),self.assertRaisesRegex(ValueError,'PCM sequence'):
                usb_input.verify_audio_samples(left,[-x for x in left])
        with self.assertRaisesRegex(ValueError,'PCM sequence'):
            usb_input.verify_audio_samples(attenuated,attenuated)

    def test_virtio_capture_uses_completed_buffers_at_contiguous_clip_boundaries(self):
        import math
        clip = [int(round(8192*math.sin(2*math.pi*440*i/48000)) *
                    (.5*(1-math.cos(2*math.pi*i/960)) if i<480 else 1)) for i in range(24000)]
        left = clip*3 + [0]*480
        right = [-x for x in left]
        receipts = ''.join(f'AUDIO-CONSUMER end frames={n} completed={n} nonzero=47910\n'
                           for n in (24000,24000,24480))
        cycles = usb_input.verify_virtio_audio_cycles(receipts,left,right)
        self.assertEqual([c['trailing_silence_frames'] for c in cycles],[0,0,480])
        for bad in (receipts.replace('completed=24000','completed=23999',1), receipts*2):
            with self.assertRaises(ValueError):
                usb_input.verify_virtio_audio_cycles(bad,left,right)
        with self.assertRaises(ValueError):
            usb_input.verify_virtio_audio_cycles(receipts,left+[0],right+[0])
        right[24001+12000]=30000
        with self.assertRaises(ValueError):
            usb_input.verify_virtio_audio_cycles(receipts,left,right)

    def test_mixer_requires_two_continuous_sources_with_independent_gain(self):
        import math
        frames = 24000
        clip = [int(round(8192 * math.sin(2 * math.pi * 440 * i / 48000)) *
                    (.5 * (1 - math.cos(2 * math.pi * i / 960)) if i < 480 else 1))
                for i in range(frames)]
        receipts = f'AUDIO-CONSUMER end frames={frames} completed={frames} nonzero=47000\n' * 3
        for fault in (None, 'sequential', 'gap', 'phase', 'gain', 'master'):
            left, right = [], []
            for cycle, amplitude in enumerate((0, 4095, 2047)):
                for i, browser in enumerate(clip):
                    phase = i + (1 if fault == 'phase' and i >= 12480 else 0)
                    tone = amplitude if phase % 48 < 24 else -amplitude
                    if cycle == 2:
                        if fault == 'sequential' or (fault == 'gap' and 4800 <= i < 5280):
                            tone = 0
                        elif fault == 'gain':
                            tone *= 2
                        elif fault == 'master':
                            browser //= 2
                    left.append(browser + tone)
                    right.append(-browser + tone)
            with self.subTest(fault=fault):
                if fault is None:
                    reports = usb_input.verify_virtio_audio_cycles(receipts, left, right, mixed=True)
                    self.assertEqual([r['overlap_frames'] for r in reports[1:]], [frames, frames])
                else:
                    with self.assertRaises(ValueError):
                        usb_input.verify_virtio_audio_cycles(receipts, left, right, mixed=True)

    def test_audio_navigation_wait_requires_fresh_success(self):
        with tempfile.TemporaryDirectory() as temporary,patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_AUDIO='1'):
            directory=Path(temporary);(directory/'https').mkdir();nonce='b'*32
            (directory/'https/https-nonce').write_text(nonce);calls=[]
            line='USB audio closed submitted=25920 completed=25920 nonzero=47910 result=0 clock=transfer\n'
            def progress():
                cycle=len(calls)+1
                if cycle>1:self.assertEqual(json.loads((directory/'https/usb-audio-next.json').read_text()),{'nonce':nonce,'cycle':cycle})
                calls.append(cycle)
                (directory/f'https/usb-audio-result-{cycle}.json').write_text(json.dumps({'nonce':nonce,'cycle':cycle,'ended':True}))
                return line*cycle
            usb_input.exercise_audio(progress,directory,time.monotonic()+1);self.assertEqual(calls,[1,2,3])
            path=directory/'https/usb-audio-result-1.json';path.write_text(json.dumps({'nonce':'x'*32,'cycle':1,'ended':True}))
            with self.assertRaisesRegex(ValueError,'fixture failed'):usb_input.exercise_audio(lambda:None,directory,time.monotonic()+1)
            path.write_text(json.dumps({'nonce':nonce,'cycle':1,'ended':True}))
            with self.assertRaisesRegex(ValueError,'did not drain'):usb_input.exercise_audio(lambda:line.replace('completed=25920','completed=24000'),directory,time.monotonic()+1)
            with self.assertRaisesRegex(ValueError,'unexpected'):usb_input.exercise_audio(lambda:line*2,directory,time.monotonic()+1)
            path.unlink()
            with self.assertRaisesRegex(TimeoutError,'navigation'):usb_input.exercise_audio(lambda:None,directory,time.monotonic()-1)

    def test_audio_output_requires_media_receipt_usb_pcm_and_actual_stereo_tone(self):
        import array,math,wave,sys
        with tempfile.TemporaryDirectory() as temporary,patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_AUDIO='1'):
            directory=Path(temporary);(directory/'https').mkdir();nonce='c'*32
            (directory/'https/https-nonce').write_text(nonce)
            for cycle in range(1,4):
                receipt=directory/f'https/usb-audio-result-{cycle}.json';receipt.write_text(json.dumps({'nonce':nonce,'cycle':cycle,'ended':True}))
            serial='USB audio timing periods=54 first_submit_ns=100 last_complete_ns=550000100 max_idle_ns=2500000 underruns=53 restarts=0 first_restart_packets=0 clock=transfer\nUSB audio closed submitted=25920 completed=25920 nonzero=47000 result=0 clock=transfer\n'
            (directory/'serial.log').write_text(serial*3)
            def capture(mono=False,empty=False,copies=3):
                samples=array.array('h')
                for frame in range(0 if empty else 24000):
                    value=round(round(8192*math.sin(2*math.pi*440*frame/48000))*(.5*(1-math.cos(2*math.pi*frame/960)) if frame<480 else 1));samples.extend((value,value if mono else -value))
                samples=(samples+array.array('h',[0]*3840))*copies
                if sys.byteorder!='little':samples.byteswap()
                with wave.open(str(directory/'usb-audio.wav'),'wb') as w:
                    w.setnchannels(2);w.setsampwidth(2);w.setframerate(48000);w.writeframes(samples.tobytes())
                import struct
                (directory/'usb-audio-writes.bin').write_bytes(b'AWTRACE1'+struct.pack('=QQQQ',1,2,44,len(samples)*2))
            capture();result=usb_input.verify_audio(directory);self.assertTrue(result['verified']);self.assertFalse(result['continuity_verified']);self.assertAlmostEqual(result['frequency_hz'],440,delta=1)
            self.assertEqual(result['leases_verified'],3)
            self.assertEqual(result['owner_timing'][0]['ring_underruns'],53)
            self.assertTrue(result['transport_starvation_free'])
            (directory/'serial.log').write_text(serial.replace('restarts=0 first_restart_packets=0','restarts=1 first_restart_packets=10')*3)
            self.assertFalse(usb_input.verify_audio(directory)['transport_starvation_free'])
            (directory/'serial.log').write_text(serial*3)
            for bad in [serial.replace('periods=54','periods=53'),serial.replace('first_submit_ns=100','first_submit_ns=999999999'),serial.replace('restarts=0','restarts=1'),serial.replace('first_restart_packets=0','first_restart_packets=1'),serial.replace('restarts=0 first_restart_packets=0','restarts=1 first_restart_packets=541')]:
                (directory/'serial.log').write_text(bad*3)
                with self.assertRaisesRegex(ValueError,'timing counters'):usb_input.verify_audio(directory)
            (directory/'serial.log').write_text(serial.split('\n',1)[1]*3)
            with self.assertRaisesRegex(ValueError,'timing evidence'):usb_input.verify_audio(directory)
            (directory/'serial.log').write_text(serial*3)
            for copies in (1,2,4):
                capture(copies=copies)
                with self.assertRaisesRegex(ValueError,'three separate'):usb_input.verify_audio(directory)
            capture(mono=True)
            with self.assertRaisesRegex(ValueError,'polarity'):usb_input.verify_audio(directory)
            capture(empty=True)
            with self.assertRaisesRegex(ValueError,'lacks'):usb_input.verify_audio(directory)
            receipt.write_text(json.dumps({'nonce':'d'*32,'ended':True}))
            with self.assertRaisesRegex(ValueError,'playback'):usb_input.verify_audio(directory)

    def test_audio_uses_recording_backend_and_separate_full_speed_port(self):
        with tempfile.TemporaryDirectory() as directory,patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_AUDIO':'1','ALUMINOS_USB_NETWORK':'1'},clear=True):
            args=usb_input.arguments();audio=usb_input.audio_arguments(directory)
            self.assertIn('qemu-xhci,id=usb,p2=5,p3=4',args)
            self.assertIn('usb-audio,id=usb-audio,bus=usb.0,port=5,audiodev=usb-audio-backend,buffer=6144',audio)
            self.assertIn(f'wav,id=usb-audio-backend,timer-period=1000,path={Path(directory).resolve()}/usb-audio.wav,out.frequency=48000,out.channels=2,out.format=s16',audio)
            good='USB service started home=0\nusb-shutdown completed\nUSB service joined=1 result=PASS\n'
            with self.assertRaisesRegex(RuntimeError,'audio PCM publication'):usb_input.verify_service(good)
            self.assertTrue(usb_input.verify_service('USB audio client published device=1\n'+good)['verified'])
            with self.assertRaisesRegex(ValueError,'separator'):usb_input.audio_arguments(Path(directory)/'bad,path')
        for enabled,value in [('0','1'),('1','yes')]:
            with patch.dict(os.environ,ALUMINOS_USB_INPUT=enabled,ALUMINOS_USB_AUDIO=value):
                with self.assertRaises(ValueError):usb_input.arguments()
        with patch.dict(os.environ,ALUMINOS_USB_AUDIO='0'):
            self.assertEqual(usb_input.audio_arguments('/unused'),[])

    def test_network_uses_separate_backend_and_requires_usb_owner(self):
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_NETWORK='1'):
            args=usb_input.arguments();self.assertIn('user,id=usbnet0',args)
            self.assertIn('usb-net,id=usb-network,bus=usb.0,port=4,netdev=usbnet0,mac=52:54:00:12:34:57',args)
        for enabled,value in [('0','1'),('1','yes')]:
            with patch.dict(os.environ,ALUMINOS_USB_INPUT=enabled,ALUMINOS_USB_NETWORK=value):
                with self.assertRaises(ValueError):usb_input.arguments()

    def test_controller_speed_selection_is_explicit(self):
        for speed,ports in [('super',4),('high',0)]:
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_SPEED=speed):
                self.assertEqual(usb_input.arguments()[1],f'qemu-xhci,id=usb,p2=4,p3={ports}')
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_SPEED='full'):
            with self.assertRaises(ValueError):usb_input.arguments()
    def test_storage_rejects_wrong_observed_speed_before_injection(self):
        for speed,observed in [('high',5000),('super',480)]:
            calls=[]
            class Qmp:
                def call(self,command,args):
                    calls.append(command);return f'Port 3, Speed {observed} Mb/s, ID: usb-disk'
            with patch.dict(os.environ,ALUMINOS_USB_SPEED=speed),tempfile.TemporaryDirectory() as directory:
                with self.assertRaisesRegex(RuntimeError,'speed does not match'):
                    usb_input.remove_storage_during_read(Qmp(),lambda:'',time.monotonic()+1,Path(directory))
                self.assertEqual(calls,['human-monitor-command'])
    def test_storage_model_selects_same_two_lun_fixture(self):
        for model in ('bot','uas'):
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1',ALUMINOS_USB_STORAGE_MODEL=model,ALUMINOS_USB_STORAGE_CANCEL='0'),tempfile.TemporaryDirectory() as directory:
                path=Path(directory);args=usb_input.storage_arguments(path)
                self.assertIn(f'usb-{model},id=usb-disk,bus=usb.0,port=3',args)
                self.assertEqual(sum('scsi-hd,drive=' in a for a in args),2)
                for lun in range(2):self.assertEqual((path/f'usb-lun{lun}.raw').read_bytes(),usb_input.storage_fixture())
        with patch.dict(os.environ,ALUMINOS_USB_STORAGE_MODEL='cdrom'):
            with self.assertRaises(ValueError):usb_input.storage_model()
    def test_uas_shutdown_waits_for_data_not_status_pipe(self):
        state={'text':'USB storage directory ready\n'}
        class Qmp:
            def call(self,command,args):
                if command=='input-send-event':state['text']+='USB bulk pending slot=2 endpoint=7 bytes=512\n'
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1',ALUMINOS_USB_STORAGE_MODEL='uas',ALUMINOS_USB_STORAGE_CANCEL='1'),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
            path=Path(directory);usb_input.prepare_storage_shutdown(Qmp(),lambda:state['text'],time.monotonic()+1,path)
            self.assertTrue(json.loads((path/'usb-storage-cancel-pending.json').read_text())['pending_read'])
    def test_high_speed_uas_cancel_waits_for_ready_status(self):
        state={'text':'USB storage directory ready\n'}
        class Qmp:
            def call(self,command,args):
                if command=='input-send-event':state['text']+='USB bulk pending slot=3 endpoint=5 bytes=268\n'
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1',ALUMINOS_USB_STORAGE_MODEL='uas',ALUMINOS_USB_SPEED='high',ALUMINOS_USB_STORAGE_CANCEL='1'),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
            path=Path(directory);usb_input.prepare_storage_shutdown(Qmp(),lambda:state['text'],time.monotonic()+1,path)
            self.assertTrue(json.loads((path/'usb-storage-cancel-pending.json').read_text())['pending_read'])
    def test_hotplug_accounts_for_retained_cancel_disk(self):
        for storage,cancel,expected in [('0','0',(0,0)),('1','0',(2,2)),('1','1',(1,0))]:
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE=storage,ALUMINOS_USB_STORAGE_CANCEL=cancel):
                self.assertEqual(usb_input.storage_topology_counts(),expected)
    def test_pending_shutdown_requires_fresh_data_and_rejects_early_completion(self):
        for fault in ('none','stale','completed','timeout'):
            state={'text':'USB storage directory ready\n'+('USB bulk pending slot=2 endpoint=3 bytes=512\n' if fault=='stale' else '')};calls=[]
            class Qmp:
                def call(self,command,args):
                    calls.append((command,args))
                    if command=='input-send-event' and args['events'][0]['data']['key']['data']=='f8' and args['events'][0]['data']['down']:
                        state['text']+= {'none':'USB bulk pending slot=2 endpoint=3 bytes=512\n','stale':'USB storage diagnostic result=FAIL\n','completed':'USB storage consumer result=PASS\n','timeout':'USB bulk recovery\n'}[fault]
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1',ALUMINOS_USB_STORAGE_CANCEL='1'),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                path=Path(directory)
                if fault=='none':
                    usb_input.prepare_storage_shutdown(Qmp(),lambda:state['text'],time.monotonic()+1,path)
                    self.assertEqual(json.loads((path/'usb-storage-cancel-pending.json').read_text()),{'pending_read':True})
                else:
                    with self.assertRaises(RuntimeError):usb_input.prepare_storage_shutdown(Qmp(),lambda:state['text'],time.monotonic()+1,path)
                    self.assertFalse((path/'usb-storage-cancel-pending.json').exists())
            self.assertEqual(calls[0][0],'block_set_io_throttle')
            self.assertEqual(calls[0][1]['bps_rd'],512)

    def test_cancel_validation_requires_join_order_and_unchanged_whole_disks(self):
        good='\n'.join(['USB bulk pending slot=2 endpoint=3 bytes=512','system-shutdown requested',
            'USB storage consumer result=FAIL home=1 joined=1 luns=0 cancelled=true','usb-shutdown completed',
            'USB service joined=1 result=PASS','system-shutdown completed'])
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory)
            (path/'usb-storage-cancel-pending.json').write_text('{"pending_read":true}')
            for lun in range(2):(path/f'usb-lun{lun}.raw').write_bytes(usb_input.storage_fixture())
            for text in ('',good.replace('cancelled=true','cancelled=false'),good.replace('home=1','home=99'),good.replace('joined=1 luns=0','joined=0 luns=0'),good.replace('result=FAIL home','result=PASS home'),good+'\nUSB bulk recovery',good.replace('system-shutdown requested','later').replace('usb-shutdown completed','system-shutdown requested\nusb-shutdown completed')):
                (path/'serial.log').write_text(text)
                with self.assertRaises(RuntimeError):usb_input.verify_storage_cancel(path)
            (path/'serial.log').write_text(good)
            self.assertTrue(usb_input.verify_storage_cancel(path)['consumer_cancelled'])
            fenced=good.replace('usb-shutdown completed','USB bulk recovery dma=quiesced\nUSB storage request cancelled device=1\nusb-shutdown completed')
            (path/'serial.log').write_text(fenced)
            self.assertTrue(usb_input.verify_storage_cancel(path)['consumer_cancelled'])
            (path/'usb-lun1.raw').write_bytes(usb_input.storage_fixture()[:-1]+b'!')
            with self.assertRaises(RuntimeError):usb_input.verify_storage_cancel(path)

    def test_cancel_mode_requires_storage_and_boolean_value(self):
        for value,storage in [('2','1'),('1','0')]:
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE=storage,ALUMINOS_USB_STORAGE_CANCEL=value):
                with self.assertRaises(ValueError):usb_input.storage_cancel_enabled()

    def test_service_requires_owner_and_join_after_hardware_shutdown(self):
        good='USB service started home=0\nusb-shutdown completed\nUSB service joined=1 result=PASS'
        self.assertEqual(usb_input.verify_service(good),{'verified':True,'owners':1,'joined':1,'homes':[0]})
        for text in ('',good.replace('PASS','FAIL'),good.replace('joined=1','joined=0'),good+'\nUSB service started home=0','USB service started home=0\nUSB service joined=1 result=PASS\nusb-shutdown completed'):
            with self.assertRaises(RuntimeError):usb_input.verify_service(text)

    def test_http_worker_requires_usb_owner_registration_first(self):
        lifecycle='USB service started home=0\nusb-shutdown completed\nUSB service joined=1 result=PASS'
        registration='USB owners registered count=1\n'
        worker='HTTP worker job published home=1\n'
        self.assertTrue(usb_input.verify_service(registration+worker+lifecycle,http=True)['verified'])
        for text in (lifecycle,worker+registration+lifecycle,registration+lifecycle,worker+lifecycle,registration+worker+worker+lifecycle,(registration+worker+lifecycle).replace('count=1','count=2')):
            with self.assertRaises(RuntimeError):usb_input.verify_service(text,http=True)

    def test_consumer_requires_one_joined_successful_native_worker(self):
        good='USB storage consumer result=PASS home=1 joined=1 luns=2'
        self.assertEqual(usb_input.verify_storage_consumer(good),{'verified':True,'home':1,'joined':1,'luns':2})
        for text in ('',good.replace('PASS','FAIL'),good.replace('joined=1','joined=0'),good.replace('luns=2','luns=1'),good.replace('home=1','home=18446744073709551615'),good+'\n'+good):
            with self.assertRaises(RuntimeError):usb_input.verify_storage_consumer(text)

    def test_reconnect_attaches_only_after_children_and_reads_existing_images(self):
        for retained,(network,audio,hubs,connected) in product((False,True),[(0,0,0,3),(1,0,0,4),(0,1,0,4),(1,1,5,10)]):
            state={'text':'','deleting':2};calls=[]
            class Qmp:
                deleted_devices=set()
                def call(self,command,args=None):
                    calls.append((command,args))
                    if command=='query-status':
                        state['deleting']-=1
                        if state['deleting']<0:self.deleted_devices.add('usb-disk')
                    if command=='query-block':
                        if state['deleting']>=0:raise AssertionError('backend inventory before deferred deletion')
                        return [{'device':f'usb-lun{i}'} for i in range(2)] if retained else []
                    if command=='qom-set':state['text']=f'USB topology connected={connected+1} disconnected=1'
                    if command=='input-send-event' and args['events'][0]['data']['key']['data']=='f10':
                        state['text']+='\nUSB storage reconnect started old-clients=retired\nUSB storage reconnect result=Ok(2)'
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_HUBS=str(hubs),ALUMINOS_USB_NETWORK=str(network),ALUMINOS_USB_AUDIO=str(audio)),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                directory=Path(directory)
                for i in range(2):(directory/f'usb-lun{i}.raw').write_bytes(b'preserve existing image')
                usb_input.reconnect_storage(Qmp(),lambda:state['text'],time.monotonic()+1,directory)
                self.assertTrue(json.loads((directory/'usb-storage-reconnect.json').read_text())['old_clients_retired'])
                for i in range(2):self.assertEqual((directory/f'usb-lun{i}.raw').read_bytes(),b'preserve existing image')
            self.assertEqual(sum(c=='blockdev-add' for c,_ in calls),0 if retained else 2)
            self.assertEqual(sum(c=='block_set_io_throttle' for c,_ in calls),2 if retained else 0)
            attach=next(i for i,(c,_) in enumerate(calls) if c=='qom-set')
            children=[a for c,a in calls[:attach] if c=='device_add' and a['driver']=='scsi-hd']
            self.assertEqual([(a['scsi-id'],a['lun']) for a in children],[(0,0),(0,1)])


    def test_timeout_recovery_requires_dma_bot_and_fresh_disk_readback(self):
        for fault in ('none','missing-fence','bad-readback'):
            calls=[];state={'text':'','phase':0}
            class Qmp:
                def call(self,command,args):
                    calls.append((command,args))
                    if command=='input-send-event' and args['events'][0]['data']['key']['data']=='f12' and args['events'][0]['data']['down']:
                        state['phase']+=1
                        if state['phase']==1:
                            state['text']+='USB storage timeout-probe started verify=false\nUSB bulk pending\nUSB BOT recovery completed\nUSB storage timeout-probe result=Err(Timeout)\n'
                            if fault!='missing-fence':state['text']+='USB bulk recovery dma=quiesced\n'
                        else:
                            state['text']+='USB storage timeout-probe started verify=true\nUSB storage timeout-probe result='+('Err(Device)' if fault=='bad-readback' else 'Ok(2)')
            with patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                if fault=='none':
                    usb_input.recover_storage_timeout(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
                    self.assertTrue(json.loads((Path(directory)/'usb-storage-recovery.json').read_text())['full_disk_readback'])
                else:
                    with self.assertRaises(RuntimeError):usb_input.recover_storage_timeout(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
            self.assertEqual([a['bps_rd'] for c,a in calls if c=='block_set_io_throttle'],[320] if fault=='missing-fence' else [320,0])

    def test_write_removal_requires_pending_status_after_start(self):
        for pending,(network,audio,hubs,connected) in product((True,False),[(0,0,0,4),(1,0,0,5),(0,1,0,5),(1,1,5,11)]):
            state={'text':'USB bulk pending slot=1 endpoint=3 bytes=13'};calls=[]
            class Qmp:
                def call(self,command,args):
                    calls.append((command,args))
                    if command=='input-send-event' and args['events'][0]['data']['key']['data']=='f11' and args['events'][0]['data']['down']:
                        state['text']+='\nUSB storage write-watch started\n'+('USB bulk pending slot=1 endpoint=3 bytes=13' if pending else 'USB storage write-watch ended result=Err(Timeout)')
                    if command=='qom-set':state['text']+=f'\nUSB storage write-watch ended result=Err(Device)\nUSB topology connected={connected} disconnected=2'
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_HUBS=str(hubs),ALUMINOS_USB_NETWORK=str(network),ALUMINOS_USB_AUDIO=str(audio)),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                if pending:
                    usb_input.remove_storage_during_write(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
                    self.assertTrue(json.loads((Path(directory)/'usb-storage-write-removal.json').read_text())['pending_status_observed'])
                else:
                    with self.assertRaises(RuntimeError):usb_input.remove_storage_during_write(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
            self.assertEqual(sum(c=='device_del' for c,_ in calls),int(pending))
            if pending:
                detach=next(i for i,(c,_) in enumerate(calls) if c=='qom-set')
                delete=next(i for i,(c,_) in enumerate(calls) if c=='device_del')
                self.assertLess(detach,delete);self.assertFalse(calls[detach][1]['value'])
            throttle=next(a for c,a in calls if c=='block_set_io_throttle')
            self.assertEqual((throttle['id'],throttle['bps_wr'],throttle['bps_rd']),('usb-disk-lun0',512,0))

    def test_storage_removal_requires_live_pending_read(self):
        for pending,(network,audio,hubs,connected) in product((True,False),[(0,0,0,3),(1,0,0,4),(0,1,0,4),(1,1,5,10)]):
            state={'text':''};calls=[]
            class Qmp:
                def call(self,command,args):
                    calls.append((command,args))
                    if command=='human-monitor-command':return 'Device 0.1, Port 3, Speed 5000 Mb/s, ID: usb-disk'
                    if command=='input-send-event' and args['events'][0]['data']['key']['data']=='f9' and args['events'][0]['data']['down']:
                        state['text']='USB storage read-watch started\n'+('USB bulk pending slot=1 endpoint=3 bytes=512' if pending else 'USB storage read-watch ended result=Err(Timeout)')
                    if command=='qom-set':state['text']+=f'\nUSB storage read-watch ended result=Err(Device)\nUSB topology connected={connected} disconnected=1'
            with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1',ALUMINOS_USB_HUBS=str(hubs),ALUMINOS_USB_NETWORK=str(network),ALUMINOS_USB_AUDIO=str(audio)),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                if pending:
                    usb_input.remove_storage_during_read(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
                    self.assertTrue(json.loads((Path(directory)/'usb-storage-removal.json').read_text())['pending_observed'])
                else:
                    with self.assertRaises(RuntimeError):usb_input.remove_storage_during_read(Qmp(),lambda:state['text'],time.monotonic()+1,Path(directory))
            self.assertEqual(sum(c=='block_set_io_throttle' for c,_ in calls),2)
            self.assertEqual(sum(c=='device_del' for c,_ in calls),int(pending))
            if pending:
                detach=next(i for i,(c,_) in enumerate(calls) if c=='qom-set')
                delete=next(i for i,(c,_) in enumerate(calls) if c=='device_del')
                self.assertLess(detach,delete);self.assertFalse(calls[detach][1]['value'])

    def test_storage_object_survives_until_guest_observes_detach(self):
        for writing in (False,True):
            state={'text':''};calls=[]
            class Qmp:
                def call(self,command,args):
                    calls.append(command)
                    if command=='human-monitor-command':return 'Port 3, Speed 5000 Mb/s, ID: usb-disk'
                    if command=='input-send-event':
                        state['text']='USB storage '+('write' if writing else 'read')+'-watch started\nUSB bulk pending slot=1 endpoint=3 bytes='+('13' if writing else '512')
                    # Cable detach deliberately has no guest acknowledgement.
            with patch.dict(os.environ,ALUMINOS_USB_STORAGE_MODEL='bot',ALUMINOS_USB_HUBS='0'),patch.object(usb_input.time,'sleep'),tempfile.TemporaryDirectory() as directory:
                action=usb_input.remove_storage_during_write if writing else usb_input.remove_storage_during_read
                with self.assertRaisesRegex(RuntimeError,'removal did not complete'):
                    action(Qmp(),lambda:state['text'],time.monotonic()+.02,Path(directory))
                self.assertIn('qom-set',calls);self.assertNotIn('device_del',calls)


    def test_storage_fixture_models_and_full_image_validator(self):
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_STORAGE='1'),tempfile.TemporaryDirectory() as directory:
            directory=Path(directory);args=usb_input.storage_arguments(directory)
            self.assertIn('usb-bot,id=usb-disk,bus=usb.0,port=3',args)
            self.assertTrue(any('logical_block_size=4096' in a for a in args))
            with self.assertRaises(RuntimeError):usb_input.storage_arguments(directory)
            (directory/'usb-storage-guest.json').write_text(json.dumps({'verified':True,'luns':2,'cycles':8}))
            (directory/'usb-storage-removal.json').write_text(json.dumps({'verified':True,'pending_observed':True}))
            (directory/'usb-storage-reconnect.json').write_text(json.dumps({'verified':True,'old_clients_retired':True}))
            (directory/'usb-storage-write-removal.json').write_text(json.dumps({'verified':True,'pending_status_observed':True}))
            (directory/'usb-storage-recovery.json').write_text(json.dumps({'verified':True,'dma_quiesced':True,'bot_reset':True}))
            with self.assertRaises(RuntimeError):usb_input.verify_storage(directory)
            for lun in range(2):
                path=directory/f'usb-lun{lun}.raw';data=bytearray(path.read_bytes())
                data[7*512:15*512]=bytes((lun*31+7*17+i*7)%251 for i in range(4096));path.write_bytes(data)
            self.assertTrue(usb_input.verify_storage(directory)['full_images_verified'])
            path=directory/'usb-lun0.raw';saved=path.read_bytes();data=bytearray(saved)
            data[32*512:32*512+231]=bytes((9*17+i*7)%251 for i in range(231));path.write_bytes(data)
            self.assertTrue(usb_input.verify_storage(directory)['removal_during_write_verified'])
            for at in (32*512-1,32*512+231,40*512):
                broken=bytearray(saved);broken[at]=255;path.write_bytes(broken)
                with self.assertRaises(RuntimeError):usb_input.verify_storage(directory)
            path.write_bytes(saved)
            path=directory/'usb-lun1.raw';data=bytearray(path.read_bytes());data[-1]^=1;path.write_bytes(data)
            with self.assertRaises(RuntimeError):usb_input.verify_storage(directory)


    def test_entire_nested_branch_is_removed_and_rebuilt(self):
        state={'connected':28,'disconnected':24,'serial':''};calls=[]
        class Qmp:
            def call(self,command,args):
                calls.append((command,args))
                if command=='device_del': state['disconnected']+=3
                elif args['id']=='usb-pointer': state['connected']+=3
                else: return
                state['serial']+=f"USB topology connected={state['connected']} disconnected={state['disconnected']}\n"
        with patch.dict(os.environ,ALUMINOS_USB_HUBS='2'),tempfile.TemporaryDirectory() as directory:
            usb_input.hotplug_branches(Qmp(),lambda:state['serial'],time.monotonic()+5,Path(directory))
            result=json.loads((Path(directory)/'usb-hub-hotplug.json').read_text())
        self.assertEqual((result['connected'],result['disconnected']),(37,33))
        self.assertEqual(len(calls),12)
        self.assertEqual(calls[0],('device_del',{'id':'usb-hub0'}))
        self.assertEqual([a['port'] for c,a in calls if c=='device_add'],['2','2.1','2.1.1']*3)

    def test_scroll_oracle_exercises_both_directions_and_returns_to_scrolled_viewport(self):
        events=[]
        class Qmp:
            def call(self,command,arguments): events.extend(arguments['events'])
        positions=[(100,200),(100,190),(100,190),(100,200),(100,200),(100,190)]
        with tempfile.TemporaryDirectory() as directory,patch('system_interaction.button_center',side_effect=positions):
            result=usb_input.verify_scroll(Qmp(),lambda:(1,1,b'\0\0\0'),Path(directory),time.monotonic()+5,lambda:None)
            self.assertEqual([t['button'] for t in result['transitions']],['wheel-down','wheel-up','wheel-down'])
            self.assertEqual(len(list(Path(directory).glob('usb-scroll-*.ppm'))),3)
        self.assertEqual([e['data']['down'] for e in events],[True,False]*3)

    def test_nested_hubs_use_route_ports_without_changing_the_controller(self):
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_HUBS='2'):
            devices=usb_input.arguments()
            self.assertIn('usb-hub,id=usb-hub0,bus=usb.0,port=2',devices)
            self.assertIn('usb-hub,id=usb-hub1,bus=usb.0,port=2.1',devices)
            self.assertIn('usb-mouse,id=usb-pointer,bus=usb.0,port=2.1.1',devices)
            self.assertEqual(devices.count('qemu-xhci,id=usb,p2=4,p3=4'),1)
        with patch.dict(os.environ,ALUMINOS_USB_HUBS='6'):
            with self.assertRaises(ValueError): usb_input.pointer_port()

    def test_wacom_contact_waits_for_consumption_before_opposite_edge(self):
        state={'pending':None,'serial':'','polls':0};edges=[]
        class Qmp:
            def call(self,command,arguments):
                self_pending=state['pending']
                self_outer.assertIsNone(self_pending)
                state['pending']=arguments['events'][0]['data']['down'];edges.append(state['pending'])
        self_outer=self
        def progress():
            state['polls']+=1
            if state['pending'] is not None and state['polls']%3==0:
                down=state['pending'];state['pending']=None
                state['serial']+=f'USB pen pressure={32767 if down else 0} eraser=false\n'
            return state['serial']
        with patch.dict(os.environ,ALUMINOS_USB_POINTER='wacom'),patch('usb_input.time.sleep'):
            for down in (True,False): usb_input.pointer_button(Qmp(),'left',down,time.monotonic()+5,progress)
        self.assertEqual(edges,[True,False]);self.assertIsNone(state['pending'])

    def test_wacom_pressure_check_requires_fresh_guest_states(self):
        serial=[]
        class Qmp:
            def call(self,command,arguments):
                e=arguments['events'][0]
                if e['type']=='btn':
                    down=e['data']['down'];serial.append(f'USB pen pressure={32767 if down else 0} eraser={str(down).lower()}\n')
        with patch.dict(os.environ,ALUMINOS_USB_POINTER='wacom'),tempfile.TemporaryDirectory() as directory:
            result=usb_input.verify_pen(Qmp(),Path(directory),time.monotonic()+5,lambda:''.join(serial))
            self.assertEqual(result['states'],[{'pressure':32767,'eraser':True},{'pressure':0,'eraser':False}])
            self.assertFalse(usb_input.relative_pointer())

    def test_tablet_selection_sends_absolute_coordinates(self):
        packets=[]
        class Qmp:
            def call(self,command,arguments): packets.extend(arguments['events'])
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_POINTER='tablet'):
            self.assertIn('usb-tablet,id=usb-pointer,bus=usb.0,port=2',usb_input.arguments())
            usb_input.move(Qmp(),1023,0,1024,768)
        self.assertEqual(packets,[{'type':'abs','data':{'axis':'x','value':32767}},{'type':'abs','data':{'axis':'y','value':0}}])
        with patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_POINTER='invalid'):
            with self.assertRaises(ValueError): usb_input.arguments()

    def test_failure_capture_reads_controller_behind_pci_bridge(self):
        calls=[]
        class Qmp:
            def call(self,command,arguments=None):
                calls.append((command,arguments))
                if command=='query-pci':
                    return [{'devices':[{'id':{},'pci_bridge':{'devices':[{
                        'id':{'vendor':0x1b36,'device':13,'subsystem':0},
                        'regions':[{'bar':0,'address':0x40000000}]}]}}]}]
                line=arguments['command-line']
                if line=='info registers -a': return 'CPU#0 PC=0x1234\nCPU#1 PC=0x5678'
                if line=='info usb': return 'Device 1: QEMU USB Mouse'
                if line=='xp /8wx 0x40001020':
                    return '0000000040001020: 0x00000002 0x00000000 0x00000001 0x00000000\n0000000040001030: 0x00103000 0x00000001 0x00100018 0x00000001\n'
                if line=='xp /4wx 0x100103000':
                    return '0000000100103000: 0x00100000 0x00000001 0x00000100 0x00000000\n'
                return '0000000040000040: 0x00000005\n'
        with tempfile.TemporaryDirectory() as directory:
            usb_input.capture_state(Qmp(),Path(directory))
            saved=json.loads((Path(directory)/'usb-failure-state.json').read_text())
        self.assertNotIn('capture_error',saved)
        self.assertIn('CPU#1 PC=0x5678',saved['cpu_registers'])
        commands=[args['command-line'] for command,args in calls if command=='human-monitor-command']
        self.assertIn('xp /16wx 0x100100010',commands)
        self.assertIn('xp /1024wx 0x100100000',commands)

    def test_hotplug_timeout_preserves_state_before_failure(self):
        class Qmp:
            def call(self,command,*args):
                if command=='query-mice': return [{'name':'QEMU HID Mouse','current':True,'absolute':False}]
        with tempfile.TemporaryDirectory() as directory,patch('usb_input.time.monotonic',side_effect=[0,10]),patch('usb_input.capture_state') as capture:
            path=Path(directory)
            with self.assertRaisesRegex(TimeoutError,'disconnect'):
                usb_input.hotplug(Qmp(),lambda:'',100,path)
            capture.assert_called_once()
            self.assertEqual(capture.call_args.args[1],path)

    def test_lock_key_test_requires_each_fresh_control_completion(self):
        serial=[];states={};packets=[]
        names={'num_lock':'NumLock','caps_lock':'CapsLock','scroll_lock':'ScrollLock'}
        class Qmp:
            def call(self,command,arguments):
                e=arguments['events'][0]['data'];packets.append(e)
                if not e['down']:
                    key=e['key']['data'];states[key]=not states.get(key,False)
                    serial.append(f"USB LED led={names[key]} enabled={str(states[key]).lower()} completed\n")
        with tempfile.TemporaryDirectory() as directory,patch('usb_input.time.sleep'):
            result=usb_input.verify_leds(Qmp(),Path(directory),time.monotonic()+5,lambda:''.join(serial))
            self.assertTrue(result['verified']);self.assertEqual(len(result['transitions']),6)
            self.assertEqual(len(packets),12);self.assertFalse(any(states.values()))
        with tempfile.TemporaryDirectory() as directory,patch('usb_input.time.sleep'),patch('usb_input.time.monotonic',side_effect=[0,10]):
            class NoCompletion:
                def call(self,*args): pass
            with self.assertRaises(TimeoutError):
                usb_input.verify_leds(NoCompletion(),Path(directory),100,lambda:'USB LED led=NumLock enabled=true completed\n')

    def test_runtime_selection_uses_one_controller_and_no_virtio_input(self):
        with patch.dict(os.environ, ALUMINOS_USB_INPUT='1'):
            devices = usb_input.arguments()
            self.assertEqual(devices[1], 'qemu-xhci,id=usb,p2=4,p3=4')
            self.assertIn('usb-kbd,id=usb-keyboard,bus=usb.0,port=1', devices)
            self.assertIn('usb-mouse,id=usb-pointer,bus=usb.0,port=2', devices)
            self.assertFalse(any('virtio' in value for value in devices))
        with patch.dict(os.environ, ALUMINOS_USB_INPUT='0'):
            self.assertIn('virtio-tablet', ' '.join(usb_input.arguments()))
        with patch.dict(os.environ, ALUMINOS_USB_INPUT='yes'):
            with self.assertRaises(ValueError): usb_input.arguments()

    def test_hotplug_waits_for_guest_disconnect_before_reconnect(self):
        for controllers,(storage,cancel,network,connected,disconnected) in product((1,2),[('0','0','0',2,0),('1','0','0',4,2),('1','1','0',3,0),('0','0','1',3,0),('1','0','1',5,2)]):
            connected-=controllers-1
            calls = []
            class Qmp:
                def call(self, command, arguments=None):
                    if command=='query-mice': return [{'name':'QEMU HID Mouse','current':True,'absolute':False}]
                    calls.append((command, arguments))
            def progress():
                if not calls: return ''
                return ''.join(f'USB topology connected={connected+i//2} disconnected={disconnected+(i+1)//2}\n' for i in range(1,len(calls)+1))
            with patch.dict(os.environ,{'ALUMINOS_USB_INPUT':'1','ALUMINOS_USB_CONTROLLERS':str(controllers),'ALUMINOS_USB_STORAGE':storage,'ALUMINOS_USB_STORAGE_CANCEL':cancel,'ALUMINOS_USB_NETWORK':network},clear=True):
                usb_input.hotplug(Qmp(), progress, time.monotonic()+1)
            self.assertEqual([c[0] for c in calls], ['device_del', 'device_add']*usb_input.HOTPLUG_CYCLES)
            self.assertEqual(calls[1][1]['driver'], 'usb-mouse')

    def test_hotplug_rejects_wrong_actual_device_before_testing(self):
        class Qmp:
            def call(self,*args): return [{'name':'QEMU HID Mouse','current':True,'absolute':False}]
        with patch.dict(os.environ,ALUMINOS_USB_POINTER='wacom'):
            with self.assertRaisesRegex(ValueError,'does not match'):
                usb_input.hotplug(Qmp(),lambda:'',time.monotonic()+5)

    def test_relative_motion_clamps_then_reaches_pixel_target(self):
        packets = []
        class Qmp:
            def call(self, command, arguments): packets.append(arguments['events'])
        with patch('usb_input.time.sleep'):
            usb_input.move(Qmp(), 320, 200, 1024, 768)
        x, y = 512, 384
        for packet in packets:
            dx, dy = (e['data']['value'] for e in packet)
            self.assertLessEqual(abs(dx), 100); self.assertLessEqual(abs(dy), 100)
            x, y = max(0, min(1023, x+dx)), max(0, min(767, y+dy))
        self.assertEqual((x, y), (320, 200))

    def test_coordinate_adapter_preserves_buttons_and_sends_relative_reports(self):
        packets = []
        class Qmp:
            def call(self, command, arguments): packets.append((command, arguments))
        with tempfile.TemporaryDirectory() as directory:
            qmp = usb_input.RelativeQMP(Qmp(), Path(directory)); qmp.size = (1024, 768)
            with patch('usb_input.time.sleep'):
                qmp.call('input-send-event', {'events': [
                    {'type': 'abs', 'data': {'axis': 'x', 'value': 32767}},
                    {'type': 'btn', 'data': {'button': 'left', 'down': True}}]})
            motion = [e for _,args in packets[:-1] for e in args['events']]
            self.assertTrue(all(e['type']=='rel' and abs(e['data']['value'])<=100 for e in motion))
            self.assertEqual(sum(e['data']['value'] for e in motion),1023)
            self.assertEqual(packets[-1][1]['events'],[{'type':'btn','data':{'button':'left','down':True}}])
            evidence = json.loads((Path(directory)/'usb-relative-input.jsonl').read_text())
            self.assertEqual(evidence['sent'][0]['data']['value'],1023)

    def test_relative_coordinates_use_whole_multi_output_desktop(self):
        packets=[]
        class Qmp:
            def call(self,command,arguments): packets.append(arguments['events'])
        with tempfile.TemporaryDirectory() as directory, patch('usb_input.time.sleep'):
            path=Path(directory)
            (path/'serial.log').write_text('gpu-output index=0 x=0 y=0 width=1920 height=1280\ngpu-output index=1 x=1920 y=0 width=1920 height=1080\n')
            qmp=usb_input.RelativeQMP(Qmp(),path)
            qmp.call('input-send-event',{'events':[{'type':'abs','data':{'axis':'x','value':32767}}]})
            self.assertEqual(qmp.size,(3840,1280))
            self.assertEqual(qmp.position,[3839,0])


    def test_network_reconnect_requires_new_topology_and_publication(self):
        state=['USB topology connected=3 disconnected=0\n'];calls=[]
        class Qmp:
            def call(self,command,args):
                calls.append((command,args))
                cycle=(len(calls)+1)//2
                if command=='device_del':state[0]+=f'USB topology connected={cycle+2} disconnected={cycle}\n'
                else:state[0]+=f'USB topology connected={cycle+3} disconnected={cycle}\nUSB network client published generation={cycle+3}\n'
        with tempfile.TemporaryDirectory() as directory,patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_NETWORK='1'):
            fixture=Path(directory)/'https';fixture.mkdir();nonce='a'*32
            (fixture/'https-nonce').write_text(nonce)
            (fixture/'usb-network-started.json').write_text(json.dumps({'nonce':nonce,'bytes':2621440,'prefix':4096}))
            def progress():
                if (fixture/'usb-network-release').exists():(fixture/'usb-network-complete.json').write_text(json.dumps({'nonce':nonce,'verified':True,'bytes':2621440}))
                return state[0]
            result=usb_input.network_reconnect(Qmp(),progress,usb_input.time.monotonic()+10,Path(directory))
            self.assertTrue(result['active_https_verified'])
            self.assertTrue(result['reattached']);self.assertEqual(len(result['cycles']),3)
        self.assertEqual([c for c,_ in calls],['device_del','device_add']*3)
        self.assertTrue(all(a['netdev']=='usbnet0' for c,a in calls if c=='device_add'))

    def test_network_stream_rejects_stale_completion_and_wrong_nonce_before_removal(self):
        class Qmp:
            def call(self,*args):raise AssertionError('must reject receipt before altering topology')
        for stale in (False,True):
            with self.subTest(stale=stale),tempfile.TemporaryDirectory() as directory,patch.dict(os.environ,ALUMINOS_USB_INPUT='1',ALUMINOS_USB_NETWORK='1'):
                fixture=Path(directory)/'https';fixture.mkdir();(fixture/'https-nonce').write_text('a'*32)
                (fixture/'usb-network-started.json').write_text(json.dumps({'nonce':'b'*32,'bytes':2621440,'prefix':4096}))
                if stale:(fixture/'usb-network-complete.json').write_text('{}')
                with self.assertRaises(ValueError):usb_input.network_reconnect(Qmp(),lambda:'',usb_input.time.monotonic()+10,Path(directory))

    def test_required_usb_lifecycle_evidence_uses_mandatory_console_output(self):
        root=Path(__file__).resolve().parents[1]
        for name,markers in [('browser_http.rs',['HTTP worker job published','HTTP network transport']),('usb_service.rs',['USB service joined','USB service started']),('browser_owner.rs',['USB owners registered','USB storage diagnostic result=FAIL'])]:
            lines=(root/'kernel/src'/name).read_text().splitlines()
            for marker in markers:
                matching=[line for line in lines if marker in line]
                self.assertTrue(matching,marker)
                self.assertTrue(all('application_runtime::record' in line for line in matching),marker)
        runtime=(root/'kernel/src/application_runtime.rs').read_text()
        body=runtime.split('pub(crate) fn record(',1)[1]
        self.assertIn('output(alloc::format!',body)
        self.assertNotIn('diagnostic(',body)

if __name__ == '__main__': unittest.main()
