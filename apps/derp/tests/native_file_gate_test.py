"""Strict native-only file-operation observation controls; starts no guest."""
import importlib.util,unittest
from pathlib import Path
spec=importlib.util.spec_from_file_location('native_file_gate',Path(__file__).parents[1]/'native_file_gate.py');gate=importlib.util.module_from_spec(spec);spec.loader.exec_module(gate)
def response(cpp,key,method,path,gen=2):
    return f'derp-local admission cpp={cpp} generation={gen} method={method} path={path} key=Key {{ generation: ConnectionGeneration({gen}), id: {key} }}\nderp-local dispatch cpp={cpp} generation={gen} key={key} headers=200\nderp-local dispatch cpp={cpp} generation={gen} key={key} finish=0\n'
def transfer():
    return ('derp-native clipboard-read view=13 generation=18446744073709551615 count=1 cut=false\n'+response(21,8,'POST','/api/file-jobs')+response(22,9,'GET','/api/file-jobs/local-2-1')+'derp-native clipboard-complete view=13 generation=18446744073709551615 success=true accepted=true\n')
shell_spec=importlib.util.spec_from_file_location('native_file_shell',Path(__file__).resolve().parents[3]/'scripts/shell_oracle.py');shell=importlib.util.module_from_spec(shell_spec);shell_spec.loader.exec_module(shell)
class RenderedAnchors(unittest.TestCase):
    def test_latest_body_freshness_and_raster_cannot_use_matching_history(self):
        pixels=bytes([10,20,30])*64*64;frame=(64,64,pixels);regions=[(0,0,64,64)]
        value,count=shell.fingerprint(pixels,64,64,regions);proof=f'shell-body view=13 source={value:016x} output={value:016x} samples={count} nonuniform=true regions={regions!r}\n'
        self.assertTrue(gate.current_body(frame,proof,13,shell));self.assertFalse(gate.current_body(frame,proof,13,shell,after=len(proof)));self.assertFalse(gate.current_body(frame,proof,14,shell))
        other=bytes([70,80,90])*64*64;value2,count=shell.fingerprint(other,64,64,regions);latest=f'shell-body view=13 source={value2:016x} output={value2:016x} samples={count} nonuniform=true regions={regions!r}\n'
        self.assertTrue(shell.match_body(*frame,proof+latest,view=13));self.assertFalse(gate.current_body(frame,proof+latest,13,shell))
    def test_review_binds_exact_fresh_capture_fields_and_bounded_real_input_point(self):
        import json
        expected={'dialog':'Rename','input_name':'arm-notes.txt'};record={**expected,'sha256':'a'*64,'input_point':[220,320],'dialog_bounds':[186,250,448,164]};self.assertEqual(gate.review_record(json.dumps(record),expected,'a'*64,(50,90,720,484)),record)
        for bad in [{**record,'sha256':'b'*64},{**record,'input_name':'Loading'},{**record,'extra':True},{**record,'input_point':[True,250]},{**record,'input_point':[10,250]}]:
            with self.assertRaises(ValueError):gate.review_record(json.dumps(bad),expected,'a'*64,(50,90,720,484))
        with self.assertRaises(ValueError):gate.review_record('{"sha256":"a","sha256":"b"}',{},'b')
