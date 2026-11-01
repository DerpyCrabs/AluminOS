#!/usr/bin/env python3
"""Offline native-files evidence verifier. Never starts a VM or app backend.

A passed basic guest cannot qualify this workflow. The verifier reads the exact
executed helpers and source/data pins, not a fabricated host filesystem result.
"""
import argparse,hashlib,importlib.util,json,re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
FRONTEND='608fe7525890b86d6d0ccc419c680555a1751bfdb016c5c283f70833c5037214'
LIBRARY='76013bdbca68650bf92ad4e4faf511779f21c29feaa6c1a6b77173453d44ef63'
REVIEWS=[
 {'rows':['CopyTarget','MoveTarget','Source','arm-colors.png','arm-notes.txt','arm-tone.wav'],'normal_listing':True},
 {'dialog':'Rename','input_name':'arm-notes.txt'},
 {'dialog':'Rename','input_name':'renamed.txt'},
 {'role':'post-rename-normal','directory':'','rows':['CopyTarget','MoveTarget','Source','arm-colors.png','arm-tone.wav','renamed.txt'],'present':'renamed.txt','absent':'arm-notes.txt','normal_listing':True},
 {'path':'renamed.txt','readable_text':'native saved 71'},
 {'path':'renamed.txt','readable_text':'native rename 74','editor_caret_visible':False},
 {'path':'renamed.txt','readable_text':'native rename 74'},
 {'path':'Source/payload.txt','readable_text':'Native file job 73'},
 {'path':'CopyTarget/Source/payload.txt','readable_text':'Native file job 73'},
 {'path':'MoveTarget/Source/payload.txt','readable_text':'Native file job 73'},
 {'path':'Source/payload.txt','readable_text':'Native file job 73'},
 {'directory':'CopyTarget','rows':['keep.txt']},
 {'path':'arm-colors.png','quadrants':True},
]
def require(value,message):
    if not value:raise ValueError(message)
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def closed(pairs):
    result={}
    for key,value in pairs:
        require(key not in result,'duplicate evidence field');result[key]=value
    return result
def child(root,name):
    relative=Path(name);require(not relative.is_absolute()and '..'not in relative.parts,'escaping evidence path');path=root/relative
    require(path.resolve()==path and path.is_file()and not path.is_symlink(),'regular canonical evidence required');return path
def document(root,name):return json.loads(child(root,name).read_text(),object_pairs_hook=closed)
def load(name,path):
    spec=importlib.util.spec_from_file_location(name,path);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
def selection_review_contract(capsule,checkpoint,stage,metadata,serial,actions,receipt,shell,frame):
    identity={'sha256':checkpoint['sha256']}
    identity.update(capture=checkpoint['capture'],inspection_sequence=checkpoint['inspection_sequence'])
    require(type(checkpoint['inspection_sequence'])is int and checkpoint['inspection_sequence']>=0,'selection sequence differs')
    require(type(checkpoint['serial_end'])is int and type(stage['serial_end'])is int and type(stage['capture_started_ns'])is int,'selection stage integer identity differs')
    window=document(capsule,'selection-committed-review-window.json');require(set(window)=={'started_ns','deadline_ns','accepted_ns'}and all(type(v)is int for v in window.values())and 0<window['started_ns']<window['accepted_ns']<=window['deadline_ns']<=window['started_ns']+60_000_000_000,'selection review deadline differs');previous=window['started_ns']
    for sequence in range(checkpoint['inspection_sequence']+1):
        retained=document(capsule,f'selection-committed-checkpoint-{sequence:02}.json');name=f'selection-committed-inspection-{sequence:02}.ppm'
        require(retained['capture']==name and type(retained['inspection_sequence'])is int and retained['inspection_sequence']==sequence and type(retained['serial_end'])is int and 0<=retained['serial_end']<=len(serial)and sha(child(capsule,name))==retained['sha256'],'retained selection capture identity differs')
        require(receipt.popup_ready(frame(name),serial[:retained['serial_end']],'server',actions['server-open'],shell,overlay_after=actions['select-in-os']),'selection review current popup differs')
        require(type(metadata[name]['started_ns'])is int and type(metadata[name]['finished_ns'])is int and previous<=metadata[name]['started_ns']<=metadata[name]['finished_ns']<=window['accepted_ns'],'selection inspection capture timing differs');previous=metadata[name]['finished_ns']
        if sequence<checkpoint['inspection_sequence']:
            refresh=document(capsule,f'selection-committed-refresh-{sequence:02}.json');require(type(refresh.get('inspection_sequence'))is int and refresh=={key:retained[key]for key in ('capture','inspection_sequence','sha256')},'selection refresh identity differs')
        else:require(retained==checkpoint and stage['capture']==name and stage['serial_end']==retained['serial_end']and stage['capture_started_ns']==metadata[name]['started_ns'],'accepted selection stage differs')
    reviewed=document(capsule,'selection-committed-reviewed.json');require(type(reviewed.get('inspection_sequence'))is int and reviewed.get('switching')is False and reviewed=={**identity,'selected':'In AluminOS','switching':False},'native selector review differs')
    return identity

def selected_identity(prepared,admission,host,data,descriptor_sha):
    identity=admission.GUEST_IDENTITIES.get(prepared.get('kernel_sha256'))
    require(identity is not None,'unreviewed compiled kernel')
    source,candidate_id=identity;selector=candidate_id+'@'+admission.CANDIDATES[candidate_id]
    require(prepared.get('source_manifest_sha256')==source and prepared.get('candidate_selector')==selector and prepared.get('candidate_sha256')==descriptor_sha==admission.CANDIDATES[candidate_id],'compiled source/candidate identity differs')
    require(host['guest']=={'kernel_sha256':prepared['kernel_sha256'],'source_manifest_sha256':source,'candidate_selector':selector,'frontend_manifest_sha256':FRONTEND,'library_manifest_sha256':LIBRARY}and data.get('candidate')==selector,'sealed HOST/data candidate differs')
    return selector
