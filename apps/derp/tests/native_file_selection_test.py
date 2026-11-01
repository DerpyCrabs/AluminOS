"""Modified selection must preserve native pointer modifiers and exact ownership."""
import importlib.util,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(n,p):
 s=importlib.util.spec_from_file_location(n,p);m=importlib.util.module_from_spec(s);s.loader.exec_module(m);return m
gate=load('modified_selection_gate',ROOT/'apps/derp/native_file_gate.py')
def pointer(kind,*,node=17,modifiers=2,point=(160,206),status='Ok(Completed)'):
 return f'input-dispatch command=ViewPointer {{ window: Some(WindowId(NodeId({node}))), kind: {kind}, x: {point[0]}, y: {point[1]}, button: 1, buttons: {1 if kind==0 else 0}, modifiers: {modifiers}, dx: 0, dy: 0 }} result={status}\n'
def control(view=3,token=49,node=17,down=True):
 return f'Shell input adopted view={view} token={token} key=17 label=0 down={int(down)}\ninput-dispatch command=ViewKey {{ window: Some(WindowId(NodeId({node}))), key: LeftControl, state: {"Pressed"if down else"Released"}, modifiers: {4 if down else 0} }} result=Ok(Completed)\nShell input completed view={view} token={token} status=0\n'
class ModifiedSelection(unittest.TestCase):
 def test_actual_host_click_keeps_basic_three_packets_and_park_moves_only(self):
  import ast
  tree=ast.parse((ROOT/'apps/derp/native_host.py').read_text());functions=[n for n in ast.walk(tree)if isinstance(n,ast.FunctionDef)and n.name in('click','point')];self.assertEqual(len(functions),2);sent=[];platform=load('packet_platform',ROOT/'apps/derp/native_platform.py');env={'sequence':0,'platform':platform,'run_deadline':None}
  def call(name,arguments):env['sequence']+=1;sent.append((name,arguments));return{}
  env['call']=call;exec(compile(ast.Module(body=functions,type_ignores=[]),'actual-host-pointer-functions','exec'),env);self.assertEqual(env['click'](208,330),[1,2,3]);self.assertEqual(len(sent),3);self.assertEqual([packet[1]['events'][0]['type']for packet in sent],['abs','btn','btn']);self.assertEqual([packet[1]['events'][0]['data']['down']for packet in sent[1:]],[True,False]);self.assertEqual(env['point'](408,142),4);self.assertEqual(len(sent),4);self.assertEqual([event['type']for event in sent[-1][1]['events']],['abs','abs'])
  driver=ast.parse((ROOT/'apps/derp/native_file_gate.py').read_text());run=next(n for n in ast.walk(driver)if isinstance(n,ast.FunctionDef)and n.name=='run');self.assertEqual(sum(isinstance(n,ast.Call)and isinstance(n.func,ast.Attribute)and n.func.attr=='select'for n in ast.walk(run)),3)
 def test_control_adoption_binds_actual_target_before_click(self):
  self.assertEqual(gate.selection_control(control(),3,49,True,after=0)['window_node'],17)
  for raw,view,token in[(control(),4,49),(control(),3,50),(control()+control(),3,49),(control().replace('modifiers: 4','modifiers: 0'),3,49),(control().replace('modifiers: 4','modifiers: 2'),3,49),(control().replace('status=0','status=2'),3,49)]:
   with self.assertRaises(ValueError):gate.selection_control(raw,view,token,True,after=0)
 def test_owned_modified_pointer_pair_only_and_no_focus_or_launch(self):
  raw=pointer(0)+pointer(1);r=gate.selection_pointer(raw,17,(160,206),after=0);self.assertEqual(r['window_node'],17);self.assertIsNone(gate.selection_pointer(pointer(0),17,(160,206),after=0))
  for bad in [pointer(0,modifiers=0)+pointer(1,modifiers=0),pointer(0,modifiers=4)+pointer(1,modifiers=4),pointer(0,node=30)+pointer(1,node=30),raw+pointer(1),pointer(1)+pointer(0),pointer(0,point=(160,168))+pointer(1),raw+'derp-native launch view=6 status=0 producer=1 app=4 reopen=false\n',raw+'input-dispatch command=ViewFocus { window: Some(WindowId(NodeId(17))), active: true } result=Ok(Completed)\n',control(down=False)+raw]:
   with self.subTest(bad=bad),self.assertRaises(ValueError):gate.selection_pointer(bad,17,(160,206),after=0)