class PhysicalSequencing(unittest.TestCase):
    def test_one_escape_waits_fresh_normal_body_before_any_row_measurement(self):
        events=[];normal=(64,64,bytes([100,110,120])*64*64);modal=(64,64,bytes([80,90,100])*64*64);body=(0,0,64,64)
        def wait(name,predicate):
            events.append('wait');self.assertFalse(predicate(modal,'old body'));raise TimeoutError('actual normal listing not yet rendered')
        context={'capture':lambda name:(events.append('fresh-capture')or modal),'anchor':lambda name:(events.append('anchor')or 10),'tap':lambda code,**kwargs:events.append((code,kwargs['view'])),'wait':wait,'text':lambda:'','rows':lambda *args:(_ for _ in ()).throw(AssertionError('blurred modal reached row measurement')),'shell':shell,'geometry':gate.geometry.Geometry(gate.geometry.UI_MANIFEST),'receipt':None,'observation':{'started_ns':12,'finished_ns':13,'width':64,'height':64,'rgb_sha256':__import__('hashlib').sha256(modal[2]).hexdigest()},'last_completed':{13:11},'focused_bounds':lambda f:body,'body_bounds':lambda b:b}
        driver=gate.Driver(context);driver.body=lambda *args:body;driver.loaded=lambda *args:True;driver.backgrounds[13]=driver.background(normal,body)
        with self.assertRaises(TimeoutError):driver.dismiss(13,['Source','keep.txt'])
        self.assertEqual(events,['fresh-capture','anchor',('esc',13),'wait'])
    def test_row_action_never_uses_a_cached_or_blurred_frame(self):
        modal=(64,64,bytes([80,90,100])*64*64);normal=(64,64,bytes([100,110,120])*64*64);body=(0,0,64,64);events=[]
        def wait(name,predicate):
            events.append('fresh-observation');self.assertFalse(predicate(modal,''));raise TimeoutError('listing backdrop still visible')
        driver=gate.Driver({'wait':wait,'shell':shell,'receipt':None,'geometry':gate.geometry.Geometry(gate.geometry.UI_MANIFEST),'observation':{},'last_completed':{},'rows':lambda *args:(_ for _ in ()).throw(AssertionError('measured blurred rows'))});driver.body=lambda *args:body;driver.loaded=lambda *args:True;driver.backgrounds[13]=driver.background(normal,body)
        with self.assertRaises(TimeoutError):driver.row(13,['Source','keep.txt'],'Source')
        self.assertEqual(events,['fresh-observation'])
class ResponseObservation(unittest.TestCase):
    def test_response_requires_next_capture_start_and_retains_exact_boundary(self):
        import time,json,hashlib,tempfile
        from unittest.mock import patch
        from types import SimpleNamespace
        root=Path(__file__).resolve().parents[3]/'target';root.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root,prefix='native-file-boundary-')as temporary:
            out=Path(temporary);frame=(2,2,b'RGB'*4);observation={'capture':'accepted.ppm','started_ns':100,'finished_ns':101,'width':2,'height':2,'rgb_sha256':hashlib.sha256(frame[2]).hexdigest()};response={'cpp':21,'generation':2,'key':8,'offset':5};result={}
            def wait(name,predicate,timeout):
                self.assertFalse(predicate(frame,'native receipt'));self.assertFalse(predicate(frame,'native receipt'));observation['started_ns']=201;observation['finished_ns']=202;self.assertTrue(predicate(frame,'native receipt'));return frame
            context={'out':out,'result':result,'receipt':SimpleNamespace(response=lambda *args,**kwargs:response),'observation':observation,'last_completed':{13:150},'wait':wait}
            driver=gate.Driver(context);driver.loaded=lambda *args:True
            with patch.object(time,'monotonic_ns',return_value=200):self.assertEqual(driver.after_response('observed',13,'/api/files',4),frame)
            entries=json.loads((out/'native-boundaries.json').read_text());self.assertEqual(entries,result['native_observation_boundaries']);self.assertEqual(entries[0]['receipt'],response);self.assertEqual(entries[0]['seen_ns'],200);self.assertEqual(entries[0]['capture'],'accepted.ppm')
class RowObservation(unittest.TestCase):
    def test_accepted_measured_rows_retain_exact_stage_view_and_completion_boundary(self):
        import json,tempfile
        root=Path(__file__).resolve().parents[3]/'target';root.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root,prefix='native-row-boundary-')as temporary:
            out=Path(temporary);result={};frame=(2,2,b'RGB'*4);stage={'capture':'row.ppm','serial_end':101}
            def wait(name,predicate):self.assertTrue(predicate(frame,'current native body'));return frame
            context={'out':out,'result':result,'stages':{'row':stage},'last_completed':{13:90},'wait':wait};driver=gate.Driver(context);driver.observed_after[13]=95;driver.observed_rows=lambda f,s,v,n:(v,n)==(13,2)
            self.assertEqual(driver.rows_wait('row',13,2),frame);rows=json.loads((out/'native-rows.json').read_text());self.assertEqual(rows,result['native_row_observations']);self.assertEqual(rows,[{'stage':'row','view':13,'count':2,'capture':'row.ppm','serial_end':101,'completed_ns':95}])
