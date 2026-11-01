"""Planned first-Library focus, never an unfocused normal-row waiver."""
import copy,hashlib,importlib.util,json,tempfile,unittest
from pathlib import Path
from unittest.mock import patch
ROOT=Path(__file__).resolve().parents[3]
def load(n,p):
 s=importlib.util.spec_from_file_location(n,p);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);return m
data=load('focus_geometry_fixtures',Path(__file__).with_name('native_file_geometry_test.py'));geometry=data.geometry;shell=data.shell;receipt=data.receipt;gate=load('focus_gate',ROOT/'apps/derp/native_file_gate.py');ppm=load('focus_ppm',ROOT/'tests/desktop-ux/oracle.py')
def frame(active):
 f=data.frame();p=bytearray(f[2])
 for index in range(6):data.paint(p,(72,174+index*38,16,14),(0,150,230))
 if not active:
  mapping={(233,233,233):(40,40,40),(134,134,134):(79,79,79),(24,24,24):(183,183,183)}
  for y in range(88,124):
   for x in range(48,768):
    offset=(y*1024+x)*3;color=tuple(p[offset:offset+3]);p[offset:offset+3]=bytes(mapping.get(color,color))
 return(1024,768,bytes(p))
def pointer(kind,*,window='None',point=(408,106),buttons=None,status='Ok(Completed)'):
 if buttons is None:buttons=1 if kind==0 else 0
 return f'input-dispatch command=ViewPointer {{ window: {window}, kind: {kind}, x: {point[0]}, y: {point[1]}, button: {1 if kind in (0,1)else 0}, buttons: {buttons}, modifiers: 0, dx: 0, dy: 0 }} result={status}\n'