class SelectedRaster(unittest.TestCase):
 def test_only_expected_unique_source_accent_row_and_owned_blank_park(self):
  fixtures=load('selection_frames',Path(__file__).with_name('native_file_focus_test.py'));g=fixtures.geometry.Geometry(fixtures.geometry.UI_MANIFEST);f=fixtures.frame(True);p=bytearray(f[2]);fixtures.data.paint(p,(48,124,720,35),(38,38,38));f=(1024,768,bytes(p));baseline=fixtures.geometry.background(f,fixtures.geometry.BODY);names=['a','b','c','d','e','f']
  self.assertEqual(g.selection_park_point(f,fixtures.data.serial(f),3,fixtures.shell,fixtures.receipt,baseline,names,fixtures.ppm.row_centers),(408,142))
  for selected,color,wanted in [([4],61,True),([],61,False),([3],61,False),([3,4],61,False),([4],38,False),([4],51,False)]:
   pixels=bytearray(f[2])
   for index in selected:fixtures.data.paint(pixels,(308,180+index*38-7,260,15),(color,color,color))
   current=(1024,768,bytes(pixels));self.assertEqual(g.selected(current,fixtures.data.serial(current),3,fixtures.shell,fixtures.receipt,baseline,names,4,fixtures.ppm.row_centers),wanted)
  pixels=bytearray(f[2]);fixtures.data.paint(pixels,(308,325,260,15),(61,61,61));selected=(1024,768,bytes(pixels));owned=fixtures.data.serial(selected)
  self.assertFalse(g.selected(selected,owned,4,fixtures.shell,fixtures.receipt,baseline,names,4,fixtures.ppm.row_centers))
  other=bytearray(f[2]);fixtures.data.paint(other,(100,124,200,60),(99,0,0));stale=owned+fixtures.data.proof('body',3,fixtures.geometry.BODY_REGIONS,bytes(other));self.assertFalse(g.selected(selected,stale,3,fixtures.shell,fixtures.receipt,baseline,names,4,fixtures.ppm.row_centers))
  pixels=bytearray(selected[2]);fixtures.data.paint(pixels,(48,124,720,472),(22,22,22));modal=(1024,768,bytes(pixels));self.assertFalse(g.selected(modal,fixtures.data.serial(modal),3,fixtures.shell,fixtures.receipt,baseline,names,4,fixtures.ppm.row_centers))
  pixels=bytearray(f[2]);fixtures.data.paint(pixels,(400,138,8,8),(233,233,233));bad=(1024,768,bytes(pixels))
  with self.assertRaises(ValueError):g.selection_park_point(bad,fixtures.data.serial(bad),3,fixtures.shell,fixtures.receipt,baseline,names,fixtures.ppm.row_centers)
 def test_park_requires_exact_same_target_zero_buttons_modifiers_and_single_move(self):
  raw='input-dispatch command=ViewPointer { window: Some(WindowId(NodeId(17))), kind: 2, x: 360, y: 18, button: 0, buttons: 0, modifiers: 0, dx: 0, dy: 0 } result=Ok(Completed)\n';self.assertEqual(gate.selection_park(raw,17,after=0)['point'],[408,142])
  for bad in [raw+raw,raw.replace('buttons: 0','buttons: 1'),raw.replace('modifiers: 0','modifiers: 4'),raw.replace('modifiers: 0','modifiers: 2'),raw.replace('x: 360','x: 361'),raw.replace('NodeId(17)','NodeId(30)'),pointer(1)+raw]:
   with self.assertRaises(ValueError):gate.selection_park(bad,17,after=0)