class FinalImageRow(unittest.TestCase):
    def test_files_image_uses_fresh_driver_row_and_basic_preserves_icon_point(self):
        from types import SimpleNamespace
        spec=importlib.util.spec_from_file_location('native_file_host_controls',Path(__file__).parents[1]/'native_host.py');host=importlib.util.module_from_spec(spec);spec.loader.exec_module(host);events=[];cached=(2,2,b'old'*4)
        driver=SimpleNamespace(names=lambda directory:['arm-colors.png'],row=lambda view,names,name:(events.append((view,names,name))or(123,456)))
        import ast
        tree=ast.parse(Path(host.__file__).read_text());main=next(node for node in tree.body if isinstance(node,ast.FunctionDef)and node.name=='main');assignments=[node for node in ast.walk(main)if isinstance(node,ast.Assign)and any(isinstance(target,ast.Name)and target.id=='point'for target in node.targets)];self.assertEqual(len(assignments),1)
        code=compile(ast.Module(body=assignments,type_ignores=[]),host.__file__,'exec')
        env={'image_point':host.image_point,'frame':cached,'file_driver':driver,'library_view':16,'icon_row':lambda *args:(_ for _ in ()).throw(AssertionError('cached icon frame used'))};exec(code,env)
        self.assertEqual(env['point'],(123,456));self.assertEqual(events,[(16,['arm-colors.png'],'arm-colors.png')])
        import copy
        mutant=copy.deepcopy(assignments[0]);mutant.value.args[1]=ast.Constant(value=None);mutant=ast.fix_missing_locations(ast.Module(body=[mutant],type_ignores=[]))
        with self.assertRaisesRegex(AssertionError,'cached icon frame used'):exec(compile(mutant,host.__file__,'exec'),env)
        env.update(file_driver=None,library_view=3,icon_row=lambda frame,kind:42 if frame is cached and kind=='image'else None);exec(code,env);self.assertEqual(env['point'],(200,42))
class ReturnedFreshFrame(unittest.TestCase):
    def test_new_root_baseline_uses_returned_observed_frame_not_initial_wait(self):
        from types import SimpleNamespace
        old=(64,64,bytes([10,20,30])*64*64);fresh=(64,64,bytes([70,80,90])*64*64);body=(0,0,64,64);serial='derp-native launch view=9 status=0 producer=1 app=8 reopen=false\n'
        def wait(name,predicate,*args):self.assertTrue(predicate(old,serial));return old
        context={'anchor':lambda name:0,'chord':lambda *args,**kwargs:None,'wait':wait,'text':lambda:serial,'native':SimpleNamespace(ready_for_view=lambda *args:True),'receipt':SimpleNamespace(response=lambda *args,**kwargs:True),'rows':lambda *args:list(range(6))}
        driver=gate.Driver(context);driver.body=lambda *args:body;driver.loaded=lambda *args:True;driver.after_response=lambda *args,**kwargs:fresh
        calls=[]
        def launch_chord(action,after,path):calls.append((action,after,path));driver.foreground=9;return 9,old
        driver.launch_chord=launch_chord # Ownership has its own actual-controller tests.
        self.assertEqual(driver.root_view(),9);self.assertEqual(driver.backgrounds[9],driver.background(fresh,body));self.assertNotEqual(driver.backgrounds[9],driver.background(old,body))
        self.assertEqual(calls,[('native-files-01-new-root',0,'/api/files?virtual_browser=true&dir=&offset=0')])
