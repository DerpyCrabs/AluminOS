"""Launch keydown and release ownership: no dual-target/focus fallback."""
import copy,importlib.util,tempfile,time,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
gate=load('launch_gate',ROOT/'apps/derp/native_file_gate.py');receipt=load('launch_receipt',ROOT/'apps/derp/native_host_oracle.py');native=load('launch_native',ROOT/'apps/derp/native_oracle.py')
def key(view,node,code,down,token,mask):
 number,label,name=gate._LAUNCH_KEY[code]
 return f'Shell input adopted view={view} token={token} key={number} label={label} down={int(down)}\ninput-dispatch command=ViewKey {{ window: Some(WindowId(NodeId({node}))), key: {name}, state: {"Pressed"if down else"Released"}, modifiers: {mask} }} result=Ok(Completed)\nShell input completed view={view} token={token} status=0\n'
def launch(view,app,reopen):return f'derp-native launch view={view} status=0 producer=1 app={app} reopen={str(reopen).lower()}\n'
def focus(node,active):return f'input-dispatch command=ViewFocus {{ window: Some(WindowId(NodeId({node}))), active: {str(active).lower()} }} result=Ok(Completed)\n'
def retired(view):return f'Shell retirement cancel view={view}\nShell retirement collected view={view}\nShell retirement barrier view={view}\nderp-native closed view={view} result=Ok(())\n'
def read(path,view,gen=2,cpp=110,key_id=108):return f'derp-local admission cpp={cpp} generation={gen} method=GET path={path} key=Key {{ generation: ConnectionGeneration({gen}), id: {key_id} }}\nderp-local dispatch cpp={cpp} generation={gen} key={key_id} headers=200\nderp-local dispatch cpp={cpp} generation={gen} key={key_id} finish=0\nderp-native ready view={view}\n'
PATH='/api/files/text?path=renamed.txt'
def prefix():return launch(3,2,False)+launch(5,3,True)+retired(5)
def trigger(prefix,code='t',mask=5):
 after=len(prefix);edge={'view':3,'token':50,'code':code,'down':True,'serial_after':after};serial=prefix+key(3,17,code,True,50,mask);return serial,edge,gate.launch_key(serial,edge,mask,node=17)
