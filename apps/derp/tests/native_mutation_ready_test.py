"""Post-mutation readiness is a rendered/observed barrier, not a response bit."""
import importlib.util,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(n,p):
 s=importlib.util.spec_from_file_location(n,p);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);return m
gate=load('mutation_gate',ROOT/'apps/derp/native_file_gate.py');receipt=load('mutation_receipt',ROOT/'apps/derp/native_host_oracle.py')
def request(cpp,key,method,path,gen=2):return f'derp-local admission cpp={cpp} generation={gen} method={method} path={path} key=Key {{ generation: ConnectionGeneration({gen}), id: {key} }}\n'
def dispatched(cpp,key,gen=2,status=200):return f'derp-local dispatch cpp={cpp} generation={gen} key={key} headers={status}\nderp-local dispatch cpp={cpp} generation={gen} key={key} finish=0\n'
POST=request(110,108,'POST','/api/files/rename')+dispatched(110,108)
GET=request(111,109,'GET','/api/files?virtual_browser=true&dir=&offset=0')+dispatched(111,109)
class MutationReadiness(unittest.TestCase):
 def test_post_and_fresh_first_root_get_need_distinct_successful_owned_completion(self):
  record=gate.rename_responses(POST+GET,0,receipt);self.assertEqual((record['post']['cpp'],record['get']['cpp']),(110,111));self.assertLess(record['post_finish_end'],record['get']['offset']);self.assertIsNone(gate.rename_responses(POST,0,receipt)['get'])
  self.assertIsNone(gate.rename_responses(GET+POST,0,receipt)['get'])
  for raw in [POST.replace('generation=2','generation=3').replace('Generation(2)','Generation(3)')+GET,POST+GET+dispatched(111,109),POST+GET.replace('generation=2','generation=3').replace('Generation(2)','Generation(3)'),POST+GET.replace('cpp=111','cpp=110'),POST+GET+POST,POST+GET.replace('headers=200','headers=500'),POST+GET.replace('finish=0','finish=8')]:
   with self.subTest(raw=raw),self.assertRaises(ValueError):gate.rename_responses(raw,0,receipt)
  self.assertIsNone(gate.rename_responses(POST+GET.replace('dir=&','dir=CopyTarget&'),0,receipt)['get'])