class InspectionBounds(unittest.TestCase):
    def test_local_waits_preserve_basic_and_cannot_extend_files_deadline(self):
        self.assertEqual(gate.bounded_deadline(20,60),80)
        self.assertEqual(gate.bounded_deadline(20,60,240),80)
        self.assertEqual(gate.bounded_deadline(230,60,240),240)
        self.assertEqual(gate.bounded_deadline(241,60,240),240)

    def temporary(self):
        import tempfile
        root=Path(__file__).resolve().parents[3]/'target';root.mkdir(exist_ok=True);temporary=tempfile.TemporaryDirectory(dir=root,prefix='native-file-inspection-');self.addCleanup(temporary.cleanup);return Path(temporary.name)
    def test_total_deadline_prevents_capture_and_refresh_never_resets_local_deadline(self):
        import time,json,hashlib
        from unittest.mock import patch
        from types import SimpleNamespace
        out=self.temporary();captures=[];raw=b'same captured bytes';digest=hashlib.sha256(raw).hexdigest()
        def capture(name):
            captures.append(name);(out/name).write_bytes(raw);(out/'inspect-refresh.json').write_text(json.dumps({'sha256':digest,'capture':name,'inspection_sequence':0}));return (64,64,b'RGB'*4096)
        context={'out':out,'deadline':10,'capture':capture,'alive':lambda:True,'inputs':SimpleNamespace(sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()),'text':lambda:''}
        driver=gate.Driver(context);driver.loaded=lambda *args:True;driver.body=lambda *args:(0,0,64,64)
        with patch.object(time,'monotonic',return_value=11),self.assertRaises(TimeoutError):driver.review('inspect',{})
        self.assertEqual(captures,[])
        context['deadline']=1000
        with patch.object(time,'monotonic',side_effect=[0,0,1,61]),self.assertRaises(TimeoutError):driver.review('inspect',{})
        self.assertEqual(len(captures),1);self.assertTrue((out/'inspect-refresh-00.json').is_file())
    def test_identical_pixels_after_refresh_cannot_accept_old_capture_review_identity(self):
        import time,json,hashlib
        from unittest.mock import patch
        from types import SimpleNamespace
        out=self.temporary();captures=[];raw=b'unchanged captured bytes';digest=hashlib.sha256(raw).hexdigest()
        def capture(name):
            captures.append(name);(out/name).write_bytes(raw)
            if len(captures)==1:(out/'inspect-refresh.json').write_text(json.dumps({'sha256':digest,'capture':name,'inspection_sequence':0}))
            else:(out/'inspect-reviewed.json').write_text(json.dumps({'sha256':digest,'capture':captures[0],'inspection_sequence':0,'readable_text':'payload'}))
            return (64,64,b'RGB'*4096)
        context={'out':out,'deadline':1000,'capture':capture,'alive':lambda:True,'inputs':SimpleNamespace(sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()),'text':lambda:''}
        driver=gate.Driver(context);driver.loaded=lambda *args:True;driver.body=lambda *args:(0,0,64,64)
        with patch.object(time,'monotonic',return_value=0),self.assertRaisesRegex(ValueError,'review differs'):driver.review('inspect',{'readable_text':'payload'})
        self.assertEqual(len(captures),2);self.assertTrue(all((out/name).is_file()for name in captures));self.assertTrue((out/'inspect-refresh-00.json').is_file())
class CaptureFreshness(unittest.TestCase):
    def test_start_must_follow_completion_and_be_bound_to_this_frame(self):
        import hashlib
        frame=(2,2,b'RGB'*4);started=55304031451244;observation={'started_ns':started,'finished_ns':started+1000,'width':2,'height':2,'rgb_sha256':hashlib.sha256(frame[2]).hexdigest()}
        self.assertTrue(gate.fresh_observation(observation,frame,55301685117147));self.assertFalse(gate.fresh_observation(observation,frame,55306107071003));self.assertFalse(gate.fresh_observation(observation,frame,started))
        self.assertFalse(gate.fresh_observation({**observation,'finished_ns':started+100000},frame,started+1),'capture END cannot substitute for capture START')
        self.assertFalse(gate.fresh_observation(observation,(2,2,b'old'*4),0));self.assertFalse(gate.fresh_observation({**observation,'width':3},frame,0));self.assertFalse(gate.fresh_observation({**observation,'started_ns':float(started)},frame,0))
class FailureOwnership(unittest.TestCase):
    def test_cleanup_escalates_only_owned_child_and_still_reaps_second_child(self):
        import subprocess
        class Child:
            def __init__(self,pid,hang=False):self.pid=pid;self.hang=hang;self.code=None;self.events=[]
            def poll(self):return self.code
            def terminate(self):self.events.append('terminate')
            def kill(self):self.events.append('kill');self.hang=False
            def wait(self,timeout):
                self.events.append(('wait',timeout))
                if self.hang:raise subprocess.TimeoutExpired('owned-test-child',timeout)
                self.code=-9;return self.code
        first=Child(10,True);second=Child(11);records=gate.cleanup_owned([('qemu',first),('fixture',second)]);self.assertEqual(len(records),2);self.assertTrue(records[0]['termination_timeout']);self.assertTrue(records[0]['kill']);self.assertEqual(second.events,['terminate',('wait',10)]);self.assertEqual(records[1]['exit'],-9)
    def test_failure_diagnostics_use_same_peer_before_rethrow_and_preserve_native_error(self):
        import tempfile,json
        from pathlib import Path
        root=Path(__file__).resolve().parents[3]/'target';root.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root,prefix='native-file-failure-')as temporary:
            out=Path(temporary);calls=[]
            def call(name,args=None):calls.append(name);return {'status':'paused'}if name=='query-status'else'PC=actual retained probe'
            with self.assertRaisesRegex(RuntimeError,'native failed'):
                with gate.failure_diagnostics(out,lambda:call):raise RuntimeError('native failed')
            self.assertEqual(calls,['query-status','human-monitor-command']);record=json.loads((out/'failure.json').read_text());self.assertEqual(record['registers'],'PC=actual retained probe');self.assertIn('native failed',record['error'])
