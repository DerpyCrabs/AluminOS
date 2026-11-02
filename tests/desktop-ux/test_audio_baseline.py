"""Production Flow.audio/wait/stage controls; synthetic PCM, no devices/services."""
import array
import itertools
import json
import math
from pathlib import Path
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock,patch
import audio_prefix
import flow
import strict_stop
from test_audio_prefix import wav

AUDIO_METHOD=flow.Flow.audio
NATIVE='AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\nAUDIO-CONSUMER end frames=192000 completed=192000 nonzero=383360\n'


class AudioBaseline(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        samples=array.array('h')
        for frame in range(44100*4):
            sample=round(8192*math.sin(2*math.pi*440*frame/44100));samples.extend((sample,-sample))
        if sys.byteorder!='little':samples.byteswap()
        cls.tone=samples.tobytes();cls.full=wav(cls.tone,declared=0)

    def instance(self,root,initial,observations,*,native=NATIVE,painted=True):
        if initial is not None:(root/'audio.wav').write_bytes(initial)
        f=flow.Flow.__new__(flow.Flow);f.out=root/'out';f.out.mkdir();f.stop=strict_stop.StopState(True)
        f.capture_cost=[];f.oracle_cost=[];f.results=[];f.windows={};f.order=[];f.uncertain=set();f.foreground=None
        f.now=itertools.count(100,10).__next__;f.target='synthetic-source-control';f.last_wait_reason=None
        f.s=SimpleNamespace(run=str(root),serial=lambda:'',requests=lambda:'GET arm-tone.wav status=200',alive=lambda:True,call=Mock())
        f.observe_admitted=Mock();f.painted=Mock(return_value=painted);f.close=Mock()
        current=[0]
        def snapshot(label):
            value=observations[min(current[0],len(observations)-1)];current[0]+=1
            path=root/'audio.wav'
            if value is None:
                if path.exists():path.unlink()
            else:path.write_bytes(value)
            f.capture_cost.append({'duration_ms':0,'path':'synthetic','start_ns':f.now(),'end_ns':f.now()})
            return None,f.now()
        f.snapshot=snapshot
        def open_file(path,label,predicate,timeout):
            self.assertEqual((path,label,timeout),('arm-tone.wav','audio-open',45))
            return {'view':9}
        def action(label,view,send,predicate,timeout):
            # The physical click is mocked; the production PCM predicate,
            # bounded wait, oracle, strict stage and input guard execute.
            self.assertEqual((label,view,timeout),('audio-play-output',9,45))
            f.event([{'synthetic':'play audio'}]);f.s.serial=lambda:native
            f.wait(label,predicate,timeout)
        f.open_file=Mock(side_effect=open_file);f.action=Mock(side_effect=action)
        f.audio=AUDIO_METHOD.__get__(f,flow.Flow)
        return f

    def run_audio(self,f):
        # At most two pending samples reach the existing45s deadline. No sleep.
        with patch.object(flow.time,'monotonic',itertools.count(0,30).__next__):f.stage('audio',f.audio)
        return f.results[0]

    def assert_stopped_without_late_input(self,f):
        self.assertTrue(f.stop.stopped);before=f.s.call.call_count
        f.stage('later',lambda:f.event([{'synthetic':'forbidden later action'}]))
        self.assertFalse(f.results[-1]['invoked'])
        with self.assertRaises(strict_stop.Stopped):f.event([])
        self.assertEqual(f.s.call.call_count,before);f.close.assert_not_called()

    def test_unknown_empty_incomplete_rejected_and_absent_can_qualify_only_new_full_pcm(self):
        for initial in (None,b'',b'RIF',b'bad header'):
            with self.subTest(initial=initial),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),initial,[b'RIF',self.full]);stage=self.run_audio(f)
                self.assertEqual(stage['status'],'passed');summary=stage['result']['qualified']
                self.assertEqual(summary['baseline']['state'],'unknown');self.assertIsNone(summary['baseline']['frames'])
                self.assertEqual(summary['progress']['new_frames'],176400)
                self.assertEqual(summary['waveform']['frames'],176400);self.assertGreater(summary['waveform']['audible_frames'],152000)
                self.assertEqual(summary['native_output']['completed'],192000);f.close.assert_called_once_with(9)

    def test_unknown_still_invalid_missing_or_header_only_never_qualifies(self):
        for output in (None,b'',b'RIF',b'bad header',wav()):
            with self.subTest(output=output),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),b'',[output]);stage=self.run_audio(f)
                self.assertEqual(stage['status'],'blocked');self.assertIn('TimeoutError',stage['error'])
                self.assertIsNone(json.loads((f.out/'audio-baseline.json').read_text())['frames'])
                self.assert_stopped_without_late_input(f)

    def test_valid_zero_is_measured_zero_not_unknown(self):
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),wav(),[self.full]);stage=self.run_audio(f)
            self.assertEqual(stage['status'],'passed')
            baseline=stage['result']['qualified']['baseline']
            self.assertEqual(baseline['state'],'known-pcm');self.assertEqual(baseline['frames'],0)

    def test_preexisting_tone_with_only_new_silence_cannot_pass(self):
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),self.full,[wav(self.tone+b'\0'*len(self.tone),declared=0)])
            stage=self.run_audio(f);self.assertEqual(stage['status'],'blocked')
            self.assert_stopped_without_late_input(f)

    def test_preexisting_payload_is_excluded_from_new_waveform_qualification(self):
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),self.full,[wav(self.tone+self.tone,declared=0)])
            stage=self.run_audio(f);self.assertEqual(stage['status'],'passed')
            proof=stage['result']['qualified']
            self.assertEqual(proof['baseline']['frames'],176400);self.assertEqual(proof['progress']['new_frames'],176400)
            self.assertEqual(proof['waveform']['frames'],176400)

    def test_rejected_preexisting_payload_cannot_be_credited_after_header_repair(self):
        broken=b'BAD!'+self.full[4:]
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),broken,[self.full]);stage=self.run_audio(f)
            self.assertEqual(stage['status'],'blocked');self.assert_stopped_without_late_input(f)
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),broken,[wav(self.tone+self.tone,declared=0)])
            stage=self.run_audio(f);self.assertEqual(stage['status'],'passed')
            self.assertIsNone(stage['result']['qualified']['baseline']['frames'])
            self.assertEqual(stage['result']['qualified']['waveform']['frames'],176400)

    def test_known_payload_replacement_or_format_mismatch_is_terminal(self):
        changed=bytearray(self.full);changed[48:52]=b'\0'*4
        wrong=bytearray(self.full);struct.pack_into('<II',wrong,24,48000,192000)
        for initial,output in ((self.full,bytes(changed)),(wav(),bytes(wrong)),(b'',bytes(wrong))):
            with self.subTest(initial_size=len(initial),output=output[:44]),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),initial,[output]);stage=self.run_audio(f)
                self.assertEqual(stage['status'],'blocked');self.assertIn('AudioContractError',stage['error'])
                self.assert_stopped_without_late_input(f)

    def test_baseline_wrong_format_stops_before_action(self):
        wrong=bytearray(wav());struct.pack_into('<II',wrong,24,48000,192000)
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),bytes(wrong),[self.full]);stage=self.run_audio(f)
            self.assertEqual(stage['status'],'blocked');f.open_file.assert_not_called()
            self.assert_stopped_without_late_input(f)

    def test_unexpected_parser_exception_is_never_unknown_or_waived(self):
        for phase in ('baseline','playback'):
            with self.subTest(phase=phase),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),wav(),[self.full]);parse=flow.oracle.wave_prefix;calls=[0]
                def parser(data):
                    calls[0]+=1
                    if calls[0]==(1 if phase=='baseline' else 2):raise RuntimeError('unexpected parser exception')
                    return parse(data)
                with patch.object(flow.oracle,'wave_prefix',parser):stage=self.run_audio(f)
                self.assertEqual(stage['status'],'blocked');self.assertIn('unexpected parser exception',stage['error'])
                self.assert_stopped_without_late_input(f)

    def test_waveform_and_fresh_native_retirement_and_rendering_are_all_required(self):
        wrongtone=wav(b'\1\0\xff\xff'*(44100*4),declared=0)
        for output,native,painted in ((wrongtone,NATIVE,True),(self.full,'',True),(self.full,NATIVE,False)):
            with self.subTest(native=bool(native),painted=painted),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),b'',[output],native=native,painted=painted)
                stage=self.run_audio(f);self.assertEqual(stage['status'],'blocked');self.assert_stopped_without_late_input(f)

    def test_stale_native_receipt_cannot_qualify_new_action(self):
        with tempfile.TemporaryDirectory() as temporary:
            f=self.instance(Path(temporary),b'',[self.full],native=NATIVE);f.s.serial=lambda:NATIVE
            stage=self.run_audio(f);self.assertEqual(stage['status'],'blocked');self.assert_stopped_without_late_input(f)

    def test_native_retirement_requires_complete_aligned_nonsilent_counters(self):
        invalid=[NATIVE.replace('completed=192000','completed=191520'),NATIVE.replace('nonzero=383360','nonzero=0'),
                 NATIVE.replace('frames=192000 completed=192000','frames=192001 completed=192001')]
        for native in invalid:
            with self.subTest(native=native),tempfile.TemporaryDirectory() as temporary:
                f=self.instance(Path(temporary),b'',[self.full],native=native)
                stage=self.run_audio(f);self.assertEqual(stage['status'],'blocked')
                self.assertIn('AudioContractError',stage['error']);self.assertEqual(len(f.capture_cost),1)
                self.assert_stopped_without_late_input(f)

if __name__=='__main__':unittest.main()