class MutationController(unittest.TestCase):
 def test_actual_controller_latches_post_get_then_normal_review_before_existing_reopen(self):
  import hashlib,tempfile,time,types,copy
  fixtures=load('mutation_frames',Path(__file__).with_name('native_file_focus_test.py'));normal=fixtures.frame(True);pixels=bytearray(normal[2]);fixtures.data.paint(pixels,(48,124,720,472),(22,22,22));modal=(1024,768,bytes(pixels));state={'frame':modal,'serial':fixtures.data.serial(modal)+POST+GET};stages={};observations={};current={};result={};actions={'planned-rename-submit':0};(ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='mutation-readiness-')as temporary:
   out=Path(temporary);baseline=fixtures.geometry.background(normal,fixtures.geometry.BODY)
   def capture(name,review=False):
    started=time.monotonic_ns();f=state['frame'];path=out/name;path.write_bytes(b'P6\n1024 768\n255\n'+f[2]);current.update(capture=name,started_ns=started,finished_ns=time.monotonic_ns(),width=1024,height=768,rgb_sha256=hashlib.sha256(f[2]).hexdigest());observations[name]=dict(current)
    if review:
     title=name.split('-inspection-')[0];(out/(title+'-reviewed.json')).write_text(__import__('json').dumps({**gate.POST_RENAME_REVIEW,'capture':name,'inspection_sequence':0,'sha256':hashlib.sha256(path.read_bytes()).hexdigest()}))
    return f
   def wait(name,predicate,*args):
    if name.endswith('rename-post-observed'):
     self.assertFalse(predicate(capture(name+'-first.ppm'),state['serial']));self.assertTrue(predicate(capture(name+'-fresh.ppm'),state['serial']))
    else:
     self.assertTrue(name.endswith('rename-normal'));state['frame']=normal;state['serial']+=fixtures.data.proof('body',3,fixtures.geometry.BODY_REGIONS,normal[2]);self.assertFalse(predicate(capture(name+'-first.ppm'),state['serial']));self.assertFalse(predicate(normal,state['serial']),'same pre-observation capture cannot qualify');self.assertTrue(predicate(capture(name+'-fresh.ppm'),state['serial']))
    stages[name]={'capture':current['capture'],'serial_end':len(state['serial']),'capture_started_ns':current['started_ns']};return state['frame']
   context={'out':out,'result':result,'stages':stages,'text':lambda:state['serial'],'geometry':fixtures.geometry.Geometry(fixtures.geometry.UI_MANIFEST),'shell':fixtures.shell,'receipt':receipt,'native':load('mutation_native',ROOT/'apps/derp/native_oracle.py'),'rows':fixtures.ppm.row_centers,'observation':current,'last_completed':{},'loaded':lambda *_:True,'wait':wait,'capture':lambda name:capture(name,True),'inputs':types.SimpleNamespace(sha=lambda path:hashlib.sha256(path.read_bytes()).hexdigest()),'alive':lambda:True,'deadline':time.monotonic()+240};driver=gate.Driver(context);driver.backgrounds[3]=baseline;record=driver.rename_ready(0);self.assertEqual(record['phase'],'complete');self.assertEqual(driver.records[-1]['record']['present'],'renamed.txt');self.assertEqual(len(result['native_observation_boundaries']),2)
   qualifier=load('mutation_qualifier',Path(__file__).with_name('native_files_qualify.py'));record.update(reopen_action='planned-reopen',reopen_after=len(state['serial']));actions['planned-reopen']=record['reopen_after'];keys=[]
   for index,(code,down)in enumerate([('ctrl',True),('shift',True),('t',True),('t',False),('shift',False),('ctrl',False)]):keys.append({'view':3,'code':code,'down':down,'serial_after':len(state['serial'])+index,'sent_ns':time.monotonic_ns()})
   # No guest/input exists: controlled key metadata tests the offline boundary.
   raw=state['serial']+'\n'*8;parsed={name:fixtures.ppm.parse_ppm((out/name).read_bytes())for name in observations}
   def verify(r=record,k=keys):qualifier.verify_rename_readiness(r,stages,result['native_observation_boundaries'],actions,k,observations,raw,parsed.__getitem__,driver.records[-1],baseline,context['geometry'],gate,receipt,fixtures.shell,fixtures.ppm)
   verify()
   for field,value in [('view',4),('ready_ns',keys[0]['sent_ns']+1),('post_finish_end',record['post_finish_end']-1),('reopen_after',0)]:
    bad=copy.deepcopy(record);bad[field]=value
    with self.subTest(field=field),self.assertRaises(ValueError):verify(bad)
   for changed in [keys[1:]+keys[:1],keys+keys]:
    with self.assertRaises(ValueError):verify(k=changed)
   with self.assertRaises(ValueError):driver.rename_ready(0)
 def test_missing_wrong_view_or_duplicate_barrier_stops_before_any_reopen_input(self):
  events=[]
  for value in [None,{'phase':'waiting'},{'phase':'complete','view':4,'source':'arm-notes.txt','destination':'renamed.txt'},{'phase':'complete','view':3,'source':'arm-notes.txt','destination':'renamed.txt','reopen_after':99}]:
   context={'result':{'rename_readiness':value}if value is not None else{},'chord':lambda *_:events.append('input')};driver=gate.Driver(context)
   with self.assertRaises(ValueError):driver.reopen(5,'renamed.txt',b'','saved')
  self.assertEqual(events,[])

if __name__=='__main__':unittest.main()