class NativeTransfer(unittest.TestCase):
    def test_actual_local_identity_and_clipboard_epoch_are_distinct(self):
        result=gate.transfer(transfer(),13,False);self.assertEqual(result['clipboard_generation'],2**64-1);self.assertEqual(result['connection_generation'],2);self.assertEqual(result['job'],'local-2-1');self.assertEqual(result['post_cpp'],21)
        self.assertIsNone(gate.transfer(transfer().split('derp-native clipboard-complete')[0],13,False))
    def test_actual_copied_dialog_overview_get_does_not_become_a_job_poll(self):
        original=transfer();summary=response(19,6,'GET','/api/file-jobs');observed=gate.transfer(summary+original,13,False);self.assertEqual(observed['poll_cpp'],[22]);self.assertEqual(observed['job'],'local-2-1')
        with self.assertRaises(ValueError):gate.transfer(summary+original.replace('/api/file-jobs/local-2-1','/api/file-jobs'),13,False)
    def test_wrong_receipt_generation_cpp_status_and_job_identity_cannot_qualify(self):
        original=transfer()
        for before,after in [('view=13 generation=18446744073709551615 success','view=14 generation=18446744073709551615 success'),('success=true','success=false'),('accepted=true','accepted=false'),('count=1','count=2'),('cut=false','cut=true'),('local-2-1','local-3-1'),('headers=200','headers=404'),('cpp=21 generation=2 key=8 finish=0','cpp=99 generation=2 key=8 finish=0'),('ConnectionGeneration(2)','ConnectionGeneration(3)'),('finish=0','finish=8')]:
            with self.subTest(after=after),self.assertRaises(ValueError):gate.transfer(original.replace(before,after,1),13,False)
    def test_stale_missing_duplicate_and_out_of_order_events_are_rejected(self):
        original=transfer()
        for value in [original+response(23,10,'POST','/api/file-jobs'),original+response(23,10,'GET','/api/file-jobs/local-2-2'),original+original,original.replace('derp-native clipboard-complete','derp-native clipboard-set view=13 count=1 cut=true accepted=true\nderp-native clipboard-complete'),original.replace('derp-local dispatch cpp=22 generation=2 key=9 finish=0\n',''),original.replace('local-2-1','native-2-1')]:
            with self.assertRaises(ValueError):gate.transfer(value,13,False)
        complete=original.splitlines()[-1]+'\n'
        with self.assertRaises(ValueError):gate.transfer(complete+original[:-len(complete)],13,False)
        self.assertIsNone(gate.transfer(original,13,False,after=len(original)))
    def test_global_ids_and_canonical_u64_values_are_not_reused_or_fabricated(self):
        original=transfer();complete=original.splitlines()[-1]+'\n'
        for cpp,key in [(21,10),(23,9)]:
            value=original.replace(complete,response(cpp,key,'GET','/api/file-jobs/local-2-1')+complete)
            with self.assertRaises(ValueError):gate.transfer(value,13,False)
        for epoch in ('0','01',str(2**64)):
            with self.assertRaises(ValueError):gate.transfer(original.replace(str(2**64-1),epoch),13,False)
    def test_reopen_requires_full_retirement_same_app_and_new_view_after_action(self):
        old='derp-native launch view=5 status=0 producer=1 app=4 reopen=true\n'
        retirement='Shell retirement cancel view=5\nShell retirement collected view=5\nShell retirement barrier view=5\nderp-native closed view=5 result=Ok(())\n';anchor=len(old+retirement)
        new='derp-native launch view=9 status=0 producer=1 app=4 reopen=true\n'
        self.assertEqual(gate.reopened(old+retirement+new,5,anchor),9)
        for value in [old+new,old+retirement+new.replace('app=4','app=8'),old+retirement+new.replace('view=9','view=5'),old+retirement+new.replace('reopen=true','reopen=false')]:self.assertIsNone(gate.reopened(value,5,anchor))
        self.assertIsNone(gate.reopened(old+retirement+new,5,len(old+retirement+new)))
        with self.assertRaises(ValueError):gate.reopened(old+retirement+new+new.replace('view=9','view=10'),5,anchor)
if __name__=='__main__':unittest.main()