def admitted(view=6,app=3,reopen=True,path=PATH,gen=2):return launch(view,app,reopen)+focus(17,False)+focus(30,True)+read(path,view,gen)
class LaunchReceipts(unittest.TestCase):
 def test_exact_current_node_key_binding_and_domain(self):
  for code,down,mask in [('ctrl',True,4),('shift',True,5),('t',True,5),('n',True,4),('t',False,5),('n',False,4),('shift',False,4),('ctrl',False,0)]:
   edge={'view':6,'token':51,'code':code,'down':down,'serial_after':0};s=key(6,30,code,down,51,mask);self.assertEqual(gate.launch_key(s,edge,mask,node=30)['window_node'],30)
   for changed in [s.replace('NodeId(30)','NodeId(17)'),s+s,s.replace('status=0','status=8'),s.replace(f'modifiers: {mask}',f'modifiers: {mask+1}'),s.replace('view=6','view=3')]:
    with self.subTest(code=code,down=down),self.assertRaises(ValueError):gate.launch_key(changed,edge,mask,node=30)
 def test_one_expected_reopen_admission_retirement_focus_and_cold_read(self):
  s,e,t=trigger(prefix());after=e['serial_after'];tail=admitted();value=gate.launch_handoff(s+tail,after,t,17,PATH,5,receipt,native);self.assertEqual((value['view'],value['app'],value['new_node']),(6,3,30));self.assertIsNone(gate.launch_handoff(s,after,t,17,PATH,5,receipt,native));self.assertIsNone(gate.launch_handoff(s+launch(6,3,True),after,t,17,PATH,5,receipt,native))
  for changed in [tail+launch(7,4,False),tail.replace('app=3','app=4'),tail.replace('reopen=true','reopen=false'),tail.replace('NodeId(30)','NodeId(17)'),tail.replace('active: true','active: false'),tail.replace('Ok(Completed)','Ok(Rejected(2))'),tail+focus(31,True),tail.replace('generation=2','generation=3').replace('Generation(2)','Generation(3)'),tail+key(3,17,'t',False,51,5),tail+read(PATH,6),tail.replace('status=0 producer=1','status=8 producer=0')]:
   with self.subTest(tail=changed),self.assertRaises(ValueError):gate.launch_handoff(s+changed,after,t,17,PATH,5,receipt,native)
  self.assertIsNone(gate.launch_handoff(s+tail.replace('path=renamed.txt','path=old.txt'),after,t,17,PATH,5,receipt,native))
  with self.assertRaises(ValueError):gate.launch_handoff((s+tail).replace('retirement barrier view=5','retirement barrier view=4'),after,t,17,PATH,5,receipt,native)
 def test_idempotent_reads_bind_first_successful_completion_stably(self):
  s,e,t=trigger(prefix(),'n',4);path='/api/files?virtual_browser=true&dir=&offset=0';base=s+launch(6,4,False)+focus(17,False)+focus(30,True);after=e['serial_after']
  call=lambda raw:gate.launch_handoff(raw,after,t,17,path,None,receipt,native)
  first=read(path,6);second=read(path,6,cpp=111,key_id=109)
  value=call(base+first);self.assertEqual(call(base+first+second),value)
  self.assertIsNone(call(base));self.assertIsNone(call(base+first.replace('headers=200','headers=503')))
  self.assertIsNone(call(base+first.replace('finish=0','finish=8')))
  self.assertIsNone(call(base+first.replace(path,path+'wrong')))
  failed=first.replace('headers=200','headers=503')
  self.assertEqual(call(base+failed+second)['read']['cpp'],111)
  # Earlier admission finishes later: the first completed successful response
  # stays bound when that earlier request subsequently completes.
  admitted,rest=first.split('derp-local dispatch',1)
  early=base+admitted+second;bound=call(early)
  self.assertEqual(bound['read']['cpp'],111);self.assertEqual(call(early+'derp-local dispatch'+rest),bound)
  for bad in [first+read(path,6,gen=3,cpp=111,key_id=109),first+first,first+launch(7,5,False),first+focus(31,True)]:
   with self.subTest(bad=bad),self.assertRaises(ValueError):call(base+bad)
 def test_new_root_requires_new_app_and_fresh_view(self):
  s,e,t=trigger(prefix(),'n',4);path='/api/files?virtual_browser=true&dir=&offset=0';tail=admitted(6,4,False,path);self.assertEqual(gate.launch_handoff(s+tail,e['serial_after'],t,17,path,None,receipt,native)['app'],4)
  for changed in [tail.replace('app=4','app=2'),tail.replace('view=6','view=5'),tail.replace('reopen=false','reopen=true')]:
   with self.assertRaises(ValueError):gate.launch_handoff(s+changed,e['serial_after'],t,17,path,None,receipt,native)
 def test_closed_history_and_old_live_owner_precede_any_input(self):
  gate.launch_precondition(prefix(),3,5,receipt)
  for changed in [prefix().replace('retirement barrier view=5','retirement barrier view=4'),prefix()+retired(3),prefix()+launch(3,2,False),launch(3,2,False)]:
   with self.assertRaises(ValueError):gate.launch_precondition(changed,3,5,receipt)
 def test_trigger_order_and_unrelated_or_duplicate_admission_fail(self):
  s,e,t=trigger(prefix());after=e['serial_after']
  for changed in [s[:after]+admitted()+s[after:],s+'derp-native launch rejected status=8\n',s+admitted()+admitted()]:
   with self.assertRaises(ValueError):gate.launch_handoff(changed,after,t,17,PATH,5,receipt,native)

