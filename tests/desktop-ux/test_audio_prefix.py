"""Exact parser-input evidence controls. Temporary synthetic bytes, no producer/guest."""
import hashlib
import itertools
import json
from pathlib import Path
import stat
import struct
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock,patch
import audio_prefix
import flow
import oracle
import strict_stop


def wav(payload=b'',declared=None):
    size=len(payload) if declared is None else declared
    return b'RIFF'+struct.pack('<I',36+size)+b'WAVEfmt '+struct.pack('<IHHIIHH',16,1,2,44100,176400,4,16)+b'data'+struct.pack('<I',size)+payload


class Snapshot(unittest.TestCase):
    def observe(self,root,data,parser=oracle.wave_prefix):
        source=root/'audio.wav';source.write_bytes(data)
        return audio_prefix.observe(source,root/'evidence',parser)
    def receipt(self,root):return json.loads((root/'evidence/receipt.json').read_text())
    def test_valid_zero_baseline_records_exact_result_stats_times_and_readonly_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'audio.wav';data=wav();source.write_bytes(data)
            clock=itertools.count(100).__next__
            actual,info=audio_prefix.observe(source,root/'evidence',oracle.wave_prefix,clock)
            receipt=self.receipt(root)
            self.assertEqual(actual,data);self.assertEqual(info,oracle.wave_prefix(data))
            self.assertEqual(receipt['classification'],'valid-zero-frames');self.assertEqual(receipt['parse']['result'],info)
            self.assertEqual(receipt['fd_before']['inode'],source.stat().st_ino)
            self.assertEqual(receipt['fd_before']['size'],44);self.assertEqual(receipt['fd_after']['size'],44)
            self.assertLess(receipt['started_ns'],receipt['read_start_ns']);self.assertLess(receipt['read_start_ns'],receipt['read_end_ns'])
            self.assertLess(receipt['read_end_ns'],receipt['parse']['started_ns']);self.assertLess(receipt['parse']['finished_ns'],receipt['finished_ns'])
            raw=root/'evidence/snapshot.bin'
            self.assertEqual(raw.read_bytes(),data);self.assertEqual(stat.S_IMODE(raw.stat().st_mode),0o444)
            self.assertEqual(receipt['snapshot'],{'path':str(raw),'sha256':hashlib.sha256(data).hexdigest(),'length':44})
    def test_valid_pcm_uses_original_parser_without_threshold_decision(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);data=wav(b'\x01\0\xff\xff'*2,declared=0)
            actual,parsed=self.observe(root,data)
            self.assertEqual(actual,data);self.assertEqual(parsed['observed_frames'],2)
            self.assertEqual(parsed['declared_data_bytes'],0);self.assertEqual(self.receipt(root)['classification'],'valid-pcm-frames')
    def test_audited_writer_initial_zero_riff_and_data_lengths_stay_valid_zero(self):
        # Literal header template from the authenticated QEMU8.2.2 writer,
        # not a claim about the earlier unrecorded live file contents.
        data=bytes.fromhex('524946460000000057415645666d7420100000000100020044ac000010b10200040010006461746100000000')
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);actual,parsed=self.observe(root,data)
            self.assertEqual(actual,data);self.assertEqual(parsed['observed_frames'],0)
            self.assertEqual(parsed['declared_data_bytes'],0);self.assertFalse(parsed['nonzero'])
            self.assertEqual(self.receipt(root)['classification'],'valid-zero-frames')
    def test_failure_bytes_saved_before_parser_and_original_exception_rethrown(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);data=b'not a WAV';error=RuntimeError('exact original exception')
            def parser(snapshot):
                self.assertEqual((root/'evidence/snapshot.bin').read_bytes(),snapshot)
                before=json.loads((root/'evidence/before-parse.json').read_text())
                self.assertFalse(before['parse']['attempted']);self.assertEqual(before['snapshot']['sha256'],hashlib.sha256(snapshot).hexdigest())
                raise error
            with self.assertRaises(RuntimeError) as caught:self.observe(root,data,parser)
            self.assertIs(caught.exception,error);receipt=self.receipt(root)
            self.assertEqual(receipt['parse']['exception'],{'type':'RuntimeError','message':'exact original exception'})
            self.assertEqual((root/'evidence/snapshot.bin').read_bytes(),data)
    def test_zero_length_is_not_missing_and_retains_empty_raw_on_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary)
            with self.assertRaisesRegex(ValueError,'not PCM WAV'):self.observe(root,b'')
            receipt=self.receipt(root);self.assertEqual(receipt['classification'],'zero-length')
            self.assertTrue(receipt['parse']['attempted']);self.assertEqual(receipt['snapshot']['length'],0)
            self.assertEqual(receipt['snapshot']['sha256'],hashlib.sha256(b'').hexdigest())
            self.assertTrue((root/'evidence/snapshot.bin').is_file())
    def test_incomplete_header_retains_exact_bytes_and_failure(self):
        for data in [b'R',b'RIF',b'RIFF\0\0\0\0WA']:
            with self.subTest(data=data),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary)
                with self.assertRaisesRegex(ValueError,'not PCM WAV'):self.observe(root,data)
                self.assertEqual(self.receipt(root)['classification'],'incomplete-header')
                self.assertEqual((root/'evidence/snapshot.bin').read_bytes(),data)
    def test_incomplete_format_chunk_preserves_existing_parser_exception(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);data=wav()[:30]
            with self.assertRaisesRegex(ValueError,'incomplete WAV format'):self.observe(root,data)
            self.assertEqual(self.receipt(root)['classification'],'incomplete-chunks-or-frame')
    def test_malformed_header_is_diagnostic_only_original_failure_unchanged(self):
        for data in (b'bad',b'NOPE'+b'\0'*16,b'RIFF'+b'\0'*4+b'NOTW'):
            with self.subTest(data=data),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary)
                with self.assertRaisesRegex(ValueError,'not PCM WAV'):self.observe(root,data)
                self.assertEqual(self.receipt(root)['classification'],'malformed-header')
    def test_unsupported_pcm_and_partial_frame_remain_parser_failures(self):
        bad=bytearray(wav());struct.pack_into('<H',bad,20,3)
        for data,message,label in [(bytes(bad),'unexpected PCM format','malformed-or-unsupported-pcm'),
                                   (wav(b'x'),'partial PCM frame','incomplete-chunks-or-frame')]:
            with self.subTest(message=message),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary)
                with self.assertRaisesRegex(ValueError,message):self.observe(root,data)
                self.assertEqual(self.receipt(root)['classification'],label)
    def test_missing_file_never_calls_parser_or_invents_zero_length_snapshot(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);parser=Mock()
            self.assertIsNone(audio_prefix.observe(root/'missing.wav',root/'evidence',parser))
            parser.assert_not_called();receipt=self.receipt(root)
            self.assertEqual(receipt['classification'],'missing-file');self.assertIsNone(receipt['snapshot'])
            self.assertFalse(receipt['parse']['attempted']);self.assertFalse((root/'evidence/snapshot.bin').exists())
    def test_directory_preserves_original_is_file_skip_with_distinct_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'directory';source.mkdir();parser=Mock()
            self.assertIsNone(audio_prefix.observe(source,root/'evidence',parser));parser.assert_not_called()
            self.assertEqual(self.receipt(root)['classification'],'not-regular-file')
    def test_single_read_same_immutable_snapshot_even_if_producer_changes_file(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'audio.wav';old=wav();source.write_bytes(old)
            original_open=Path.open;reads=[];seen=[]
            class Reader:
                def __init__(self,stream):self.stream=stream
                def __enter__(self):self.stream.__enter__();return self
                def __exit__(self,*args):return self.stream.__exit__(*args)
                def fileno(self):return self.stream.fileno()
                def read(self):
                    data=self.stream.read();reads.append(data)
                    with original_open(source,'wb') as producer:producer.write(b'changed after the read')
                    return data
            def opening(path,mode='r',*args,**kwargs):
                stream=original_open(path,mode,*args,**kwargs)
                return Reader(stream) if path==source and mode=='rb' else stream
            # Read the changed file in parser with the original opener, so the
            # diagnostic's source-read count is not conflated with the test.
            def parser_without_extra_read(data):
                seen.append(data);self.assertEqual((root/'evidence/snapshot.bin').read_bytes(),old)
                with original_open(source,'rb') as producer:self.assertNotEqual(producer.read(),old)
                return oracle.wave_prefix(data)
            with patch.object(Path,'open',opening):data,parsed=audio_prefix.observe(source,root/'evidence',parser_without_extra_read)
            self.assertEqual(len(reads),1);self.assertEqual(data,old);self.assertIs(data,seen[0]);self.assertEqual(parsed['observed_frames'],0)
            receipt=self.receipt(root);self.assertEqual(receipt['snapshot']['length'],44)
            self.assertEqual(receipt['fd_before']['size'],44);self.assertNotEqual(receipt['fd_after']['size'],44)
    def test_parser_replaces_path_receipt_keeps_fd_identity_and_old_snapshot(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'audio.wav';source.write_bytes(wav());before=source.stat().st_ino
            def parser(data):
                replacement=root/'replacement';replacement.write_bytes(b'new producer');replacement.replace(source)
                return oracle.wave_prefix(data)
            data,_=audio_prefix.observe(source,root/'evidence',parser);receipt=self.receipt(root)
            self.assertEqual(receipt['fd_before']['inode'],before);self.assertEqual(receipt['fd_after']['inode'],before)
            self.assertNotEqual(receipt['path_after']['inode'],before);self.assertEqual(data,wav())
    def test_read_error_records_receipt_without_parser_or_fake_raw_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'audio.wav';source.write_bytes(wav());opening=Path.open;parser=Mock()
            def fail_read(path,mode='r',*args,**kwargs):
                if path==source and mode=='rb':raise PermissionError('synthetic read failure')
                return opening(path,mode,*args,**kwargs)
            with patch.object(Path,'open',fail_read),self.assertRaises(PermissionError):audio_prefix.observe(source,root/'evidence',parser)
            parser.assert_not_called();receipt=self.receipt(root);self.assertIsNone(receipt['snapshot'])
            self.assertEqual(receipt['classification'],'read-or-evidence-error')
    def test_existing_evidence_is_never_overwritten(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);self.observe(root,wav());before=(root/'evidence/receipt.json').read_bytes()
            with self.assertRaises(FileExistsError):audio_prefix.observe(root/'audio.wav',root/'evidence',oracle.wave_prefix)
            self.assertEqual((root/'evidence/receipt.json').read_bytes(),before)


class FlowEvidence(unittest.TestCase):
    def instance(self,root,enabled):
        instance=flow.Flow.__new__(flow.Flow);instance.out=root/'out';instance.out.mkdir()
        instance.s=SimpleNamespace(run=str(root),serial=lambda:'');instance.stop=strict_stop.StopState(enabled)
        instance.open_file=Mock(side_effect=RuntimeError('after baseline'));instance.close=Mock();instance.capture_cost=[]
        return instance
    def test_zero_incomplete_rejected_baseline_remains_unknown_not_measured_zero(self):
        for data in (b'',b'RIF',b'bad header'):
            with self.subTest(data=data),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary);(root/'audio.wav').write_bytes(data);instance=self.instance(root,True)
                with self.assertRaisesRegex(RuntimeError,'after baseline'):instance.audio()
                instance.open_file.assert_called_once();self.assertFalse(instance.stop.stopped)
                baseline=json.loads((instance.out/'audio-baseline.json').read_text())
                self.assertEqual(baseline['state'],'unknown');self.assertIsNone(baseline['frames'])
                self.assertEqual(next(instance.out.rglob('snapshot.bin')).read_bytes(),data)
    def test_legacy_invalid_baseline_still_continues_and_missing_valid_zero_do_not_stop(self):
        for data,enabled in [(b'bad header',False),(None,True),(wav(),True)]:
            with self.subTest(data=data,enabled=enabled),tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary)
                if data is not None:(root/'audio.wav').write_bytes(data)
                instance=self.instance(root,enabled)
                with self.assertRaisesRegex(RuntimeError,'after baseline'):instance.audio()
                instance.open_file.assert_called_once();self.assertFalse(instance.stop.stopped)
    def test_baseline_and_playback_use_snapshot_and_existing_owned_finalization(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'audio.wav';source.write_bytes(wav());instance=self.instance(root,True)
            payload=b'\1\0\xff\xff'*(44100*4);live=wav(payload,declared=0)
            instance.painted=Mock(return_value=True);instance.close=Mock()
            def action(label,view,send,predicate,timeout):
                self.assertEqual((label,view,timeout),('audio-play-output',9,45))
                serial='AUDIO-CONSUMER begin worker=7 rate=48000 channels=2\nAUDIO-CONSUMER end frames=192000 completed=192000 nonzero=383360\n'
                source.write_bytes(live);self.assertTrue(predicate(None,serial,''))
            instance.open_file=Mock(return_value={'view':9});instance.action=Mock(side_effect=action)
            with patch.object(flow.audio,'check_wave',return_value={'existing_qualifier':True}) as qualify:result=instance.audio()
            receipts=[json.loads(p.read_text()) for p in sorted(instance.out.rglob('receipt.json'))]
            self.assertEqual([r['classification'] for r in receipts],['valid-zero-frames','valid-pcm-frames'])
            raw=next((instance.out/'audio-prefix-observations/0001-playback').glob('*.bin')).read_bytes()
            self.assertEqual(raw,live);self.assertEqual(receipts[1]['parse']['result']['declared_data_bytes'],0)
            checkpoint=Path(result['qualified']['checkpoint']);qualified_bytes=checkpoint.read_bytes()
            self.assertEqual(struct.unpack_from('<I',qualified_bytes,40)[0],len(payload))
            self.assertEqual(qualified_bytes[44:],live[44:]);qualify.assert_called_once_with(checkpoint)
            instance.close.assert_called_once_with(9)

if __name__=='__main__':unittest.main()