class ControllerOrder(unittest.TestCase):
 def run_controller(self,*,bad_pointer=False,omit_wait=False):
  import ast,hashlib,tempfile,time,types
  fixtures=load('selection_controller_frames',Path(__file__).with_name('native_file_focus_test.py'));g=fixtures.geometry.Geometry(fixtures.geometry.UI_MANIFEST);f=fixtures.frame(True);p=bytearray(f[2]);fixtures.data.paint(p,(48,124,720,35),(38,38,38));f=(1024,768,bytes(p));state={'frame':f,'serial':fixtures.data.serial(f),'held':False,'delivered':False,'events':[]};stages={};observation={};completed={};result={};metadata={};frames={};actions={};physical=[];qmp={};baseline=fixtures.geometry.background(f,fixtures.geometry.BODY);temporary=tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='selection-controller-');self.addCleanup(temporary.cleanup)
  def observe(name):
   now=time.monotonic_ns();frame=state['frame'];observation.update(capture=name+'.ppm',started_ns=now,finished_ns=now+1,width=1024,height=768,rgb_sha256=hashlib.sha256(frame[2]).hexdigest());metadata[name+'.ppm']=dict(observation);frames[name+'.ppm']=frame;return frame
  def changed(color):
   pixels=bytearray(f[2]);fixtures.data.paint(pixels,(308,325,260,15),(color,color,color));state['frame']=(1024,768,bytes(pixels));state['serial']+=fixtures.data.proof('body',3,fixtures.geometry.BODY_REGIONS,bytes(pixels))
  def wait(name,predicate,*args):
   current=observe(name);accepted=predicate(current,state['serial'])
   if not accepted:raise TimeoutError(name)
   stages[name]={'capture':name+'.ppm','serial_end':len(state['serial']),'capture_started_ns':observation['started_ns']}
   if name.endswith('-select-pointer-complete'):state['delivered']=True
   return current
  def press(code,down,view):
   self.assertEqual((code,view),('ctrl',3))
   if not down:self.assertTrue(state['delivered'],'mutant released Ctrl without waiting for pointer')
   sent=time.monotonic_ns();after=len(state['serial']);state['held']=down;state['events'].append(('ctrl',down));state['serial']+=control(token=49 if down else 50,down=down);completed[view]=time.monotonic_ns();physical.append({'view':view,'code':'ctrl','down':down,'token':49 if down else 50,'serial_after':after,'sent_ns':sent,'completed_seen_ns':completed[view]});i=19 if down else 23;qmp[i]={'execute':'input-send-event','arguments':{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'ctrl'}}}]},'id':i}
  def click(x,y):
   self.assertTrue(state['held']);state['events'].append('click');state['serial']+=pointer(0,modifiers=0 if bad_pointer else 2,point=(x-48,y-124))+pointer(1,modifiers=0 if bad_pointer else 2,point=(x-48,y-124));changed(38);platform=load('controller_platform',ROOT/'apps/derp/native_platform.py');px,py=platform.pointer(x,y,1024,768);packets=[{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]},*[{'events':[{'type':'btn','data':{'button':'left','down':down}}]}for down in(True,False)]]
   for i,packet in zip([20,21,22],packets):qmp[i]={'execute':'input-send-event','arguments':packet,'id':i}
   return[20,21,22]
  def point(x,y):
   self.assertEqual((x,y),(408,142));self.assertFalse(state['held']);state['events'].append('park');state['serial']+='input-dispatch command=ViewPointer { window: Some(WindowId(NodeId(17))), kind: 2, x: 360, y: 18, button: 0, buttons: 0, modifiers: 0, dx: 0, dy: 0 } result=Ok(Completed)\n';changed(61);platform=load('park_platform',ROOT/'apps/derp/native_platform.py');px,py=platform.pointer(x,y,1024,768);qmp[24]={'execute':'input-send-event','arguments':{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]},'id':24};return 24
  def anchor(name):actions[name]=len(state['serial']);return actions[name]
  context={'out':Path(temporary.name),'result':result,'stages':stages,'text':lambda:state['serial'],'observation':observation,'last_completed':completed,'geometry':g,'receipt':fixtures.receipt,'shell':fixtures.shell,'rows':fixtures.ppm.row_centers,'loaded':lambda *_:True,'native':load('selection_native',ROOT/'apps/derp/native_oracle.py'),'press':press,'click':click,'point':point,'anchor':anchor,'wait':wait};driver=gate.Driver(context);driver.backgrounds[3]=baseline
  if omit_wait:
   tree=ast.parse((ROOT/'apps/derp/native_file_gate.py').read_text());method=next(n for n in ast.walk(tree)if isinstance(n,ast.FunctionDef)and n.name=='select');method.body=[node for node in method.body if not(isinstance(node,ast.Expr)and isinstance(node.value,ast.Call)and ast.unparse(node.value.func)=="c['wait']"and node.value.args and ast.unparse(node.value.args[0])=='pointer_stage')];env=dict(gate.__dict__);exec(compile(ast.Module(body=[method],type_ignores=[]),'omitted-pointer-wait-mutant','exec'),env);driver.select=types.MethodType(env['select'],driver)
  if bad_pointer:
   with self.assertRaises(ValueError):driver.select(3,driver.names(''),'arm-notes.txt')
   with self.assertRaises(ValueError):driver.select(3,driver.names(''),'arm-notes.txt')
   self.assertEqual(state['events'],[('ctrl',True),'click']);self.assertTrue(state['held']);return
  if omit_wait:
   with self.assertRaisesRegex(AssertionError,'mutant released'):driver.select(3,driver.names(''),'arm-notes.txt')
   self.assertEqual(state['events'],[('ctrl',True),'click']);return
  driver.select(3,driver.names(''),'arm-notes.txt');self.assertEqual(state['events'],[('ctrl',True),'click',('ctrl',False),'park']);self.assertEqual(result['native_selections'][0]['phase'],'complete')
  qualifier=load('selection_qualifier',Path(__file__).with_name('native_files_qualify.py'));record=result['native_selections'][0];physical.append({'view':3,'token':51,'serial_after':len(state['serial']),'sent_ns':time.monotonic_ns(),'completed_seen_ns':time.monotonic_ns()});platform=load('qualifier_platform',ROOT/'apps/derp/native_platform.py')
  def verify(r=record,meta=metadata,packets=qmp):qualifier.verify_selection(r,(3,'','arm-notes.txt',driver.names('')),stages,actions,meta,physical,state['serial'],frames.__getitem__,{3:baseline},g,gate,fixtures.receipt,fixtures.shell,fixtures.ppm,packets,platform)
  verify()
  # The public wrapper fixes all three paths/views/order; per-record raster,
  # native packet and clock replay above remains the real implementation.
  from unittest.mock import patch
  intents=[];wrapper_records=[{'row_stage':'r'+str(i),'selected_stage':'s'+str(i)}for i in range(3)];wrapper_stages={**{'r'+str(i):{'serial_end':i*10+1}for i in range(3)},**{'s'+str(i):{'serial_end':i*10+2}for i in range(3)}}
  with patch.object(qualifier,'verify_selection',side_effect=lambda record,intent,*_:intents.append(intent)):
   qualifier.verify_selections(wrapper_records,[3,8,11,13,15,17],wrapper_stages,{}, {},[], '',None,{},None,None,None,None,None,{},None)
   self.assertEqual([(v,d,n)for v,d,n,names in intents],[(3,'','arm-notes.txt'),(8,'','Source'),(8,'CopyTarget','Source')])
   with self.assertRaises(ValueError):qualifier.verify_selections(wrapper_records[:2],[3,8],wrapper_stages,{}, {},[], '',None,{},None,None,None,None,None,{},None)
  import copy
  for key,value in [('park_point',[409,142]),('point',[208,294]),('index',3),('pointer_seen_ns',physical[1]['sent_ns']+1),('park_after',record['pointer_after']),('up_after',record['pointer_after']),('park_seen_ns',metadata[stages[record['selected_stage']]['capture']]['started_ns'])]:
   bad=copy.deepcopy(record);bad[key]=value
   with self.subTest(key=key),self.assertRaises(ValueError):verify(bad)
  bad=copy.deepcopy(qmp);bad[24]['arguments']['events'].append({'type':'btn','data':{'button':'left','down':True}})
  with self.assertRaises(ValueError):verify(packets=bad)
 def test_actual_controller_waits_before_release_and_observes_after_park(self):self.run_controller()
 def test_bad_pointer_stops_with_ctrl_held_without_rescue_input(self):self.run_controller(bad_pointer=True)
 def test_omitting_native_wait_mutant_is_rejected_before_ctrl_release(self):self.run_controller(omit_wait=True)

if __name__=='__main__':unittest.main()