class LaunchController(unittest.TestCase):
 def run_case(self,reopen=True,fail=False,wrong_release=False):
  import hashlib
  fixtures=load('launch_controller_frames',Path(__file__).with_name('native_file_focus_test.py'))
  state={'serial':prefix(),'token':50,'events':[]};result={};observation={};stages={};frame=fixtures.frame(True);last={};(ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='launch-controller-')as temporary:
   def press(code,down,view):
    state['events'].append((code,down,view));before=len(state['serial']);token=state['token'];state['token']+=1;mask=({'ctrl':4,'shift':5,'t':5,'n':4}if down else{'ctrl':0,'shift':4,'t':5,'n':4})[code];node=17 if down or wrong_release else 30;sent=time.monotonic_ns();state['serial']+=key(view,node,code,down,token,mask);last[view]=time.monotonic_ns();return {'view':view,'token':token,'code':code,'down':down,'serial_after':before,'sent_ns':sent,'completed_seen_ns':last[view],'qmp_id':token}
   def wait(name,predicate,*args):
    if fail:
     self.assertFalse(predicate(frame,state['serial']));raise TimeoutError('missing handoff')
    path=PATH if reopen else'/api/files?virtual_browser=true&dir=&offset=0';state['serial']+=admitted(6,3 if reopen else 4,reopen,path)+fixtures.data.proof('body',6,fixtures.geometry.BODY_REGIONS,frame[2])
    self.assertFalse(predicate(frame,state['serial']),'first observation is not post-observation capture');observation.update(capture=name+'.ppm',started_ns=time.monotonic_ns(),finished_ns=time.monotonic_ns(),width=frame[0],height=frame[1],rgb_sha256=hashlib.sha256(frame[2]).hexdigest());self.assertTrue(predicate(frame,state['serial']));stages[name]={'capture':name+'.ppm','serial_end':len(state['serial'])}
    return frame
   c={'out':Path(temporary),'result':result,'text':lambda:state['serial'],'press':press,'wait':wait,'observation':observation,'stages':stages,'last_completed':last,'receipt':receipt,'native':native,'shell':fixtures.shell};driver=gate.Driver(c);driver.loaded=lambda *_:True;driver.visible_rows=lambda *_:True
   action='planned-reopen'if reopen else'planned-new-root';after=len(state['serial'])
   if fail or wrong_release:
    with self.assertRaises((TimeoutError,ValueError)):driver.launch_chord(action,after,PATH if reopen else'/api/files?virtual_browser=true&dir=&offset=0',closed=5 if reopen else None)
    before=list(state['events'])
    with self.assertRaises(ValueError):driver.launch_chord(action,after,PATH,closed=5)
    self.assertEqual(state['events'],before,'no late/retry/rescue input')
   else:
    view,_=driver.launch_chord(action,after,PATH if reopen else'/api/files?virtual_browser=true&dir=&offset=0',closed=5 if reopen else None);self.assertEqual(view,6);record=result['native_launch_handoffs'][0];self.assertEqual(record['phase'],'complete');self.assertEqual([edge['physical']['view']for edge in record['downs']],[3]*(3 if reopen else 2));self.assertEqual([edge['physical']['view']for edge in record['releases']],[6]*(3 if reopen else 2))
   return state['events']
 def test_trigger_t_and_n_release_to_observed_new_owner(self):
  self.run_case(True);self.run_case(False)
 def test_missing_handoff_stops_held_without_rescue_or_retry(self):
  self.assertTrue(all(down for _,down,_ in self.run_case(fail=True)))
 def test_old_node_release_is_rejected_no_later_edges(self):
  events=self.run_case(wrong_release=True);self.assertEqual(events[-1],('t',False,6));self.assertEqual(len(events),4)
