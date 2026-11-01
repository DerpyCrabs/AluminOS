"""Response-after-capture controls using the actual Flow listing predicate."""
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import flow
import listing_ready
import oracle
from test_listing_ready import BOUNDS,scene,proofs

PATH='/api/files?virtual_browser=true&dir=CopyTarget&offset=0'
LINE='DERP GET '+PATH+' status=200\n'


class NavigationResponse(unittest.TestCase):
    def test_first_exact_identity_latches_clock_once_and_rejects_observation_capture(self):
        clock=[];response=listing_ready.ResponseSeen(PATH,len(LINE))
        now=lambda:(clock.append(13) or 13)
        self.assertFalse(response.observe(LINE,now));self.assertEqual(clock,[])
        self.assertFalse(response.observe(LINE+LINE,now));self.assertEqual(clock,[13])
        self.assertTrue(response.observe(LINE+LINE+LINE,lambda:self.fail('must not relatch')))
        self.assertEqual(response.receipt(),{'path':PATH,'request_after':len(LINE),'response_offset':len(LINE),'response_line':LINE.rstrip('\n'),'response_seen_ns':13})
        with self.assertRaisesRegex(ValueError,'identity changed'):response.observe('',now)
    def test_wrong_path_method_status_prefix_and_old_offset_cannot_observe_response(self):
        for text in [LINE.replace('CopyTarget','CopyTargetOther'),LINE.replace('offset=0','offset=0&extra=1'),
                     LINE.replace('GET','POST'),LINE.replace('200','500'),'prefix '+LINE]:
            with self.subTest(text=text):
                response=listing_ready.ResponseSeen(PATH,0)
                self.assertFalse(response.observe(text,lambda:self.fail('wrong response must not read clock')))
        response=listing_ready.ResponseSeen(PATH,len(LINE))
        self.assertFalse(response.observe(LINE,lambda:self.fail('old response must not read clock')))


class FlowNavigation(unittest.TestCase):
    def instance(self,out):
        instance=flow.Flow.__new__(flow.Flow);instance.out=out;instance.windows={13:{'directory':'OldTarget'}}
        instance.bounds=lambda view:BOUNDS
        instance.get=lambda path:{'files':[{'path':'CopyTarget/Source'},{'path':'CopyTarget/keep.txt'}]}
        return instance
    def test_same_count_old_frame11_12_get_first_seen13_requires_fresh_next_frame(self):
        with tempfile.TemporaryDirectory() as directory:
            instance=self.instance(Path(directory));clock=[];instance.now=lambda:(clock.append(13) or 13)
            old=scene();pixels=bytearray(old[2]);offset=(86*old[0]+20)*3;pixels[offset:offset+3]=b'\x01\x02\x03';new=(old[0],old[1],bytes(pixels))
            self.assertEqual(len(oracle.row_centers(old,oracle.body_bounds(BOUNDS))),len(oracle.row_centers(new,oracle.body_bounds(BOUNDS))))
            def wait(label,predicate):
                instance.capture_cost=[{'start_ns':11,'end_ns':12}]
                self.assertFalse(predicate(old,proofs(old),LINE)) # target response only before the saved offset
                self.assertEqual(clock,[])
                self.assertFalse(predicate(old,proofs(old),LINE+LINE)) # response becomes visible AFTER this capture
                self.assertEqual(clock,[13])
                receipt=json.loads((instance.out/'navigate-response.json').read_text())
                self.assertEqual(receipt['response_seen_ns'],13);self.assertEqual(receipt['rejected_capture']['end_ns'],12)
                for start,end in [(11,12),(12,14),(13,14)]:
                    instance.capture_cost=[{'start_ns':start,'end_ns':end}]
                    with self.assertRaisesRegex(ValueError,'not fresh'):predicate(old,proofs(old),LINE+LINE)
                instance.capture_cost=[{'start_ns':14,'end_ns':15}]
                value=predicate(new,proofs(new),LINE+LINE+LINE);self.assertEqual(clock,[13]);return new,15,value
            instance.wait=wait
            with patch.object(oracle,'focused_bounds',return_value=BOUNDS):
                evidence=instance.clipboard_listing(13,'navigate',10,directory='CopyTarget',request_after=len(LINE))
            self.assertEqual(evidence['after_ns'],13);self.assertEqual(evidence['action_after_ns'],10)
            self.assertEqual(evidence['response_seen_ns'],13);self.assertEqual(evidence['response']['response_offset'],len(LINE))
            self.assertEqual(instance.windows[13]['directory'],'CopyTarget')
    def test_action_boundary_remains_maximum_and_response_receipt_survives_timeout(self):
        with tempfile.TemporaryDirectory() as directory:
            instance=self.instance(Path(directory));instance.now=lambda:13;frame=scene()
            def wait(label,predicate):
                instance.capture_cost=[{'start_ns':11,'end_ns':12}];self.assertFalse(predicate(frame,proofs(frame),LINE))
                instance.capture_cost=[{'start_ns':14,'end_ns':15}]
                with self.assertRaisesRegex(ValueError,'not fresh'):predicate(frame,proofs(frame),LINE)
                raise TimeoutError('later normal frame unavailable')
            instance.wait=wait
            with patch.object(oracle,'focused_bounds',return_value=BOUNDS),self.assertRaises(TimeoutError):
                instance.clipboard_listing(13,'timeout',20,directory='CopyTarget',request_after=0)
            self.assertEqual(json.loads((instance.out/'timeout-response.json').read_text())['response_seen_ns'],13)
            self.assertFalse((instance.out/'timeout-listing.json').exists())
    def test_initial_root_and_reopen_share_response_boundary_saved_before_launch(self):
        for label in ['clipboard-source-ready','clipboard-move-root-ready']:
            with self.subTest(label=label):
                instance=flow.Flow.__new__(flow.Flow);state={'requests':'old log\n'};instance.s=SimpleNamespace(requests=lambda:state['requests']);instance.now=lambda:10
                def opened():state['requests']+=LINE;return 13
                instance.fresh_explorer=opened
                def listing(view,observed_label,after,**kwargs):
                    self.assertEqual((view,observed_label,after),(13,label,10));self.assertEqual(kwargs,{'directory':'','request_after':len('old log\n')});return {'root':'ready'}
                instance.clipboard_listing=listing
                self.assertEqual(instance.clipboard_explorer(label),(13,{'root':'ready'}))


if __name__=='__main__':unittest.main()