def focus(*,node=17,status='Ok(Completed)'):return f'input-dispatch command=ViewFocus {{ window: Some(WindowId(NodeId({node}))), active: true }} result={status}\n'
PACKETS=pointer(0)+focus()+pointer(1)
ESC='Shell input adopted view=2 token=4 key=27 label=0 down=0\nShell input completed view=2 token=4 status=0\n'
class PlannedFocus(unittest.TestCase):
 def setUp(self):self.g=geometry.Geometry(geometry.UI_MANIFEST);self.inactive=frame(False);self.active=frame(True);self.baseline=geometry.background(self.active,geometry.BODY)
 def test_inactive_admission_is_for_one_safe_titlepoint_not_normal_rows(self):
  serial=data.serial(self.inactive);self.assertEqual(self.g.inactive_library_focus_point(self.inactive,serial,3,shell,receipt,self.baseline),(408,106));self.assertFalse(self.g.normal(self.inactive,serial,3,shell,receipt,self.baseline,6,ppm.row_centers))
  with self.assertRaises(ValueError):self.g.body(self.inactive,serial,3,shell,receipt)
  with self.assertRaises(ValueError):self.g.inactive_library_focus_point(self.active,data.serial(self.active),3,shell,receipt,self.baseline)
  for point in [(748,106),(704,106),(68,106),(408,140),(True,106)]:
   with self.assertRaises(ValueError):geometry.safe_library_focus_point(point)
 def test_wrong_target_modal_stale_and_missing_owned_chrome_never_get_focuspoint(self):
  s=data.serial(self.inactive)
  with self.assertRaises(ValueError):self.g.inactive_library_focus_point(self.inactive,s,4,shell,receipt,self.baseline)
  p=bytearray(self.inactive[2]);data.paint(p,(48,124,720,472),(22,22,22));modal=(1024,768,bytes(p))
  with self.assertRaises(ValueError):self.g.inactive_library_focus_point(modal,data.serial(modal),3,shell,receipt,self.baseline)
  p=bytearray(self.inactive[2]);data.paint(p,(0,0,1024,40),(99,0,0));stale=s+data.proof('overlay',2,[(0,0,1024,40),data.TITLE,data.HANDLE],p)
  with self.assertRaises(ValueError):self.g.inactive_library_focus_point(self.inactive,stale,3,shell,receipt,self.baseline)
  with self.assertRaises(ValueError):self.g.inactive_library_focus_point(self.inactive,data.serial(self.inactive,overlay=[(0,0,1024,40),data.TITLE]),3,shell,receipt,self.baseline)
 def test_pointer_release_and_actual_focus_command_are_both_owned_and_unique(self):
  result=gate.library_focus_completion(PACKETS,(408,106),after=0);self.assertEqual(result['window_node'],17);self.assertEqual(result['point'],[408,106]);self.assertIsNone(gate.library_focus_completion(pointer(0)+focus(),(408,106),after=0))
  for changed in [PACKETS+pointer(1),PACKETS+focus(),focus()+pointer(0)+pointer(1),pointer(0)+focus(status='Ok(Rejected(2))')+pointer(1),pointer(0,window='Some(WindowId(NodeId(17)))')+focus()+pointer(1),pointer(0)+pointer(2,buttons=1)+focus()+pointer(1),pointer(0)+pointer(4)+focus()+pointer(1),pointer(0,point=(748,106))+focus()+pointer(1)]:
   with self.subTest(changed=changed),self.assertRaises(ValueError):gate.library_focus_completion(changed,(408,106),after=0)
 def test_actual_main_places_one_files_focus_before_first_content_measurement(self):
  import ast
  tree=ast.parse((ROOT/'apps/derp/native_host.py').read_text());main=next(n for n in tree.body if isinstance(n,ast.FunctionDef)and n.name=='main');calls=[n for n in ast.walk(main)if isinstance(n,ast.Call)and isinstance(n.func,ast.Attribute)and n.func.attr=='focus_library'];self.assertEqual(len(calls),1)
  waits=[n for n in ast.walk(main)if isinstance(n,ast.Call)and isinstance(n.func,ast.Name)and n.func.id=='wait'and n.args and isinstance(n.args[0],ast.Constant)and n.args[0].value=='library-before-text'];self.assertEqual(len(waits),1);self.assertLess(calls[0].lineno,waits[0].lineno)
  branches=[n for n in ast.walk(main)if isinstance(n,ast.If)and calls[0]in [c for stmt in n.orelse for c in ast.walk(stmt)]];self.assertEqual(len(branches),1);branch=branches[0];self.assertEqual(ast.unparse(branch.test),'file_geometry is None');self.assertEqual(ast.unparse(branch.body[0]),"tap('esc')");self.assertEqual(ast.unparse(branch.orelse[0]),"tap('esc', view=2)")
 def test_failed_precondition_reserves_step_and_never_retries_input(self):
  (ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='planned-focus-failed-')as temporary:
   events=[];context={'out':Path(temporary),'result':{},'wait':lambda *_:(_ for _ in ()).throw(TimeoutError('precondition')),'click':lambda *_:events.append('click')}
   with self.assertRaises(TimeoutError):gate.focus_library(context,0,self.baseline)
   with self.assertRaises(ValueError):gate.focus_library(context,0,self.baseline)
   self.assertEqual(events,[])
 def test_controller_clicks_once_and_waits_capture_start_after_native_completion(self):
  (ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='planned-focus-')as temporary:
   out=Path(temporary);result={};events=[];pre=data.serial(self.inactive)+ESC;after=len(pre);post=pre+PACKETS+data.proof('overlay',2,[(0,0,1024,40),data.TITLE,data.HANDLE],self.active[2]);observation={'capture':'pre.ppm','started_ns':150,'finished_ns':151,'width':1024,'height':768,'rgb_sha256':hashlib.sha256(self.inactive[2]).hexdigest()};stages={}
   def wait(name,predicate,*args):
    if name=='library-focus-precondition':
     self.assertTrue(predicate(self.inactive,pre));stages[name]={'capture':'pre.ppm','serial_end':len(pre)};return self.inactive
    self.assertEqual(name,'library-focus-complete');self.assertFalse(predicate(self.active,post));observation.update(capture='stale-active.ppm',rgb_sha256=hashlib.sha256(self.active[2]).hexdigest());self.assertFalse(predicate(self.active,post));observation.update(capture='post.ppm',started_ns=201,finished_ns=202,rgb_sha256=hashlib.sha256(self.active[2]).hexdigest());self.assertTrue(predicate(self.active,post));stages[name]={'capture':'post.ppm','serial_end':len(post)};return self.active
   context={'out':out,'result':result,'stages':stages,'geometry':self.g,'shell':shell,'receipt':receipt,'rows':ppm.row_centers,'observation':observation,'last_completed':{2:100},'display_ready':lambda *_:True,'anchor':lambda name:(events.append(('anchor',name))or after),'click':lambda *point:events.append(('click',point)),'wait':wait,'text':lambda:post}
   with patch.object(gate.time,'monotonic_ns',side_effect=[160,200]):gate.focus_library(context,0,self.baseline)
   self.assertEqual([e for e in events if e[0]=='click'],[('click',(408,106))]);self.assertEqual(result['library_focus']['phase'],'complete');self.assertEqual(result['library_focus']['completion_seen_ns'],200);self.assertEqual(json.loads((out/'library-focus.json').read_text()),result['library_focus'])
   q=load('planned_focus_qualifier',Path(__file__).with_name('native_files_qualify.py'));stages['library-before-text']={'capture':'before.ppm','serial_end':len(post)};frames={'pre.ppm':self.inactive,'post.ppm':self.active,'before.ppm':self.active};meta={'pre.ppm':{'capture':'pre.ppm','started_ns':150,'finished_ns':151,'width':1024,'height':768,'rgb_sha256':hashlib.sha256(self.inactive[2]).hexdigest()},'post.ppm':dict(observation),'before.ppm':{**observation,'capture':'before.ppm','started_ns':203,'finished_ns':204}};keys=[{'view':2,'code':'esc','down':False,'token':4,'serial_after':pre.index('Shell input adopted'),'completed_seen_ns':100}];actions={'connected-server-dismiss':0,'library-focus':after}
   def verify(record,metadata=meta,raw=post):q.verify_focus_record(record,stages,actions,metadata,keys,raw,frames.__getitem__,self.baseline,self.g,gate,receipt,shell,ppm)
   verify(result['library_focus'])
   bad=copy.deepcopy(meta);bad['post.ppm']['started_ns']=200
   with self.assertRaises(ValueError):verify(result['library_focus'],bad)
   bad=copy.deepcopy(result['library_focus']);bad['point']=[748,106]
   with self.assertRaises(ValueError):verify(bad)
   bad=copy.deepcopy(result['library_focus']);bad['receipt']['window_node']=99
   with self.assertRaises(ValueError):verify(bad)
   extra=post+PACKETS;stages['library-before-text']['serial_end']=len(extra)
   with self.assertRaises(ValueError):verify(result['library_focus'],raw=extra)
   with self.assertRaises(ValueError):gate.focus_library(context,0,self.baseline)
   self.assertEqual(len([e for e in events if e[0]=='click']),1)
if __name__=='__main__':unittest.main()