class LaunchOffline(unittest.TestCase):
 def fixture(self):
  import hashlib,types,json
  fixtures=load('launch_frames',Path(__file__).with_name('native_file_focus_test.py'));frame=fixtures.frame(True);state={'serial':prefix(),'token':100,'node':17,'new_node':30,'view':3,'qmp_id':0};stages={};metadata={};keys=[];qmp={};result={};actions={};observation={};last={};(ROOT/'target').mkdir(exist_ok=True)
  with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='launch-offline-')as temporary:
   def press(code,down,view):
    before=len(state['serial']);sent=time.monotonic_ns();token=state['token'];state['token']+=1;state['qmp_id']+=1;mask=({'ctrl':4,'shift':5,'t':5,'n':4}if down else{'ctrl':0,'shift':4,'t':5,'n':4})[code];node=state['node']if down else state['new_node'];state['serial']+=key(view,node,code,down,token,mask);last[view]=time.monotonic_ns();edge={'view':view,'token':token,'code':code,'down':down,'serial_after':before,'sent_ns':sent,'completed_seen_ns':last[view],'qmp_id':state['qmp_id']};keys.append(edge);qmp[state['qmp_id']]={'execute':'input-send-event','arguments':{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':code}}}]},'id':state['qmp_id']};return edge
   def capture(name):
    observation.update(capture=name,started_ns=time.monotonic_ns(),finished_ns=time.monotonic_ns(),width=frame[0],height=frame[1],rgb_sha256=hashlib.sha256(frame[2]).hexdigest());metadata[name]=dict(observation)
   def wait(name,predicate,*args):
    view,app,closed,path=state['intent'];state['serial']+=launch(view,app,closed is not None)+focus(state['node'],False)+focus(state['new_node'],True)+read(path,view)+read(path,view,cpp=111,key_id=109)+fixtures.data.proof('body',view,fixtures.geometry.BODY_REGIONS,frame[2]);capture(name+'-first.ppm');self.assertFalse(predicate(frame,state['serial']));capture(name+'-fresh.ppm');self.assertTrue(predicate(frame,state['serial']));stages[name]={'capture':observation['capture'],'serial_end':len(state['serial'])};return frame
   c={'out':Path(temporary),'result':result,'text':lambda:state['serial'],'press':press,'wait':wait,'observation':observation,'stages':stages,'last_completed':last,'receipt':receipt,'native':native,'shell':fixtures.shell};driver=gate.Driver(c);driver.loaded=lambda *_:True;driver.visible_rows=lambda *_:True
   root='/api/files?virtual_browser=true&dir=&offset=0';moved='/api/files/text?path=MoveTarget%2FSource%2Fpayload.txt';intents=[(3,5,6,3,PATH),(3,6,7,3,PATH),(3,None,9,5,root),(9,None,11,7,root),(11,10,12,6,moved),(11,None,13,8,root),(13,None,15,10,root),(15,None,16,11,root)]
   for index,(old,closed,new,app,path)in enumerate(intents):
    if index==1:state['serial']+=retired(6)
    if index==2:state['serial']+=retired(7)+launch(8,4,False)+retired(8)
    if index==3:state['serial']+=launch(10,6,False)+retired(10)
    if index==5:state['serial']+=retired(12)
    if index==6:state['serial']+=launch(14,9,False)+retired(14)
    state.update(node=17 if old==3 else 30+index-1,new_node=30+index,intent=(new,app,closed,path));driver.foreground=old;action=driver.stage('reopen'if closed else'new-root');after=len(state['serial']);actions[action]=after;driver.launch_chord(action,after,path,closed=closed)
   return {'records':copy.deepcopy(result['native_launch_handoffs']),'roots':[3,9,11,13,15,16],'review_views':[3,3,3,3,6,6,7,8,10,12,14,15,17],'stages':stages,'actions':actions,'metadata':metadata,'keys':keys,'serial':state['serial'],'frame':lambda _:frame,'chrome':types.SimpleNamespace(body=lambda *_:fixtures.geometry.BODY),'gate':gate,'receipt':receipt,'native':native,'shell':fixtures.shell,'qmp':qmp}
 def test_full_eight_actual_controller_records_are_replayed_and_mutations_reject(self):
  qualifier=load('launch_qualifier',Path(__file__).with_name('native_files_qualify.py'));data=self.fixture();qualifier.verify_launch_handoffs(**data)
  mutants=[]
  for field,value in [('old_view',4),('closed',4),('path','/api/files/text?path=old.txt'),('phase','releases'),('seen_ns',1),('serial_end',1),('completed_ns',1)]:
   changed=copy.deepcopy(data['records']);changed[0][field]=value;mutants.append(changed)
  for change in ['old_release','wrong_node','missing','extra','wrong_token','reordered','capture','wrong_app','wrong_generation','early_release']:
   r=copy.deepcopy(data['records']);first=r[0]
   if change=='old_release':first['releases'][0]['physical']['view']=3
   elif change=='wrong_node':first['releases'][0]['binding']['window_node']=17
   elif change=='missing':first['releases'].pop()
   elif change=='extra':first['releases'].append(copy.deepcopy(first['releases'][0]))
   elif change=='wrong_token':first['downs'][0]['physical']['token']+=1
   elif change=='reordered':r[0],r[1]=r[1],r[0]
   elif change=='capture':first['capture']=r[1]['capture']
   elif change=='wrong_app':first['handoff']['app']+=1
   elif change=='wrong_generation':first['handoff']['generation']=3
   elif change=='early_release':first['releases'][0]['physical']['sent_ns']=first['seen_ns']
   mutants.append(r)
  mutants.extend([data['records'][:-1],data['records']+data['records'][:1]])
  for index,records in enumerate(mutants):
   with self.subTest(index=index),self.assertRaises((ValueError,KeyError)):qualifier.verify_launch_handoffs(**{**data,'records':records})
  for bad_qmp in [{k:v for k,v in data['qmp'].items()if k!=1},{**data['qmp'],1:{'execute':'input-send-event','arguments':{},'id':1}}]:
   with self.assertRaises(ValueError):qualifier.verify_launch_handoffs(**{**data,'qmp':bad_qmp})
  # Corrupt both copies of the physical metadata: rejection must come from
  # the native/capture ordering, not merely record-vs-ledger inequality.
  records=copy.deepcopy(data['records']);keys=copy.deepcopy(data['keys']);edge=records[0]['releases'][0]['physical'];old=dict(edge);edge['sent_ns']=records[0]['seen_ns'];keys[keys.index(old)]=dict(edge)
  with self.assertRaisesRegex(ValueError,'release preceded'):qualifier.verify_launch_handoffs(**{**data,'records':records,'keys':keys})
  metadata=copy.deepcopy(data['metadata']);capture=data['records'][0]['capture'];metadata[capture]['started_ns']=data['records'][0]['seen_ns']
  with self.assertRaisesRegex(ValueError,'capture START'):qualifier.verify_launch_handoffs(**{**data,'metadata':metadata})
  # Omit-wait mutant: a controller which releases before native admission has
  # released input inside the held handoff slice, even if tokens are correct.
  first=data['records'][0];trigger=first['downs'][-1]['binding'];raw=data['serial'];where=trigger['complete_end'];bad=raw[:where]+key(3,17,'t',False,999,5)+raw[where:];shift=len(bad)-len(raw)
  with self.assertRaises(ValueError):gate.launch_handoff(bad[:first['serial_end']+shift],first['after'],trigger,first['old_node'],first['path'],first['closed'],receipt,native)
 def test_driver_root_and_reopen_cannot_regress_to_generic_old_view_chord(self):
  import ast
  tree=ast.parse((ROOT/'apps/derp/native_file_gate.py').read_text());driver=next(n for n in tree.body if isinstance(n,ast.ClassDef)and n.name=='Driver')
  for name in ['root_view','reopen']:
   method=next(n for n in driver.body if isinstance(n,ast.FunctionDef)and n.name==name);calls=[n for n in ast.walk(method)if isinstance(n,ast.Call)];self.assertEqual(sum(isinstance(n.func,ast.Attribute)and n.func.attr=='launch_chord'for n in calls),1);self.assertFalse(any(isinstance(n.func,ast.Subscript)and isinstance(n.func.slice,ast.Constant)and n.func.slice.value=='chord'for n in calls))

def retained_cold_reads(capsule):
 import json
 capsule=Path(capsule);serial=(capsule/'serial.log').read_text();result=json.loads((capsule/'targeted-host-result.json').read_text());record=result['native_launch_handoffs'][-1];trigger=record['downs'][-1]['binding']
 # Stop at the actual second successful completion, before cleanup/diagnostics.
 requests=receipt.requests(serial,'GET',record['path']);fresh=[r for r in requests if r['offset']>record['after']]
 assert [(r['cpp'],r['generation'],r['key'])for r in fresh]==[(165,2,163),(169,2,167)]
 end=gate._mutation_finish(serial,fresh[-1]);raw=serial[:end]
 call=lambda text:gate.launch_handoff(text,record['after'],trigger,record['old_node'],record['path'],record['closed'],receipt,native)
 bound=call(raw);assert (bound['view'],bound['app'],bound['read']['cpp'])==(7,5,165)
 assert call(raw[:gate._mutation_finish(raw,fresh[0])])==bound
 for bad in [raw.replace(record['path'],record['path']+'wrong'),raw.replace('headers=200','headers=503'),raw[:fresh[0]['offset']]]:assert call(bad)is None
 for bad in [raw.replace('generation=2 method=GET path='+record['path'],'generation=3 method=GET path='+record['path']),raw+'\n'+launch(8,6,False),raw+'\n'+focus(99,True)]:
  try:call(bad)
  except ValueError:pass
  else:raise AssertionError('retained ownership mutant accepted')
 print('retained two-GET launch replay PASS; missing/failed/path/generation/launch/focus negatives PASS')

if __name__=='__main__':
 import sys
 if '--retained' in sys.argv:
  index=sys.argv.index('--retained');retained_cold_reads(sys.argv[index+1]);del sys.argv[index:index+2]
 unittest.main()
