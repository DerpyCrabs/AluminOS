import hashlib
import json
import os
import re
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import flow
import listing_ready as listing
import oracle

BOUNDS=(20,50,600,400)


def scene(modal=False):
    width,height=720,540;pixels=bytearray()
    for y in range(height):
        for x in range(width):pixels.extend((50+x%20,55+y%20,75) if modal else (20+x%20,25+y%20,45))
    def fill(x,y,w,h,color):
        for row in range(y,y+h):pixels[(row*width+x)*3:(row*width+x+w)*3]=bytes(color)*w
    if not modal:
        for y in (176,213):fill(36,y,12,18,(10,110,240))
    return width,height,bytes(pixels)


def proofs(frame,view=13):
    lines=[]
    for kind,identity,regions in [('body',view,[oracle.body_bounds(BOUNDS)]),('overlay',2,[(0,0,720,40)])]:
        value,count=oracle.fingerprint(frame,regions)
        lines.append(f'shell-{kind} view={identity} source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions}')
    return '\n'.join(lines)+'\n'


ESC='Shell input adopted view=13 token=39 key=27 label=0 down=1\nShell input completed view=13 token=39 status=0\nShell input adopted view=13 token=40 key=27 label=0 down=0\nShell input completed view=13 token=40 status=0\n'


class ListingReady(unittest.TestCase):
    def call(self,frame=None,serial=None,**changes):
        frame=scene() if frame is None else frame
        kwargs=dict(after_ns=10,capture_start_ns=11,capture_end_ns=12,expected_count=2)|changes
        with patch.object(oracle,'focused_bounds',return_value=BOUNDS):
            return listing.ready(frame,proofs(frame) if serial is None else serial,13,BOUNDS,**kwargs)
    def test_current_normal_requires_measured_rows_body_overlay_and_start_after_action(self):
        self.assertEqual(len(self.call()['centers']),2)
        for changes in [dict(capture_start_ns=9),dict(capture_start_ns=10),dict(capture_end_ns=10),dict(expected_count=3)]:
            with self.subTest(changes=changes),self.assertRaises(ValueError):self.call(**changes)
    def test_current_modal_with_valid_body_and_overlay_is_rejected(self):
        frame=scene(modal=True);self.assertTrue(oracle.attest(frame,proofs(frame),13)['available'])
        with self.assertRaisesRegex(ValueError,'no measured normal'):self.call(frame)
    def test_latest_proof_mismatch_missing_wrong_view_and_geometry_reject(self):
        serial=proofs(scene())
        for value in [serial.splitlines()[0]+'\n',serial.splitlines()[1]+'\n',proofs(scene(),view=14),
                      serial+proofs(scene(modal=True)).splitlines()[0]+'\n',serial+re.sub('source=[0-9a-f]{16}','source=0000000000000000',serial.splitlines()[1])+'\n']:
            with self.subTest(serial=value),self.assertRaises(ValueError):self.call(serial=value)
        with patch.object(oracle,'focused_bounds',return_value=(21,50,600,400)),self.assertRaisesRegex(ValueError,'geometry'):
            listing.ready(scene(),serial,13,BOUNDS,after_ns=10,capture_start_ns=11,capture_end_ns=12)
    def test_escape_pair_is_fresh_same_view_completed_and_successful(self):
        self.call(serial=ESC+proofs(scene()),escape_after=0)
        for value,after in [(ESC+proofs(scene()),len(ESC)),(ESC.replace('view=13','view=14')+proofs(scene()),0),
                            (ESC.replace('status=0','status=1')+proofs(scene()),0),(ESC.replace('down=0','down=1')+proofs(scene()),0)]:
            with self.subTest(value=value,after=after),self.assertRaises(ValueError):self.call(serial=value,escape_after=after)
    def test_flow_wait_observes_fresh_frame_instead_of_cached_modal(self):
        with tempfile.TemporaryDirectory() as temp:
            instance=flow.Flow.__new__(flow.Flow);instance.frame=scene(modal=True);instance.out=Path(temp)
            instance.windows={13:{'directory':'CopyTarget'}};instance.bounds=lambda view:BOUNDS
            instance.get=lambda path:{'files':[{'path':'CopyTarget/Source'},{'path':'CopyTarget/keep.txt'}]}
            def wait(label,predicate):
                instance.capture_cost=[{'start_ns':11,'end_ns':12}]
                with self.assertRaises(ValueError):predicate(instance.frame,ESC+proofs(instance.frame),'')
                normal=scene();instance.capture_cost=[{'start_ns':9,'end_ns':12}]
                with self.assertRaises(ValueError):predicate(normal,ESC+proofs(normal),'')
                instance.capture_cost=[{'start_ns':11,'end_ns':12}]
                evidence=predicate(normal,ESC+proofs(normal),'');instance.frame=normal;return normal,12,evidence
            instance.wait=wait
            with patch.object(oracle,'focused_bounds',return_value=BOUNDS):
                result=instance.clipboard_listing(13,'post-escape',10,escape_after=0)
            self.assertEqual(result['centers'],oracle.row_centers(instance.frame,oracle.body_bounds(BOUNDS)))
            self.assertTrue((instance.out/'post-escape-listing.json').is_file())
    def test_clipboard_row_uses_fresh_receipt_never_cached_frame_or_offscreen_fallback(self):
        instance=flow.Flow.__new__(flow.Flow);instance.frame=scene(modal=True);instance.bounds=lambda view:BOUNDS;instance.body=lambda view:oracle.body_bounds(BOUNDS)
        instance.row=lambda *args:self.fail('must not use cached row');instance.activate_row=lambda *args,**kwargs:self.fail('must not enter general fallback')
        clicks=[];instance.click=lambda *point:clicks.append(point)
        receipt={'view':13,'bounds':list(BOUNDS),'centers':[185,222],'row_paths':['Source','CopyTarget']}
        instance.clipboard_row(13,'Source',receipt);self.assertEqual(clicks,[(180,185)])
        self.assertEqual(instance.clipboard_point(13,'Source',receipt,inset=150),(170,185))
        for changes in [dict(view=14),dict(centers=[]),dict(row_paths=['Source','Source']),dict(bounds=[1,2,3,4])]:
            with self.subTest(changes=changes),self.assertRaisesRegex(ValueError,'offscreen'):instance.clipboard_row(13,'Source',receipt|changes)
    def test_full_clipboard_stops_before_cut_or_reopen_if_post_escape_listing_is_modal(self):
        with tempfile.TemporaryDirectory() as temp:
            instance=flow.Flow.__new__(flow.Flow);instance.library=Path(temp);(instance.library/'Source').mkdir()
            (instance.library/'Source/payload.txt').write_bytes(b'payload');events=[]
            instance.s=SimpleNamespace(serial=lambda:'',requests=lambda:'');instance.body=lambda view:BOUNDS;instance.now=lambda:1
            instance.fresh_explorer=lambda:(events.append('open') or 13);instance.row=lambda *args:(100,100)
            instance.clipboard_row=lambda *args,**kwargs:events.append('row')
            instance.activate_row=lambda *args,**kwargs:events.append('row');instance.chord=lambda *keys:events.append(keys)
            instance.key=lambda code:events.append(code);instance.clipboard_transfer=lambda *args,**kwargs:{'copy':'completed'}
            def listing(view,label,*args,**kwargs):
                if label=='clipboard-copy-normal':raise ValueError('modal remains current')
                return {'centers':[100]}
            instance.clipboard_listing=listing
            with self.assertRaisesRegex(ValueError,'modal'):instance.clipboard()
            self.assertEqual(events.count('open'),1);self.assertNotIn(('ctrl','x'),events)