def file_contract(prepared,result,serial,selected):
    require(prepared.get('workflow')==result.get('workflow')=='files','files workflow required; Basic does not qualify')
    require(prepared.get('candidate_selector')==selected and prepared.get('candidate_sha256')==selected.split('@')[1],'authenticated selected candidate required')
    require(prepared.get('frontend_manifest_sha256')==FRONTEND and prepared.get('library_manifest_sha256')==LIBRARY and prepared.get('library_files')==6 and prepared.get('max_run_seconds')==240,'sealed fresh frontend/six-file Library/deadline differs')
    operations=result.get('native_file_operations',{});require(operations.get('complete')is True and operations.get('all_roots_retired')is True,'completed native operations/retirement required')
    roots=operations.get('roots',[]);require(len(roots)==6 and all(type(v)is int and 0<v<2**64 for v in roots)and roots[0]==3 and roots==sorted(set(roots)),'six distinct monotonic native roots required')
    launches=re.findall(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=false(?=\s|$)',serial)
    for view in roots:require(sum(int(row[0])==view for row in launches)==1,'missing/ambiguous actual root launch')
    require(len({app for view,app in launches if int(view)in roots})==6,'new roots require distinct actual app identities')
    return roots
def observed(metadata,frame,completed):
    width,height,pixels=frame;start=metadata.get('started_ns');end=metadata.get('finished_ns')
    require(type(start)is int and type(end)is int and type(completed)is int and 0<=completed<start<=end,'capture START must follow native observation/completion')
    require(metadata.get('width')==width and metadata.get('height')==height and metadata.get('rgb_sha256')==hashlib.sha256(pixels).hexdigest(),'capture metadata/raster differs');return True
def review_contract(reviews):require(json.dumps(reviews,sort_keys=True)==json.dumps(REVIEWS,sort_keys=True),'complete ordered file-workflow review intents required')
def completed_before(keys,view,serial_end):
    # Select by native serial boundary, never by the capture timestamp being
    # checked: filtering by that timestamp would hide a stale capture.
    return max([row['completed_seen_ns']for row in keys if row['view']==view and row['serial_after']<serial_end]or[0])

def verify_keys(keys,serial,receipt):
    require(keys,'no physical native input evidence');seen=set();previous=-1;previous_seen=-1
    for index,row in enumerate(keys):
        view,token=row['view'],row['token'];after=row['serial_after']
        require(type(view)is int and type(token)is int and(view,token)not in seen,'duplicate key identity');seen.add((view,token))
        require(type(row['down'])is bool and type(after)is int and previous<=after<len(serial),'physical key boundary differs');previous=after
        require(type(row['sent_ns'])is int and type(row['completed_seen_ns'])is int and previous_seen<=row['sent_ns']<=row['completed_seen_ns'],'key completion timing differs');previous_seen=row['completed_seen_ns']
        # A later press of the same key is legitimate. Only this transition's
        # native completion slice can satisfy this metadata row.
        end=keys[index+1]['serial_after']if index+1<len(keys)else len(serial)
        require(type(end)is int and after<=end<=len(serial),'next physical boundary differs')
        require(receipt.key_completed(serial[:end],view,row['code'],row['down'],after=after)==token,'exact physical native key completion differs')
def verify_action_keys(keys,actions):
    def transitions(suffix):
        found=[(name,offset)for name,offset in actions.items()if name.endswith(suffix)]
        result=[]
        for name,offset in found:
            end=min([value for value in actions.values()if value>offset]or[2**63]);result.append([(row['code'],row['down'])for row in keys if offset<=row['serial_after']<end])
        return result
    def chord(*codes):return [(code,True)for code in codes]+[(code,False)for code in reversed(codes)]
    def text(value):return [item for code in value for item in [(('dot'if code=='.'else code),True),(('dot'if code=='.'else code),False)]]
    require(transitions('-rename')==[[('f2',True),('f2',False),*chord('ctrl','a'),*text('renamed.txt')]],'exact F2/rename native input differs')
    require(transitions('-rename-submit')==[[('ret',True),('ret',False)]],'exact rename submission differs')
    require(transitions('-rename-save')==[chord('ctrl','s')],'exact native replacement save differs')
    require(transitions('-paste')==[chord('ctrl','v'),chord('ctrl','v')],'two exact native paste actions required')

def view_contract(roots,views,review_views):
    require(len(review_views)==13 and review_views[:4]==[3,3,3,3]and review_views[4]==review_views[5]and review_views[11]==roots[4],'review/root role differs')
    text_views=[review_views[index]for index in (4,6,7,8,9,10,12)]
    require(len(set(text_views))==7 and not(set(text_views)&set(roots)),'distinct text/image lifetimes required')
    require(set(views)==set(roots)|set(text_views)|{4,5}and len(views)==15,'missing/arbitrary dynamic view admission')

def verify_focus_record(record,stages,actions,metadata,keys,serial,frame,baseline,chrome,gate,receipt,shell,ppm):
    fields={'phase','target_view','dismiss_after','baseline_hex','point','pre_capture','pre_serial_end','dismiss_key_token','dismiss_completion_seen_ns','after','sent_ns','receipt','completion_seen_ns','capture','serial_end'}
    require(set(record)==fields and record['phase']=='complete'and record['target_view']==3,'one complete planned Library focus record required')
    pre=stages['library-focus-precondition'];post=stages['library-focus-complete'];before=stages['library-before-text'];dismiss=actions['connected-server-dismiss'];after=actions['library-focus'];require(record['dismiss_after']==dismiss and record['after']==after>=pre['serial_end']>=dismiss,'planned focus native action boundaries differ')
    require(record['pre_capture']==pre['capture']and record['pre_serial_end']==pre['serial_end']and record['capture']==post['capture']and record['serial_end']==post['serial_end'],'planned focus stage/capture differs')
    require(record['baseline_hex']==baseline.hex(),'planned focus normal baseline differs');pre_serial=serial[:pre['serial_end']];post_serial=serial[:post['serial_end']]
    point=chrome.inactive_library_focus_point(frame(pre['capture']),pre_serial,3,shell,receipt,baseline);require(list(point)==record['point'],'unsafe/wrong focus point')
    require(receipt.popup_ready(frame(pre['capture']),pre_serial,None,dismiss,shell),'pre-focus popup dismissal ownership differs')
    esc=[row for row in keys if row['view']==2 and row['code']=='esc'and row['down']is False and dismiss<=row['serial_after']<pre['serial_end']];require(len(esc)==1 and esc[0]['token']==record['dismiss_key_token']==receipt.key_completed(pre_serial,2,'esc',False,after=dismiss),'actual shell2 Escape completion required')
    require(esc[0]['completed_seen_ns']==record['dismiss_completion_seen_ns'],'dismissal observation clock differs');observed(metadata[pre['capture']],frame(pre['capture']),record['dismiss_completion_seen_ns'])
    require(not any(int(m['kind'])in (0,1,4,5)for m in gate._FOCUS_POINTER.finditer(serial[dismiss:after])),'unplanned pointer action before focus')
    require(not any(int(view)>=3 for view in re.findall(r'Shell input adopted view=(\d+) ',serial[dismiss:post['serial_end']])),'application key before planned focus completion')
    require(gate.library_focus_completion(post_serial,point,after=after)==record['receipt'],'owned pointer/focus native receipt differs')
    require(type(record['sent_ns'])is int and type(record['completion_seen_ns'])is int and metadata[pre['capture']]['finished_ns']<=record['sent_ns']<=record['completion_seen_ns'],'focus action/completion clock differs')
    observed(metadata[post['capture']],frame(post['capture']),record['completion_seen_ns']);require(chrome.normal(frame(post['capture']),post_serial,3,shell,receipt,baseline,6,ppm.row_centers),'focused normal Library required after native focus completion');require(receipt._latest_overlay(frame(post['capture']),post_serial,shell)[0]>=after,'focused overlay predates action')
    require(before['serial_end']>=post['serial_end']and metadata[before['capture']]['started_ns']>metadata[post['capture']]['finished_ns'],'content measurement preceded completed focus capture')
    require(gate.library_focus_completion(serial[:before['serial_end']],point,after=after)==record['receipt'],'focus retried before first content measurement')
    require(chrome.normal(frame(before['capture']),serial[:before['serial_end']],3,shell,receipt,baseline,6,ppm.row_centers),'focused normal Library required before first content measurement')

def verify_selection(record,expected,stages,actions,metadata,keys,serial,frame,backgrounds,chrome,gate,receipt,shell,ppm,qmp,platform):
    view,directory,name,names=expected
    fields={'phase','view','directory','name','names','index','row_stage','point','down_after','control_down','pointer_after','pointer_sent_ns','pointer','pointer_seen_ns','pointer_stage','control_up','up_after','up_seen_ns','park_ready_stage','park_point','park_after','park_sent_ns','park','park_seen_ns','park_stage','selected_stage','click_qmp_ids','park_qmp_id'}
    require(set(record)==fields and record['phase']=='complete'and(record['view'],record['directory'],record['name'],record['names'],record['index'])==(view,directory,name,names,names.index(name)),'modified selection intent/path/index differs')
    row,pointer,ready,park,selected=[stages[record[key]]for key in('row_stage','pointer_stage','park_ready_stage','park_stage','selected_stage')];end=selected['serial_end'];require(row['serial_end']<=record['down_after']<record['pointer_after']<=pointer['serial_end']<=record['up_after']<ready['serial_end']<=record['park_after']<=park['serial_end']<=end,'selection native boundaries differ')
    require(all(record[key]in actions.values()for key in('down_after','pointer_after','up_after','park_after')),'selection action anchors missing');baseline=backgrounds[view]
    observed(metadata[row['capture']],frame(row['capture']),completed_before(keys,view,row['serial_end']));require(chrome.normal(frame(row['capture']),serial[:row['serial_end']],view,shell,receipt,baseline,len(names),ppm.row_centers),'selection row source is stale/modal')
    body=chrome.body(frame(row['capture']),serial[:row['serial_end']],view,shell,receipt);centers=ppm.row_centers(frame(row['capture']),body);point=[body[0]+min(160,body[2]//2),round(centers[record['index']])];require(record['point']==point,'selection clicked wrong measured row')
    control=record['control_down'];up=record['control_up'];require(gate.selection_control(serial[:record['pointer_after']],view,control['token'],True,after=record['down_after'])==control,'CtrlDown target/token differs');node=control['window_node']
    actual=gate.selection_pointer(serial[:pointer['serial_end']],node,(point[0]-body[0],point[1]-body[1]),after=record['pointer_after']);require(actual==record['pointer'],'modified native pointer ownership differs')
    require(gate.selection_control(serial[:ready['serial_end']],view,up['token'],False,after=record['up_after'])==up and up['window_node']==node and up['adopt_offset']>=actual['release_end'],'CtrlUp before pointer/wrong target')
    down_key=[k for k in keys if(k['view'],k['token'])==(view,control['token'])];up_key=[k for k in keys if(k['view'],k['token'])==(view,up['token'])];require(len(down_key)==len(up_key)==1 and up_key[0]['completed_seen_ns']==record['up_seen_ns']and down_key[0]['completed_seen_ns']<=record['pointer_sent_ns']<=record['pointer_seen_ns']<=up_key[0]['sent_ns'],'selection host clock/order differs')
    observed(metadata[ready['capture']],frame(ready['capture']),record['up_seen_ns']);require(list(chrome.selection_park_point(frame(ready['capture']),serial[:ready['serial_end']],view,shell,receipt,baseline,names,ppm.row_centers))==record['park_point']==[408,142],'wrong/occluded planned park')
    require(gate.selection_park(serial[:park['serial_end']],node,after=record['park_after'])==record['park'],'native park delivery differs');require(metadata[ready['capture']]['finished_ns']<=record['park_sent_ns']<=record['park_seen_ns'],'park input/observation clock differs')
    ids=record['click_qmp_ids'];require(isinstance(ids,list)and len(ids)==3 and all(type(i)is int for i in ids)and ids==list(range(ids[0],ids[0]+3))and type(record['park_qmp_id'])is int and record['park_qmp_id']>ids[-1],'planned pointer QMP IDs differ')
    px,py=platform.pointer(*point,1024,768);parkx,parky=platform.pointer(408,142,1024,768)
    packets=[{'events':[{'type':'abs','data':{'axis':'x','value':px}},{'type':'abs','data':{'axis':'y','value':py}}]},*[{'events':[{'type':'btn','data':{'button':'left','down':down}}]}for down in(True,False)],{'events':[{'type':'abs','data':{'axis':'x','value':parkx}},{'type':'abs','data':{'axis':'y','value':parky}}]}]
    require(all(qmp.get(i)=={'execute':'input-send-event','arguments':packet,'id':i}for i,packet in zip([*ids,record['park_qmp_id']],packets)),'planned exact click/park packet differs')
    control_packet=lambda down:{'events':[{'type':'key','data':{'down':down,'key':{'type':'qcode','data':'ctrl'}}}]}
    preceding=[row for i,row in sorted(qmp.items())if i<ids[0]and row['execute']=='input-send-event'];between=[row['arguments']for i,row in sorted(qmp.items())if ids[0]<=i<=record['park_qmp_id']and row['execute']=='input-send-event']
    require(preceding and preceding[-1]['arguments']==control_packet(True)and between==[*packets[:3],control_packet(False),packets[3]],'extra/reordered key/pointer input in selection')
    require(not gate._FOCUS_POINTER.search(serial[actual['release_end']:record['park_after']]),'extra pointer before planned park')
    observed(metadata[selected['capture']],frame(selected['capture']),record['park_seen_ns']);require(chrome.selected(frame(selected['capture']),serial[:end],view,shell,receipt,baseline,names,record['index'],ppm.row_centers),'expected unique selected row missing/wrong/hover-only')
    gate.selection_unchanged(serial[:end],after=record['pointer_after']);require(not re.search(r'\bShell input adopted ',serial[up['complete_end']:end]),'extra key before selected observation')
    later=[k for k in keys if k['serial_after']>=end];require(later and later[0]['sent_ns']>metadata[selected['capture']]['finished_ns'],'next shortcut preceded selected capture')

def verify_selections(records,roots,stages,actions,metadata,keys,serial,frame,backgrounds,chrome,gate,receipt,shell,ppm,qmp,platform):
    require(len(records)==3,'three modified selections required');previous=-1
    expected=[(roots[0],'','arm-notes.txt',['CopyTarget','MoveTarget','Source','arm-colors.png','arm-notes.txt','arm-tone.wav']),(roots[1],'','Source',['CopyTarget','MoveTarget','Source','arm-colors.png','arm-tone.wav','renamed.txt']),(roots[1],'CopyTarget','Source',['Source','keep.txt'])]
    for record,intent in zip(records,expected):
        require(previous<stages[record['row_stage']]['serial_end'],'selection record order differs');verify_selection(record,intent,stages,actions,metadata,keys,serial,frame,backgrounds,chrome,gate,receipt,shell,ppm,qmp,platform);previous=stages[record['selected_stage']]['serial_end']

def verify_rename_readiness(record,stages,boundaries,actions,keys,metadata,serial,frame,review,baseline,chrome,gate,receipt,shell,ppm):
    require(set(record)=={'phase','view','source','destination','after','post','post_finish_end','get','get_finish_end','review','ready_ns','reopen_action','reopen_after'}and(record['phase'],record['view'],record['source'],record['destination'])==('complete',3,'arm-notes.txt','renamed.txt'),'complete owned rename readiness required')
    submits=[offset for name,offset in actions.items()if name.endswith('-rename-submit')];require(submits==[record['after']],'unique native rename action differs');post=record['post'];read=record['get'];require(post in boundaries and read in boundaries and post['view']==read['view']==3 and(post['method'],post['path'],post['after'])==('POST','/api/files/rename',record['after'])and(read['method'],read['path'],read['after'])==('GET','/api/files?virtual_browser=true&dir=&offset=0',record['post_finish_end']),'rename POST/fresh root GET boundaries differ')
    pair=gate.rename_responses(serial[:read['serial_end']],record['after'],receipt);require(pair is not None and pair=={'post':post['receipt'],'post_finish_end':record['post_finish_end'],'get':read['receipt'],'get_finish_end':record['get_finish_end']},'rename raw request/dispatch ownership differs')
    for boundary in(post,read):
        stage=stages[boundary['stage']];require(stage['capture']==boundary['capture']and stage['serial_end']==boundary['serial_end'],'rename observation stage differs');observed(metadata[stage['capture']],frame(stage['capture']),boundary['seen_ns'])
    require(post['seen_ns']<=read['seen_ns']and post['serial_end']<=read['serial_end'],'rename POST/GET host/native order differs');get_frame=frame(read['capture']);require(chrome.normal(get_frame,serial[:read['serial_end']],3,shell,receipt,baseline,6,ppm.row_centers),'fresh normal root required after rename GET')
    require(record['review']==review and review['view']==3 and review['record']=={**gate.POST_RENAME_REVIEW,'capture':review['capture'],'inspection_sequence':review['record']['inspection_sequence'],'sha256':review['sha256']},'explicit renamed-present/old-absent review differs');entry=metadata[review['capture']];require(entry['started_ns']>metadata[read['capture']]['finished_ns']and review['serial_end']>=read['serial_end'],'renamed label review predates readback');observed(entry,frame(review['capture']),read['seen_ns']);require(chrome.normal(frame(review['capture']),serial[:review['serial_end']],3,shell,receipt,baseline,6,ppm.row_centers),'renamed listing review is modal/stale/unfocused')
    require(type(record['ready_ns'])is int and record['ready_ns']>=entry['finished_ns']and actions.get(record['reopen_action'])==record['reopen_after']>=review['serial_end'],'normal rename barrier/reopen action order differs');following=[row for row in keys if row['serial_after']>=record['reopen_after']];chord=[('ctrl',True),('shift',True),('t',True),('t',False),('shift',False),('ctrl',False)];require(len(following)>=6 and following[0]['view']==3 and[(row['code'],row['down'])for row in following[:6]]==chord and all(row['sent_ns']>record['ready_ns']for row in following[:6]),'reopen chord sent before renamed readiness/reordered')
    next_action=min([offset for offset in actions.values()if offset>record['reopen_after']]or[len(serial)+1]);window=[(row['code'],row['down'])for row in following if row['serial_after']<next_action];require(sum(window[index:index+6]==chord for index in range(max(0,len(window)-5)))==1,'duplicate reopen chord before next action')

def verify_launch_handoffs(records,roots,review_views,stages,actions,metadata,keys,serial,frame,chrome,gate,receipt,native,shell,qmp):
    require(len(records)==8,'all three history and five new-root launch handoffs required')
    root_path='/api/files?virtual_browser=true&dir=&offset=0';renamed='/api/files/text?path=renamed.txt';moved='/api/files/text?path=MoveTarget%2FSource%2Fpayload.txt'
    expected=[(3,5,review_views[4],renamed),(3,review_views[4],review_views[6],renamed),(3,None,roots[1],root_path),(roots[1],None,roots[2],root_path),(roots[2],review_views[8],review_views[9],moved),(roots[2],None,roots[3],root_path),(roots[3],None,roots[4],root_path),(roots[4],None,roots[5],root_path)]
    admitted_actions=[name for name in actions if name.endswith(('-reopen','-new-root'))];require(admitted_actions==[r['action']for r in records],'missing/extra/reordered launch chord action')
    previous=-1
    for record,(old,closed,new,path)in zip(records,expected):
        fields={'phase','action','after','old_view','path','closed','downs','releases','old_node','handoff','seen_ns','stage','capture','serial_end','completed_ns','completed_serial_end'}
        require(set(record)==fields and record['phase']=='complete'and(record['old_view'],record['closed'],record['path'])==(old,closed,path),'launch handoff intent/record differs')
        after=record['after'];end=record['serial_end'];done=record['completed_serial_end'];require(previous<=after==actions[record['action']]<end<done<=len(serial),'launch action/native boundaries differ');previous=done
        gate.launch_precondition(serial[:after],old,closed,receipt)
        codes=['ctrl','shift','t']if closed is not None else['ctrl','n'];masks=[4,5,5]if closed is not None else[4,4];release_masks=[5,4,0]if closed is not None else[4,0];downs=record['downs'];ups=record['releases'];require(len(downs)==len(ups)==len(codes),'extra/missing launch edges')
        edges=downs+ups;physical=[row['physical']for row in edges];require([row for row in keys if after<=row['serial_after']<done]==physical,'launch physical edge identity/ordering differs')
        require([(row['code'],row['down'],row['view'])for row in physical]==[(code,True,old)for code in codes]+[(code,False,new)for code in reversed(codes)],'launch releases must target only expected new view')
        for index,(row,mask)in enumerate(zip(edges,masks+release_masks)):
            p=row['physical'];bound=physical[index+1]['serial_after']if index+1<len(physical)else done;node=record['old_node']if index<len(downs)else record['handoff']['new_node'];require(row['binding']==gate.launch_key(serial[:bound],p,mask,node=node),'launch raw key/node/token differs')
            packet={'execute':'input-send-event','arguments':{'events':[{'type':'key','data':{'down':p['down'],'key':{'type':'qcode','data':p['code']}}}]},'id':p['qmp_id']};require(qmp.get(p['qmp_id'])==packet,'launch physical QMP edge differs')
        ids=[p['qmp_id']for p in physical];require(ids==sorted(set(ids))and[row for i,row in sorted(qmp.items())if ids[0]<=i<=ids[-1]and row['execute']=='input-send-event']==[qmp[i]for i in ids],'extra/reordered physical input during held launch')
        trigger=downs[-1]['binding'];prefix=serial[after:trigger['dispatch_end']];require(not gate._LAUNCH.search(prefix)and not re.search(r'\binput-dispatch command=ViewFocus\b',prefix),'focus/admission changed before trigger')
        handoff=gate.launch_handoff(serial[:end],after,trigger,record['old_node'],path,closed,receipt,native);require(handoff==record['handoff']and handoff['view']==new,'launch app/path/generation/focus ownership differs')
        stage=stages[record['stage']];require(stage['serial_end']==end and stage['capture']==record['capture'],'launch fresh stage differs');seen=record['seen_ns'];require(type(seen)is int and seen>=downs[-1]['physical']['completed_seen_ns'],'launch observation predates trigger completion');observed(metadata[record['capture']],frame(record['capture']),seen);require(chrome.body(frame(record['capture']),serial[:end],new,shell,receipt)is not None and gate.current_body(frame(record['capture']),serial[:end],new,shell,after=handoff['admission_end']),'new current owned focused body/overlay required before release')
        require(ups[0]['physical']['serial_after']>=end and ups[0]['physical']['sent_ns']>metadata[record['capture']]['finished_ns'],'release preceded fresh admitted/focused capture');require(not re.search(r'\binput-dispatch command=ViewFocus\b',serial[handoff['focus_end']:done])and not gate._LAUNCH.search(serial[handoff['admission_end']:done]),'release focus/admission changed')
        require(type(record['completed_ns'])is int and record['completed_ns']>=ups[-1]['physical']['completed_seen_ns'],'launch completion host clock differs')

def qualify(capsule,pin):
    require(re.fullmatch('[0-9a-f]{64}',pin or '')and sha(child(capsule,'prepared.json'))==pin,'reviewed capsule pin differs')
    prepared=document(capsule,'prepared.json');result=document(capsule,'result.json');serial=child(capsule,'serial.log').read_text(errors='replace')
    require(type(result.get('qemu_exit'))is int and result['qemu_exit']==0 and type(result.get('outside_app_api_requests'))is int and result['outside_app_api_requests']==0 and type(result.get('elapsed_seconds'))in (int,float)and 0<result['elapsed_seconds']<=240,'bounded clean guest/native-only result required')
    for field in ('native_library','native_feed_connected','native_save_receipt','native_reopen','native_image'):require(result.get(field)is True,'missing basic native gate: '+field)
    require(document(capsule,'run.claim')['prepared_sha256']==pin,'exclusive run claim differs')
    require(document(capsule,'run-inputs.json')=={**prepared,'guest_started':True},'executed sealed inputs differ')
    source=Path(prepared['invocation']);require(source.resolve()==source and source.is_relative_to(ROOT/'target/xtask/logs'),'owned frozen source required')
    require(sha(child(source,'source-manifest.json'))==prepared['source_manifest_sha256'],'source manifest changed')
    source_files=document(source,'source-manifest.json')['files']
    for name,digest in source_files.items():require(sha(child(source/'source',name))==digest,'frozen source changed: '+name)
    for name,digest in prepared['image'].items():
        if name!='boot-time':require(sha(child(capsule/'fat',name))==digest,'image changed: '+name)
    require(prepared['image']['kernel']==prepared['kernel_sha256'],'kernel pin differs')
    kernel=child(capsule/'fat','kernel').read_bytes();require(all(value.encode()in kernel for value in (FRONTEND,LIBRARY)),'actual kernel lacks native data pins')
    # Compiled GUEST and revised HOST have separate reviewed closed identities.
    host_source=document(capsule,'host-source-manifest.json');require(sha(child(capsule,'host-source-manifest.json'))==prepared['host_source_manifest_sha256'],'sealed HOST source manifest changed')
    for name in ('apps/derp/native_host_inputs.py','apps/derp/bundle.py','apps/derp/native_file_geometry.py','apps/derp/tests/native_files_qualify.py'):
        require(sha(child(ROOT,name))==host_source['files'].get(name),'current HOST admission/geometry/qualifier differs')
    admission=load('reviewed_host_admission',child(ROOT,'apps/derp/native_host_inputs.py'));host=admission.admit_host(child(capsule,'host-manifest.json'),prepared['host_manifest_sha256'],source,prepared['kernel_sha256'])
    require(prepared.get('geometry_profile')==admission.HOST_PROFILE and prepared.get('host_revision')==host['host']['revision']and prepared['host_source_manifest_sha256']==host['host']['source_manifest_sha256'],'sealed HOST revision/profile differs');admission.verify_host_tree(capsule/'reviewed-host-source',host['files'])
    require(host_source['files']==host['files']and sha(Path(__file__))==host['files'][admission.HOST_QUALIFIER],'qualifier not in reviewed HOST source')
    executed=capsule/'executed-helpers';helpers=document(executed,'manifest.json')['files'];require(set(helpers)==set(admission.HOST_LOADED),'exact closed loaded HOST helper set required')
    for name,digest in helpers.items():require(sha(child(executed,name))==digest==host['files'][name],'executed helper/HOST source differs: '+name)
    require(sha(child(capsule,'executed-harness.py'))==helpers['apps/derp/native_host.py'],'executed harness differs')
    require(prepared['preparer_sha256']==helpers['apps/derp/native_host_inputs.py']and prepared['bundle_sha256']==helpers['apps/derp/bundle.py'],'sealed admission helpers differ')
    geometry=load('executed_files_geometry',child(executed,'apps/derp/native_file_geometry.py'));chrome=geometry.authenticate(host['ui']['assets'],host['ui']['manifest'],source/'source')
    gate=load('executed_files_gate',child(executed,'apps/derp/native_file_gate.py'));receipt=load('executed_files_receipts',child(executed,'apps/derp/native_host_oracle.py'));shell=load('executed_files_shell',child(executed,'scripts/shell_oracle.py'));native=load('executed_files_native',child(executed,'apps/derp/native_oracle.py'));ppm=load('executed_files_ppm',child(executed,'tests/desktop-ux/oracle.py'));image=load('executed_files_image',child(executed,'apps/derp/image_oracle.py'));bundle=load('executed_files_bundle',child(executed,'apps/derp/bundle.py'))
    require(sha(child(capsule,'data-receipt.json'))==prepared['data_receipt_sha256'],'sealed data receipt changed');data=document(capsule,'data-receipt.json');selected=selected_identity(prepared,admission,host,data,sha(child(source,'browser-inputs/candidate-evidence/descriptor.json')));roots=file_contract(prepared,result,serial,selected)
    for key,pin_value in [('frontend',FRONTEND),('library',LIBRARY)]:
        item=data[key];root=Path(item['root']);manifest=Path(item['manifest']);require(root.resolve()==root and manifest.resolve()==manifest and root.is_relative_to(ROOT/'artifacts')and manifest.is_relative_to(ROOT/'artifacts'),'owned closed data required')
        payload=bundle.authenticate(root,manifest,pin_value,library=key=='library');require(len(payload)==(66 if key=='frontend'else 6),'data exact set differs')
        if key=='library':require({name:hashlib.sha256(value).hexdigest()for name,value in payload.items()}==data['fixture_hashes'],'Library bytes differ')
    stages=document(capsule,'stages.json');require(stages==result['stages']and len(stages)>17,'full dynamic stages required')
    actions=document(capsule,'actions.json');metadata=document(capsule,'capture-metadata.json');keys=document(capsule,'physical-keys.json');records=result['native_file_operations']['records'];reviews=[row for row in records if 'review'in row];transfers=[row for row in records if 'transfer'in row]
    require(len(records)==len(reviews)+len(transfers)and len(transfers)==2,'exact review/transfer records required')
    frames={}
    def frame(name):
        if name not in frames:frames[name]=ppm.parse_ppm(child(capsule,name).read_bytes())
        return frames[name]
    verify_keys(keys,serial,receipt);verify_action_keys(keys,actions)
    focus_record=document(capsule,'library-focus.json');require(focus_record==result.get('library_focus'),'planned focus record changed');verify_focus_record(focus_record,stages,actions,metadata,keys,serial,frame,geometry.background(frame(stages['native-library']['capture']),geometry.BODY),chrome,gate,receipt,shell,ppm)
    for name,stage in stages.items():
        current=frame(stage['capture']);entry=metadata[stage['capture']];require(entry['capture']==stage['capture']and stage['capture_started_ns']==entry['started_ns'],'stage capture identity differs');observed(entry,current,0)
        checked=serial[:stage['serial_end']];require(receipt._latest_overlay(current,checked,shell)is not None,'latest native shell overlay differs: '+name)
    expected=[]
    for index,review in enumerate(reviews):
        name=review['capture'];entry=metadata[name];current=frame(name);checked=serial[:review['serial_end']];view=review['view'];require(gate.current_body(current,checked,view,shell),'review current body differs')
        observed(entry,current,completed_before(keys,view,review['serial_end']));require(sha(child(capsule,name))==review['sha256'],'review capture changed')
        require(tuple(review['body'])==chrome.body(current,checked,view,shell,receipt),'review native focused geometry differs')
        saved=document(capsule,review['review']+'-reviewed.json');require(saved==review['record'],'review record changed');require(('input_point'in saved)==('dialog_bounds'in saved)==(index==1),'only Rename input review requires actual bounded input geometry');require(entry['capture']==name,'review metadata capture identity differs')
        semantic={key:value for key,value in saved.items()if key not in ('capture','inspection_sequence','sha256','input_point','dialog_bounds')};expected.append(semantic)
        number=re.fullmatch(re.escape(review['review'])+r'-inspection-(\d+)\.ppm',name);require(number is not None and int(number[1])==saved['inspection_sequence']and saved['capture']==name,'review refreshed identity differs')
        gate.review_record(json.dumps(saved),{**semantic,'capture':name,'inspection_sequence':int(number[1])},review['sha256'],review['body']if 'input_point'in saved else None)
        require(document(capsule,review['review']+'-checkpoint.json')=={'capture':name,'sha256':review['sha256'],'expected':{**semantic,'capture':name,'inspection_sequence':int(number[1])},'view':view,'serial_end':review['serial_end'],'point_required':index==1},'review checkpoint changed')
        # Every earlier refresh and capture remains present and hash-bound.
        for sequence in range(int(number[1])):
            previous=f"{review['review']}-inspection-{sequence:02}.ppm";request=document(capsule,f"{review['review']}-refresh-{sequence:02}.json");require(request=={'sha256':sha(child(capsule,previous)),'capture':previous,'inspection_sequence':sequence},'refresh history changed');observed(metadata[previous],frame(previous),0)
    review_contract(expected)
    # Replay every measured row/dismissal against a normal root baseline.
    normal=gate.Driver({});backgrounds={3:normal.background(frame(reviews[0]['capture']),tuple(reviews[0]['body']))}
    for boundary in document(capsule,'native-boundaries.json'):
        if boundary['path']=='/api/files?virtual_browser=true&dir=&offset=0':
            checked=serial[:boundary['serial_end']];body=native.body_region_bounds(next(p[4]for p in reversed(shell.proofs(checked))if p[0]==boundary['view']));backgrounds[boundary['view']]=normal.background(frame(boundary['capture']),body)
    require(set(backgrounds)==set(roots),'missing fresh root listing baseline')
    rename=document(capsule,'rename-readiness.json');require(rename==result.get('rename_readiness'),'rename readiness record changed');verify_rename_readiness(rename,stages,document(capsule,'native-boundaries.json'),actions,keys,metadata,serial,frame,reviews[3],backgrounds[3],chrome,gate,receipt,shell,ppm)
    geometry.authenticate_selection(data['frontend']['root'],ROOT/'artifacts/derp/clipboard-abi01/fresh')
    selections=document(capsule,'native-selections.json');require(selections==result.get('native_selections'),'modified selection records changed');qmp={row['send']['id']:row['send']for row in[json.loads(line)for line in child(capsule,'qmp.jsonl').read_text().splitlines()]if 'send'in row};platform=load('selection_platform',child(executed,'apps/derp/native_platform.py'));verify_selections(selections,roots,stages,actions,metadata,keys,serial,frame,backgrounds,chrome,gate,receipt,shell,ppm,qmp,platform)
    handoffs=document(capsule,'native-launch-handoffs.json');require(handoffs==result.get('native_launch_handoffs'),'launch handoff records changed');verify_launch_handoffs(handoffs,roots,[row['view']for row in reviews],stages,actions,metadata,keys,serial,frame,chrome,gate,receipt,native,shell,qmp)
    row_observations=document(capsule,'native-rows.json');require(row_observations==result['native_row_observations'],'row observations changed')
    require({row['stage']for row in row_observations}=={name for name in stages if name.endswith('-rows')or name.endswith('-dismissed-listing')}and len(row_observations)==len({row['stage']for row in row_observations}),'every measured row needs one observation')
    for row in row_observations:
        stage=stages[row['stage']];view=row['view'];require(view in roots and stage['capture']==row['capture']and stage['serial_end']==row['serial_end'],'row native identity/boundary differs')
        current=frame(row['capture']);checked=serial[:row['serial_end']];body=chrome.body(current,checked,view,shell,receipt);proofs=[p for p in shell.proofs(checked)if p[0]==view]
        require(proofs and tuple(native.body_region_bounds(proofs[-1][4]))==tuple(body)and gate.current_body(current,checked,view,shell),'measured row current native body differs')
        observed(metadata[row['capture']],current,max(row['completed_ns'],completed_before(keys,view,row['serial_end'])))
        require(chrome.normal(current,checked,view,shell,receipt,backgrounds[view],row['count'],ppm.row_centers),'cached/modal/wrong row count reached measurement')
    jobs=[]
    for cut,record in zip((False,True),transfers):
        saved=record['transfer'];action=saved['after'];actual=gate.transfer(serial[:saved['complete_offset']],saved['view'],cut,after=action);require(actual=={k:v for k,v in saved.items()if k!='after'},'native transfer raw receipts differ');require(saved['connection_generation']==2 and saved['view']in roots,'native transfer selected generation/view differs');jobs.append(saved['job'])
    require(len(set(jobs))==2,'copy and move require distinct job identities')
    boundaries=document(capsule,'native-boundaries.json');require(boundaries==result['native_observation_boundaries']and boundaries,'native observation boundaries missing')
    for boundary in boundaries:
        stage=stages[boundary['stage']];require(stage['capture']==boundary['capture']and stage['serial_end']==boundary['serial_end'],'accepted response boundary/stage differs');observed(metadata[boundary['capture']],frame(boundary['capture']),max(boundary['seen_ns'],completed_before(keys,boundary['view'],boundary['serial_end'])))
        require(receipt.response(serial[:boundary['serial_end']],boundary['method'],boundary['path'],after=boundary['after'])==boundary['receipt'],'native response observation receipt differs')
        require(gate.current_body(frame(boundary['capture']),serial[:boundary['serial_end']],boundary['view'],shell),'observed native body differs')
        chrome.body(frame(boundary['capture']),serial[:boundary['serial_end']],boundary['view'],shell,receipt)
    # All dynamic views, including temporary roots, must finish the owner FIFO.
    launches=list(gate._LAUNCH.finditer(serial));views=[int(row[1])for row in launches];require(len(views)==len(set(views))and set(roots)<=set(views),'unique actual native view admission required')
    for view in views:require(receipt.retired(serial,view),'missing complete retirement: '+str(view))
    # Bind each semantic role, including roots with no text review, to the
    # exact actual admission set. Extra or recycled native views cannot hide.
    review_views=[row['view']for row in reviews]
    view_contract(roots,views,review_views)
    require(native.reopen_identity(serial,4)==(3,5),'initial saved app reopen differs')
    for old,index in [(5,4),(review_views[4],6),(review_views[8],9)]:
        admission=next(row for row in launches if int(row[1])==review_views[index]);checked=serial[:reviews[index]['serial_end']]
        require(gate.reopened(checked,old,admission.start())==review_views[index],'wrong closed-history target retarget')
    # Cold text reviews must follow a new view admission and actual path GET.
    from urllib.parse import quote
    cold=[]
    for review,intent in zip(reviews,REVIEWS):
        if 'readable_text'not in intent:continue
        checked=serial[:review['serial_end']];view=review['view'];admission=next(row for row in launches if int(row[1])==view);read=receipt.response(checked,'GET','/api/files/text?path='+quote(intent['path'],safe=''),after=admission.end());require(read and read['generation']==2,'missing cold native path read');cold.append(read)
        if admission[3]=='true':
            prior=[row for row in launches if row.start()<admission.start()and row[2]==admission[2]];require(prior and gate.reopened(checked,int(prior[-1][1]),admission.start())==view,'closed-history identity/retirement differs')
    def crop(value):return b''.join(value[2][(y*value[0]+60)*3:(y*value[0]+350)*3]for y in range(176,198))
    require(crop(frame(reviews[4]['capture']))==crop(frame(stages['native-reopened']['capture'])),'renamed closed history lost saved71')
    require(crop(frame(reviews[5]['capture']))==crop(frame(reviews[6]['capture'])),'rename save/cold reopen glyphs differ')
    require(len({crop(frame(reviews[index]['capture']))for index in (7,8,9,10)})==1,'original/copy/moved/reopened payload glyphs differ')
    for path,suffix in [('/api/files/rename','-rename-submit'),('/api/files/edit','-rename-save')]:
        anchors=[offset for name,offset in actions.items()if name.endswith(suffix)];require(len(anchors)==1,'unique mutation action required')
        response=receipt.response(serial[:reviews[5]['serial_end']],'POST',path,after=anchors[0]);require(response and response['generation']==2,'missing native rename/replacement write')
    for stage,method,path,after in [('native-library','GET','/api/config',0),('native-library','GET','/api/files?virtual_browser=true&dir=&offset=0',0),('native-text','GET','/api/files/text?path=arm-notes.txt',0),('native-saved','POST','/api/files/edit',stages['native-text']['serial_end']),('native-reopened','GET','/api/files/text?path=arm-notes.txt',stages['retired-4']['serial_end'])]:
        response=receipt.response(serial[:stages[stage]['serial_end']],method,path,after=after);require(response and response['generation']==2,'initial exact native path receipt missing')
    image_admission=next(row for row in launches if int(row[1])==reviews[-1]['view']);response=receipt.response(serial[:reviews[-1]['serial_end']],'GET','/api/media/arm-colors.png',after=image_admission.end());require(response and response['generation']==2,'fresh actual native image request missing')
    # Initial native behavior and final PNG remain independently verified.
    for name,kind,anchor,overlay in [('server-before','server','server-open',None),('native-selection','server','server-open','select-in-os'),('launcher','launcher','launcher-open',None),('native-connected','server','connected-server-open',None)]:
        stage=stages[name];require(receipt.popup_ready(frame(stage['capture']),serial[:stage['serial_end']],kind,actions[anchor],shell,overlay_after=actions[overlay]if overlay else None),'initial native popup ownership differs')
    for suffix,expected_record in [('selection',{'button_text':'In AluminOS','enabled':True,'point':[720,388]}),('selection-committed',{'selected':'In AluminOS','switching':False})]:
        checkpoint=document(capsule,suffix+'-checkpoint.json');identity={'sha256':checkpoint['sha256']}
        if suffix=='selection-committed':
            identity=selection_review_contract(capsule,checkpoint,stages['native-selection'],metadata,serial,actions,receipt,shell,frame)
        require(document(capsule,suffix+'-reviewed.json')=={**expected_record,**identity},'native selector review differs');capture_name=Path(checkpoint['capture']).name;require(sha(child(capsule,capture_name))==checkpoint['sha256'],'selector capture changed')
    for name,view in [('native-library',3),('native-feed',3),('library-before-text',3),('native-text',4),('native-saved',4),('retired-4',3),('native-reopened',5),('retired-5',3),('library-before-image',roots[-1])]:
        stage=stages[name];chrome.body(frame(stage['capture']),serial[:stage['serial_end']],view,shell,receipt)
    require(native.text_content_rendered(*frame(stages['native-text']['capture'])),'original29-byte glyphs missing')
    original_saved=frame('saved-before-close.ppm');require(crop(original_saved)==crop(frame(stages['native-reopened']['capture'])),'base replacement/reopen differs')
    require(receipt.feed(serial[:stages['native-connected']['serial_end']],3),'actual native typed feed missing');green=frame(stages['native-connected']['capture']);require(sum(tuple(green[2][(y*green[0]+x)*3:(y*green[0]+x)*3+3])==(47,158,68)for y in range(105,160)for x in range(674,700))>=20,'Connected green pixels missing')
    last=reviews[-1];require(image.quadrants(*frame(last['capture']),tuple(last['body'])),'actual native PNG missing')
    require(receipt.no_external_api(child(capsule,'fixture.log').read_text(errors='replace')),'outside app API detected')
    require(not ppm.CRASH.search(serial)and not re.search(r'\bAluminOS-(?:gc|vm)-invalid-root\b|GCROOT[^\n]*invalid|invalid root',serial,re.I),'guest fatal/invalid root')
    require(document(capsule,'kvm.json')=={'enabled':True,'present':True},'actual KVM required')
    require(all(row.get('exit')is not None and 'error'not in row for row in result['cleanup'])and {row['name']for row in result['cleanup']}=={'qemu','fixture'},'owned process cleanup incomplete')
    names=['prepared.json','result.json','stages.json','actions.json','serial.log','fixture.log','qmp.jsonl','run.claim','run-inputs.json','data-receipt.json','host-manifest.json','host-source-manifest.json','capture-metadata.json','physical-keys.json','native-boundaries.json','native-rows.json','native-selections.json','native-launch-handoffs.json','rename-readiness.json','library-focus.json','executed-helpers/manifest.json','selection-checkpoint.json','selection-reviewed.json','selection-committed-checkpoint.json','selection-committed-reviewed.json','selection-committed-review-window.json',*[p.name for p in capsule.glob('selection-committed-checkpoint-*.json')],'kvm.json','saved-before-close.ppm',*metadata,*[row['review']+'-reviewed.json'for row in reviews],*[row['review']+'-checkpoint.json'for row in reviews],*[path.name for path in capsule.glob('*-refresh-*.json')]]
    return {'passed':True,'scope':'short physical native RAM rename/history/save/copy/move/cold-reopen/PNG/full-retirement workflow','candidate':selected,'kernel_sha256':prepared['kernel_sha256'],'data_receipt_sha256':prepared['data_receipt_sha256'],'source_manifest_sha256':prepared['source_manifest_sha256'],'host_revision':prepared['host_revision'],'host_manifest_sha256':prepared['host_manifest_sha256'],'host_source_manifest_sha256':prepared['host_source_manifest_sha256'],'executed_geometry_sha256':helpers['apps/derp/native_file_geometry.py'],'jobs':jobs,'cold_reads':cold,'retired_views':views,'reviews':len(reviews),'physical_transitions':len(keys),'outside_app_api_requests':0,'evidence_sha256':{name:sha(child(capsule,name))for name in names},'qualifier_sha256':sha(Path(__file__)),'full_backend_parity':False,'gc_stability_acceptance':False,'audio_acceptance':False,'capacity_acceptance':False,'default_promotion':False}
def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('capsule',type=Path);parser.add_argument('output',type=Path);parser.add_argument('--prepared-sha256',required=True);args=parser.parse_args();capsule=args.capsule.absolute();out=args.output.absolute()
    require(capsule.resolve()==capsule and capsule.is_relative_to(ROOT/'artifacts')and out.resolve()==out and out.is_relative_to(ROOT/'artifacts')and not out.exists(),'owned canonical capsule/fresh ignored output required')
    result=qualify(capsule,args.prepared_sha256);out.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps({key:value for key,value in result.items()if key!='evidence_sha256'},indent=2))
if __name__=='__main__':main()
