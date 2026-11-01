import hashlib
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import clipboard_completion as clipboard
import flow

READ='derp-native clipboard-read view=13 generation=18446744073709551615 count=1 cut=false\n'
COMPLETE='derp-native clipboard-complete view=13 generation=18446744073709551615 success=true accepted=true\n'
HTTP='DERP POST /api/file-jobs status=200\nDERP GET /api/file-jobs/job-1 status=200\n'
JOB={'id':'job-1','operation':'copy','status':'completed','total':1,'completed':1,'skipped':0,'bytes':29,'current':'Source','conflict':None,'errors':[]}


class ClipboardCompletion(unittest.TestCase):
    def proof(self,serial=READ+COMPLETE,requests=HTTP,cut=False):return clipboard.observe(serial,requests,13,cut)
    def test_copy_and_cut_use_clipboard_epoch_and_guest_job(self):
        for cut in (False,True):
            serial=(READ+COMPLETE).replace('cut=false','cut='+str(cut).lower())
            proof=self.proof(serial,cut=cut)
            self.assertEqual(proof.read.clipboard_generation,2**64-1);self.assertEqual(proof.job_id,'job-1')
            self.assertEqual(clipboard.validate_job(proof,200,json.dumps(JOB|{'operation':'move' if cut else 'copy'}),29)['completed'],1)
            if cut:self.assertEqual(clipboard.validate_job(proof,200,json.dumps(JOB|{'operation':'move','bytes':0}),29)['bytes'],0)
    def test_incomplete_native_or_http_cannot_qualify(self):
        for serial,requests in [('',HTTP),(READ,HTTP),(COMPLETE,HTTP),(READ+COMPLETE,''),(READ+COMPLETE,HTTP.splitlines()[0]),(READ+COMPLETE,HTTP.splitlines()[1])]:
            with self.subTest(serial=serial,requests=requests):self.assertIsNone(self.proof(serial,requests))
    def test_other_view_wrong_generation_cut_count_failure_order_and_ambiguity_reject(self):
        for serial in [(READ+COMPLETE).replace('view=13','view=14'),READ+COMPLETE.replace('view=13','view=14'),
                       READ+COMPLETE.replace('generation=18446744073709551615','generation=1'),
                       (READ+COMPLETE).replace('generation=18446744073709551615','generation=0'),
                       READ.replace('cut=false','cut=true')+COMPLETE,READ.replace('count=1','count=2')+COMPLETE,
                       READ+COMPLETE.replace('success=true','success=false'),READ+COMPLETE.replace('accepted=true','accepted=false'),
                       COMPLETE+READ,READ+READ+COMPLETE,READ+COMPLETE+COMPLETE]:
            with self.subTest(serial=serial),self.assertRaises(ValueError):self.proof(serial)
    def test_wrong_job_multiple_posts_poll_before_post_and_failed_http_reject(self):
        for requests in [HTTP+'DERP GET /api/file-jobs/job-2 status=200\n',HTTP+HTTP,
                         '\n'.join(reversed(HTTP.splitlines())),HTTP.replace('POST /api/file-jobs status=200','POST /api/file-jobs status=500'),
                         HTTP.replace('job-1 status=200','job-1 status=404'),HTTP.replace('job-1','job-1?query')]:
            with self.subTest(requests=requests),self.assertRaises(ValueError):self.proof(requests=requests)
    def test_host_only_success_and_wrong_final_job_or_counters_never_qualify(self):
        with self.assertRaises(ValueError):clipboard.validate_job(None,200,json.dumps(JOB),29)
        for change in [dict(id='job-2'),dict(operation='move'),dict(status='running'),dict(errors=[{'path':'Source','message':'failed'}]),
                       dict(skipped=1),dict(total=2),dict(completed=0),dict(bytes=-1),dict(bytes=0),dict(bytes=30),dict(completed=True),dict(conflict={})]:
            with self.subTest(change=change),self.assertRaises(ValueError):clipboard.validate_job(self.proof(),200,json.dumps(JOB|change),29)
    def test_prior_receipts_are_excluded_by_current_action_slices(self):
        serial=READ+COMPLETE;requests=HTTP
        self.assertIsNone(self.proof(serial[len(serial):],requests[len(requests):]))
        self.assertIsNone(self.proof(serial[len(serial):],HTTP))
        self.assertIsNone(self.proof(READ+COMPLETE,requests[len(requests):]))
        self.assertIsNone(self.proof(requests=HTTP.replace('DERP ','HOST ')))
    def test_raw_host_failure_is_saved_and_hashed_before_assertion_and_never_retried(self):
        class Response:
            status=200
            def getheaders(self):return [('Content-Type','application/json')]
            def read(self):return json.dumps(JOB|{'id':'wrong'}).encode()
        connection=SimpleNamespace(request=lambda *args:None,getresponse=lambda:Response(),close=lambda:None)
        with tempfile.TemporaryDirectory() as temp,patch.object(clipboard.http.client,'HTTPConnection',return_value=connection):
            output=Path(temp)/'HOST.json'
            with self.assertRaisesRegex(ValueError,'identity'):clipboard.verify_host('http://127.0.0.1:32500',self.proof(),output,29)
            raw=json.loads(output.read_text());self.assertEqual(raw['namespace'],'HOST-independent-final-job-verification')
            self.assertEqual(raw['status'],200);self.assertEqual(hashlib.sha256(bytes.fromhex(raw['body_hex'])).hexdigest(),raw['body_sha256'])
            self.assertEqual(output.with_suffix('.sha256').read_text().strip(),hashlib.sha256(output.read_bytes()).hexdigest())
            with self.assertRaisesRegex(ValueError,'no retry'):clipboard.verify_host('http://127.0.0.1:32500',self.proof(),output,29)


