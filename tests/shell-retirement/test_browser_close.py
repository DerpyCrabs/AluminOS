"""Controls for the actual Flow's bounded local retirement case; no guest claim."""
import importlib.util
from pathlib import Path
import sys
import unittest
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[1]/'tests/desktop-ux'))
import oracle
spec=importlib.util.spec_from_file_location('browser_close',HERE/'browser_close.py')
case=importlib.util.module_from_spec(spec);spec.loader.exec_module(case)

class Ready(unittest.TestCase):
    def inputs(self):
        width,height=800,560;pixels=bytearray(bytes((228,237,245))*width*height)
        for y in range(80,160):
            for x in range(24,344):pixels[(y*width+x)*3:(y*width+x)*3+3]=bytes((30,160,80))
        frame=(width,height,bytes(pixels));regions=[(0,0,width,height)]
        digest,count=oracle.fingerprint(frame,regions)
        serial=('AluminOS: browser-native shell-created id=4 view=5\n'
                'Shell browser document view=5 id=1:100 complete=true url='+case.URL+'\n'
                f'AluminOS: browser-native shell-body view=5 source={digest:016x} output={digest:016x} samples={count} nonuniform=true regions={regions}\n')
        requests=''.join('DERP GET '+case.PATH+suffix+' status=200\n' for suffix in ('','?depth=1','?depth=2'))+'DERP GET /api/events/stream status=200\n'*3
        return frame,serial,requests
    def test_production_identity_does_not_require_optional_probe_log(self):
        f,s,r=self.inputs()
        normal='\n'.join(line for line in s.splitlines() if not line.startswith('Shell browser document'))+'\n'
        self.assertTrue(case.ready(f,normal,r,5,(0,0,800,560),oracle))
        for bad in [normal.replace('id=4 view=5','id=4 view=6'),
                    normal.replace('id=4 view=5','id=0 view=5'),
                    normal.replace('AluminOS: browser-native shell-created id=4 view=5\n',''),
                    normal+'AluminOS: browser-native shell-created id=8 view=7\n']:
            self.assertFalse(case.ready(f,bad,r,5,(0,0,800,560),oracle))
    def test_exact_ready_requires_all_child_and_stream_requests_and_body_proof(self):
        f,s,r=self.inputs()
        self.assertTrue(case.ready(f,s,r,5,(0,0,800,560),oracle))
        for bad in [r.replace('?depth=2','?depth=3'),r.replace('GET /api/events/stream status=200\n','',1),r.replace('status=200','status=404',1)]:
            self.assertFalse(case.ready(f,s,bad,5,(0,0,800,560),oracle))
        for bad in [s.replace('view=5','view=6'),s.replace('shell-body view=5','shell-body view=6'),s.replace('complete=true','complete=false'),s.replace(case.URL,case.URL+'?old=1')]:
            self.assertFalse(case.ready(f,bad,r,5,(0,0,800,560),oracle))
    def test_waiting_or_blank_pixels_do_not_admit_request_receipts(self):
        f,s,r=self.inputs()
        for color in [(180,50,70),(228,237,245)]:
            bad=(f[0],f[1],bytes(color)*f[0]*f[1])
            self.assertFalse(case.ready(bad,s,r,5,(0,0,800,560),oracle))
    def test_cancellation_requires_fresh_right_view_pending_and_exact_finishes(self):
        tail='Shell retirement cancel view=5 requests=3 controllers=3\n'+''.join(f'HTTPS https request={i} error=Cancelled\nbrowser-response id={i} finish=6\n' for i in (10,11,12))
        self.assertEqual(case.cancellation(tail,5,0)['cancelled_requests'],[10,11,12])
        for bad in [tail.replace('view=5','view=6'),tail.replace('requests=3','requests=0'),tail.replace('id=11 finish=6','id=11 finish=0'),tail[:tail.index('browser-response id=12')]]:
            with self.assertRaises(ValueError):case.cancellation(bad,5,0)
        with self.assertRaises(ValueError):case.cancellation(tail,5,len(tail))
    def test_detached_ready_is_bound_to_explicit_url_and_loaded_children(self):
        f,s,r=self.inputs();url=case.URL+'?detach=1'
        changed_s=s.replace(case.URL+'\n',url+'\n')
        changed_r=r.replace(case.PATH+' status=200',case.PATH+'?detach=1 status=200')
        self.assertTrue(case.ready(f,changed_s,changed_r,5,(0,0,800,560),oracle,url))
        self.assertFalse(case.ready(f,s,changed_r,5,(0,0,800,560),oracle,url))
        self.assertFalse(case.ready(f,changed_s,r,5,(0,0,800,560),oracle,url))

        normal='\n'.join(line for line in changed_s.splitlines() if not line.startswith('Shell browser document'))+'\n'
        self.assertTrue(case.ready(f,normal,changed_r,5,(0,0,800,560),oracle,url))
        for bad in [normal.replace('id=4 view=5','id=4 view=6'),normal.replace('id=4 view=5','id=0 view=5'),normal+'shell-created id=9 view=6\n']:
            self.assertFalse(case.ready(f,bad,changed_r,5,(0,0,800,560),oracle,url))

    def test_detached_receipt_is_fresh_and_read_only_after_immediate_close(self):
        root=HERE.parents[1]/'target/shell-retirement';root.mkdir(parents=True,exist_ok=True)
        marker='DERP GET '+case.PATH+'?detached=1 status=200\n'
        serial='Shell retirement cancel view=5 requests=1 controllers=1\nhttps request=10 error=Cancelled\nbrowser-response id=10 finish=6\n'
        for observed in (True,False):
            with tempfile.TemporaryDirectory(dir=root) as out:
                events=[];closed=[False];reads=[0]
                def requests():
                    reads[0]+=1
                    if reads[0]==1:return marker  # historical receipt is rejected
                    self.assertTrue(closed[0],'must not wait for handler HTTP before close')
                    return marker+(marker if observed else '')
                def close(view):closed[0]=True;events.append(('close',view));return True
                flow=SimpleNamespace(out=Path(out),body=lambda view:(48,108,800,524),
                    click=lambda *p:events.append(('click',p)),key=lambda key:events.append(('key',key)),
                    close=close,now=lambda:123,s=SimpleNamespace(serial=lambda:'' if not closed[0] else serial,requests=requests))
                with patch.object(case,'_launch',return_value={'view':5}):
                    if observed:
                        result=case.exercise_detached(flow);self.assertTrue(result['detach']['handler_observed'])
                        self.assertEqual(result['fetch_cancellation']['pending_requests'],1)
                    else:
                        with self.assertRaisesRegex(ValueError,'DOM handler receipt missing'):case.exercise_detached(flow)
                self.assertEqual(events,[('click',(448,158)),('key','d'),('close',5)])
                self.assertTrue((Path(out)/'detached-action.json').is_file())
        with self.assertRaises(ValueError):case.cancellation(serial,5,0)

    def test_fixture_keeps_resources_same_origin_finite_and_explicit(self):
        html=case.FIXTURE.read_text()
        for expected in ["depth>2","fetch('/api/events/stream'","controller.abort(),120000","requestIdleCallback(","new MutationObserver(","queueMicrotask(","event.source!==child.contentWindow","state.child=true","Object.values(state).every(Boolean)"]:
            self.assertIn(expected,html)
        self.assertNotIn('https://www.',html);self.assertNotIn('setInterval(',html)
        self.assertIn("depth===0&&new URL(location.href).searchParams.get('detach')==='1'",html)
        self.assertLess(html.index('child.remove()'),html.index("fetch('/assets/shell-retirement.html?detached=1'"))

if __name__=='__main__':unittest.main()