@unittest.skipUnless(os.environ.get('ALUMINOS_CLIPBOARD_CAPTURE_ROOT'),'explicit retained corrected03 raw replay required')
class ActualCorrected03(unittest.TestCase):
    def test_exact_normal068_modal070_with_actual_escape_and_capture_boundaries(self):
        root=Path(os.environ['ALUMINOS_CLIPBOARD_CAPTURE_ROOT']);serial=(root/'serial.log').read_text();packets=[json.loads(l) for l in (root/'qmp.jsonl').read_text().splitlines()]
        sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
        self.assertEqual(sha(root/'serial.log'),'7654e6bd8905e70104ea7767c2704a53a5310258b4032787589a52de43978f21')
        self.assertEqual(sha(root/'qmp.jsonl'),'9f01f1abdacfe89dce95e91402f80e09640ed17a55aadb8b0f96225704c41b42')
        escapes=[];captures={}
        for index,packet in enumerate(packets):
            if 'sent_ns' not in packet:continue
            command=packet.get('execute');response=next((p for p in packets[index+1:] if p.get('execute')==command and 'received_ns' in p),None)
            if command=='input-send-event' and packet['arguments'].get('events')==[{'type':'key','data':{'down':False,'key':{'type':'qcode','data':'esc'}}}]:escapes.append(response['received_ns'])
            if command=='screendump':captures[Path(packet['arguments']['filename']).name]=(packet['sent_ns'],response['received_ns'])
        self.assertEqual(escapes,[55301686088987,55306108057052])
        cases=[('copy-directory-068.ppm','f912427cf6e6fc74a4bf3951d0fdae610af917a669fa6ef4fddc9d0141dbd98b',348495,'e91bcb4fab6eeb9fdadb806b9acbe5f8fc2f3084abbb6a976dcd9d0c474a4243'),
               ('clipboard-copy-070.ppm','24698940267d147fa31c02320aa9d11768899d3cb70ecd77f8ef1e1975ff16e0',359716,'2a6b722bbcc43e71decf2aee33f4c397ef59095b7bd2153163fe3a8b49c33a4c')]
        frames=[]
        for name,digest,end,prefix_digest in cases:
            path=root/'flow'/name;self.assertEqual(sha(path),digest);frame=oracle.parse_ppm(path.read_bytes());prefix=serial[:end]
            self.assertEqual(hashlib.sha256(prefix.encode()).hexdigest(),prefix_digest);self.assertTrue(oracle.attest(frame,prefix,13)['available'])
            overlay=oracle.latest_proof(prefix,2,'overlay');self.assertEqual(oracle.fingerprint(frame,overlay['regions']),(overlay['source'],overlay['count']))
            frames.append((frame,prefix,captures[name]))
        normal,prefix,times=frames[0]
        evidence=listing.ready(normal,prefix,13,(48,88,720,520),after_ns=escapes[0],capture_start_ns=times[0],capture_end_ns=times[1],expected_count=1,escape_after=346056)
        self.assertEqual(len(evidence['centers']),1) # genuinely fresh after EARLIER Escape, before Copy
        self.assertEqual(len(oracle.row_centers(normal,oracle.body_bounds((48,88,720,520)))),1) # old cached-row pattern has no freshness test
        with self.assertRaisesRegex(ValueError,'not fresh'):
            listing.ready(normal,prefix,13,(48,88,720,520),after_ns=escapes[1],capture_start_ns=times[0],capture_end_ns=times[1])
        modal,prefix,times=frames[1]
        with self.assertRaisesRegex(ValueError,'no measured normal'):
            listing.ready(modal,prefix,13,(48,88,720,520),after_ns=escapes[0],capture_start_ns=times[0],capture_end_ns=times[1],escape_after=346056)


if __name__=='__main__':unittest.main()