class FlowCompletion(unittest.TestCase):
    def test_host_verification_failure_stops_action_without_host_retry(self):
        with tempfile.TemporaryDirectory() as temp:
            instance=flow.Flow.__new__(flow.Flow);instance.origin='http://127.0.0.1:32500';instance.out=Path(temp)
            path=instance.out/'payload';path.write_bytes(b'payload');instance.action_serial_offset=0
            instance.painted=lambda *args:True;instance.chord=lambda *args:None
            def action(name,view,send,complete,**options):
                for attempt in range(2):
                    with self.assertRaisesRegex(RuntimeError,'host failure'):complete(None,READ+COMPLETE,HTTP)
                raise RuntimeError('blocked action')
            instance.action=action
            with patch.object(clipboard,'verify_host',side_effect=ValueError('host failure')) as verify:
                with self.assertRaisesRegex(RuntimeError,'blocked action'):instance.clipboard_transfer('clipboard-copy',13,path,b'payload',False)
                verify.assert_called_once()
    def test_transfer_keeps_normal_bytes_paint_and_action_gates_and_current_offsets(self):
        with tempfile.TemporaryDirectory() as temp:
            instance=flow.Flow.__new__(flow.Flow);instance.origin='http://127.0.0.1:32500';instance.out=Path(temp)
            payload=instance.out/'payload';payload.write_bytes(b'payload');removed=instance.out/'removed';removed.write_bytes(b'old')
            instance.painted=lambda *args:False;instance.chord=lambda *keys:None
            def action(name,view,send,complete,**options):
                instance.action_serial_offset=len(READ+COMPLETE);send()
                self.assertFalse(complete(None,READ+COMPLETE,HTTP)) # old serial cannot satisfy new action
                fresh=READ+COMPLETE+READ+COMPLETE
                self.assertFalse(complete(None,fresh,HTTP)) # current bytes present, wrong pixels
                instance.painted=lambda *args:True
                self.assertFalse(complete(None,fresh,HTTP)) # move source not removed
                removed.unlink();payload.write_bytes(b'wrong')
                self.assertFalse(complete(None,fresh,HTTP));payload.write_bytes(b'payload')
                evidence=complete(None,fresh,HTTP);self.assertTrue(evidence)
                self.assertEqual(options,{'timeout':45});return evidence
            instance.action=action
            with patch.object(clipboard,'verify_host',return_value={'namespace':'HOST'}) as verify:
                result=instance.clipboard_transfer('clipboard-copy',13,payload,b'payload',False,removed)
                self.assertEqual(result,{'namespace':'HOST'});verify.assert_called_once()
    def test_copy_semantics_finish_before_next_physical_cut_or_open(self):
        with tempfile.TemporaryDirectory() as temp:
            instance=flow.Flow.__new__(flow.Flow);instance.library=Path(temp);instance.out=Path(temp);instance.origin='http://127.0.0.1:32500'
            (instance.library/'Source').mkdir();(instance.library/'Source/payload.txt').write_bytes(b'payload')
            events=[];instance.s=SimpleNamespace(requests=lambda:'',serial=lambda:'');instance.body=lambda view:(0,0,720,484);instance.frame=None
            def fresh():events.append('open');return 13
            instance.fresh_explorer=fresh;instance.activate_row=lambda *args,**kwargs:None;instance.wait=lambda *args:None
            instance.clipboard_row=lambda *args,**kwargs:None
            instance.key=lambda *args:None;instance.press=lambda *args:None;instance.click=lambda *args:None
            instance.chord=lambda *keys:events.append(keys)
            def action(name,view,send,complete,**options):
                instance.action_serial_offset=0;send()
                cut=name=='clipboard-move';serial=(READ+COMPLETE).replace('cut=false','cut='+str(cut).lower())
                target=instance.library/('MoveTarget' if cut else 'CopyTarget')/'Source/payload.txt';target.parent.mkdir(parents=True);target.write_bytes(b'payload')
                if cut:(instance.library/'CopyTarget/Source/payload.txt').unlink()
                self.assertFalse(complete(None,serial.splitlines()[0]+'\n',HTTP))
                if not cut:self.assertNotIn(('ctrl','x'),events);self.assertEqual(events.count('open'),1)
                result=complete(None,serial,HTTP);events.append(name+'-complete');return result
            instance.action=action;instance.painted=lambda *args:True
            instance.now=lambda:1;instance.row=lambda *args:(100,100)
            instance.bounds=lambda view:(0,0,720,520)
            def listing(view,label,after,**kwargs):
                events.append(label)
                instance.listing=[{'path':'CopyTarget/Source'},{'path':'CopyTarget/keep.txt'}]
                return {'view':13,'bounds':[0,0,720,520],'centers':[100,137],'row_paths':['CopyTarget/Source','CopyTarget/keep.txt']}
            instance.clipboard_listing=listing
            with patch.object(clipboard,'verify_host',return_value={'namespace':'HOST'}),patch.object(flow.oracle,'row_centers',return_value=[100]),patch.object(flow.time,'sleep'):
                result=instance.clipboard()
            self.assertLess(events.index('clipboard-copy-complete'),events.index(('ctrl','x')))
            for before,after in [('clipboard-copy-normal','clipboard-cut-ready'),('clipboard-cut-ready',('ctrl','x')),('clipboard-cut-dismissed','clipboard-move-root-ready')]:
                self.assertLess(events.index(before),events.index(after))
            self.assertLess(events.index('clipboard-copy-complete'),len(events)-1);self.assertTrue(result['source_preserved'])


if __name__=='__main__':unittest.main()
