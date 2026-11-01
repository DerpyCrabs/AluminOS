"""Native-only file workflow observation. No host/backend HTTP access.

Clipboard epochs, connection generations and request/response keys are distinct.
Cold guest reads/rendered inspection remain required in addition to these receipts.
"""
import re,importlib.util,time,json
from pathlib import Path
_spec=importlib.util.spec_from_file_location("native_files_geometry",Path(__file__).with_name("native_file_geometry.py"));geometry=importlib.util.module_from_spec(_spec);_spec.loader.exec_module(geometry)

# ViewKey logs the native seat mask; ViewPointer logs the converted LibWeb ABI.
# Frozen browser_input.rs browser_modifiers(4)==2; KeyCode.h Mod_Ctrl=(1<<1).
SYSTEM_CTRL=4
BROWSER_POINTER_CTRL=2
BROWSER_POINTER_UNMODIFIED=0
MODIFIER_SOURCE_SHA256='144c50bda98976e398df64d5bcd8ebcf90d3472560f79bc5481fed069ddb87a2'
MODIFIER_ABI_HEADER_SHA256='7d8bcb4886bcbca14b3c6599461a8cc7e135ac2378e826e02d32392acf68398f'

_READ=re.compile(r'\bderp-native clipboard-read view=(\d+) generation=(\d+) count=(\d+) cut=(true|false)(?=\r?\n|$)')
_COMPLETE=re.compile(r'\bderp-native clipboard-complete view=(\d+) generation=(\d+) success=(true|false) accepted=(true|false)(?=\r?\n|$)')
_REQUEST=re.compile(r'\bderp-local admission cpp=(\d+) generation=(\d+) method=(POST|GET) path=(/api/file-jobs\S*) key=Key \{ generation: ConnectionGeneration\((\d+)\), id: (\d+) \}(?=\r?\n|$)')
_LAUNCH=re.compile(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=(true|false)(?=\s|$)')

def _positive(value):
    number=int(value)
    if not 0<number<2**64 or str(number)!=value:raise ValueError('native u64 identity differs')
    return number

def _delivered(serial,request,before):
    cpp,generation,_,_,_,key=request.groups()
    prefix=rf'\bderp-local dispatch cpp={cpp} generation={generation} key={key} '
    headers=list(re.finditer(prefix+r'headers=(\d+)(?=\s|$)',serial[request.end():before]))
    finishes=list(re.finditer(prefix+r'finish=(\d+)(?=\s|$)',serial[request.end():before]))
    if len(headers)!=1 or len(finishes)!=1 or headers[0][1]!='200' or finishes[0][1]!='0' or finishes[0].start()<=headers[0].start():raise ValueError('unique successful local dispatch before native completion required')
    return request.end()+finishes[0].end()

def transfer(serial,view,cut,*,after=0):
    serial=serial[after:];reads=list(_READ.finditer(serial));completes=list(_COMPLETE.finditer(serial))
    if not completes:return None
    if len(reads)!=1 or len(completes)!=1:raise ValueError('unique native clipboard read and completion required')
    read,complete=reads[0],completes[0];epoch=_positive(read[2])
    if _positive(read[1])!=view or _positive(complete[1])!=view or _positive(read[3])!=1 or (read[4]=='true')!=cut or _positive(complete[2])!=epoch or (complete[3],complete[4])!=('true','true') or complete.start()<=read.end():raise ValueError('native clipboard identity/order/outcome differs')
    if re.search(r'\bderp-native clipboard-set\b',serial[read.end():complete.start()]):raise ValueError('clipboard replaced during transfer')
    requests=list(_REQUEST.finditer(serial));posts=[r for r in requests if r[3]=='POST'];polls=[r for r in requests if r[3]=='GET'and r[4]!='/api/file-jobs']
    if len(posts)!=1 or not polls or posts[0][4]!='/api/file-jobs':raise ValueError('unique local job POST and poll required')
    post=posts[0];generation=_positive(post[2]);cpp=_positive(post[1]);key=_positive(post[6]);seen_cpp=set();seen_key=set()
    for request in requests:
        owned_cpp,owned_key=_positive(request[1]),_positive(request[6])
        if owned_cpp in seen_cpp or owned_key in seen_key or request[2]!=post[2] or request[5]!=post[2]:raise ValueError('local request ownership/generation differs')
        seen_cpp.add(owned_cpp);seen_key.add(owned_key)
    if post[5]!=post[2] or post.start()<=read.end():raise ValueError('POST native generation/order differs')
    post_end=_delivered(serial,post,complete.start());jobs=set()
    for poll in polls:
        if poll.start()<=post_end:raise ValueError('local job poll ownership/order differs')
        job=re.fullmatch(r'/api/file-jobs/(local-([1-9]\d*)-([1-9]\d*))',poll[4])
        if not job or int(job[2])!=generation:raise ValueError('local job identity/generation differs')
        _positive(job[3]);jobs.add(job[1]);_delivered(serial,poll,complete.start())
    if len(jobs)!=1:raise ValueError('ambiguous native job identity')
    return {'view':view,'clipboard_generation':epoch,'cut':cut,'connection_generation':generation,'job':next(iter(jobs)),'post_cpp':cpp,'post_key':key,'poll_cpp':[int(p[1])for p in polls],'complete_offset':after+complete.end()}

def reopened(serial,closed_view,after):
    old=[m for m in _LAUNCH.finditer(serial[:after])if int(m[1])==closed_view]
    if len(old)!=1:return None
    cursor=old[0].end()
    for pattern in [rf'\bShell retirement cancel view={closed_view}(?=\s|$)',rf'\bShell retirement collected view={closed_view}(?=\s|$)',rf'\bShell retirement barrier view={closed_view}(?=\s|$)',rf'\bderp-native closed view={closed_view} result=Ok\(\(\)\)(?=\s|$)']:
        found=re.search(pattern,serial[cursor:after])
        if found is None:return None
        cursor+=found.end()
    new=list(_LAUNCH.finditer(serial[after:]))
    if len(new)>1:raise ValueError('ambiguous new native launch')
    if len(new)!=1 or new[0][2]!=old[0][2] or new[0][3]!='true' or int(new[0][1])<=closed_view:return None
    return int(new[0][1])

# The driver below uses ONLY the existing owned QMP peer and normal copied app.
# It never reads/mutates native RAM through a host HTTP/API shortcut.
def launch(serial,after,*,reopen=False):
    matches=list(_LAUNCH.finditer(serial[after:]))
    if len(matches)>1:raise ValueError('ambiguous native app launch')
    if not matches or (matches[0][3]=='true')!=reopen:return None
    return _positive(matches[0][1])

# Authenticated fresh66 capture-keydown listener and compiled GUEST bridge/Seat.
# The listener calls the bridge on keydown; native admission/focus is async.
LAUNCH_SHORTCUT_SOURCE_SHA256='de606df25f80705988a6c660297a8005415c316025e3130a025d5033e702d326'
LAUNCH_BRIDGE_SOURCE_SHA256='b0c88c1f1c9748c1946b01873c29e6137ba08cf73e8c4385857ab834c14ade84'
_LAUNCH_KEY={'ctrl':(17,0,'LeftControl'),'shift':(16,0,'LeftShift'),'t':(84,116,"Us('t')"),'n':(78,110,"Us('n')")}
def launch_key(serial,edge,modifiers,*,node=None):
    """Bind one physical transition to the actual Seat target, never old-or-new."""
    view,token,code,down,after=(edge[k]for k in('view','token','code','down','serial_after'));_positive(str(view));_positive(str(token));key,label,name=_LAUNCH_KEY[code];tail=serial[after:]
    adopted=list(re.finditer(r'\bShell input adopted view=(\d+) token=(\d+) key=(\d+) label=(\d+) down=([01])(?=\r?\n|$)',tail))
    completed=list(re.finditer(rf'\bShell input completed view={view} token={token} status=(\d+)(?=\r?\n|$)',tail))
    if len(adopted)!=1 or tuple(map(int,adopted[0].groups()))!=(view,token,key,label,int(down))or len(completed)!=1 or completed[0][1]!='0' or completed[0].start()<=adopted[0].end():raise ValueError('unique launch key adoption/completion differs')
    commands=list(re.compile(r'\binput-dispatch command=ViewKey \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), key: ([^,]+), state: (Pressed|Released), modifiers: (\d+) \} result=([^\r\n]+)').finditer(tail,adopted[0].end(),completed[0].start()))
    if len(commands)!=1:raise ValueError('unique launch key target required')
    command=commands[0];actual=_positive(command[1])
    if(command[2],command[3],int(command[4]),command[5])!=(name,'Pressed'if down else'Released',modifiers,'Ok(Completed)')or(node is not None and actual!=node):raise ValueError('launch key current-focus owner/modifier differs')
    return {'view':view,'token':token,'code':code,'down':down,'window_node':actual,'modifiers':modifiers,'adopt_offset':after+adopted[0].start(),'dispatch_offset':after+command.start(),'dispatch_end':after+command.end(),'complete_end':after+completed[0].end()}

def launch_precondition(serial,old_view,closed,receipt):
    launches=list(_LAUNCH.finditer(serial))
    if sum(int(m[1])==old_view for m in launches)!=1 or receipt.retired(serial,old_view):raise ValueError('launch chord requires exact live old view')
    if closed is not None:
        old=[m for m in launches if int(m[1])==closed]
        if len(old)!=1:raise ValueError('unique closed history app required before input')
        cursor=old[0].end()
        for pattern in [rf'\bShell retirement cancel view={closed}(?=\s|$)',rf'\bShell retirement collected view={closed}(?=\s|$)',rf'\bShell retirement barrier view={closed}(?=\s|$)',rf'\bderp-native closed view={closed} result=Ok\(\(\)\)(?=\s|$)']:
            found=re.search(pattern,serial[cursor:])
            if found is None:raise ValueError('complete history retirement required before input')
            cursor+=found.end()

def launch_handoff(serial,after,trigger,old_node,path,closed,receipt,native):
    """One expected admission, actual new focus and owned native cold read.

    Called before any release: unexpected/duplicate ownership fails closed.
    A missing admission/focus/read returns pending, never permits a release.
    """
    tail=serial[after:]
    if re.search(r'\bderp-native launch rejected\b',tail):raise ValueError('native launch rejected')
    all_attempts=list(re.finditer(r'\bderp-native launch view=[^\r\n]+',tail));matches=list(_LAUNCH.finditer(serial,after))
    if len(all_attempts)>1 or len(matches)>1:raise ValueError('duplicate/unrelated launch during held chord')
    if not all_attempts:return None
    if len(matches)!=1:raise ValueError('native launch admission failed')
    admitted=matches[0];view,app=_positive(admitted[1]),_positive(admitted[2]);prior=list(_LAUNCH.finditer(serial[:after]));old_views=[int(m[1])for m in prior]
    if admitted.start()<=trigger['dispatch_end']or view<=max(old_views or[0])or(admitted[3]=='true')!=(closed is not None):raise ValueError('launch trigger/new view/kind differs')
    if closed is not None:
        if reopened(serial,closed,after)!=view:raise ValueError('history app/retirement ownership differs')
    elif any(int(m[2])==app for m in prior):raise ValueError('new Library reused app identity')
    focus=list(re.compile(r'\binput-dispatch command=ViewFocus \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), active: (true|false) \} result=([^\r\n]+)').finditer(serial,admitted.end()))
    if len(focus)>2:raise ValueError('extra focus change during held launch')
    for index,m in enumerate(focus):
        if m[3]!='Ok(Completed)'or(index==0 and(int(m[1])!=old_node or m[2]!='false'))or(index==1 and(int(m[1])==old_node or m[2]!='true')):raise ValueError('launch focus owner/order/status differs')
    if len(focus)!=2:return None
    if re.search(r'\bShell input adopted\b',serial[trigger['complete_end']:]):raise ValueError('key release/input before observed launch handoff')
    reads=receipt.requests(serial,'GET',path);reads=[r for r in reads if r['offset']>admitted.end()]
    # Mount and feed invalidation may both read this idempotent resource.
    # Completion order is append-only: later arrivals cannot replace the bound read.
    completed=[];identities=set()
    for read in reads:
        if read['generation']!=2:raise ValueError('launch connection generation differs')
        identity=(read['cpp'],read['generation'],read['key'])
        if identity in identities:raise ValueError('duplicate cold read identity')
        identities.add(identity)
        prefix=rf'\bderp-local dispatch cpp={read["cpp"]} generation={read["generation"]} key={read["key"]} '
        tail=serial[read['offset']:]
        headers=list(re.finditer(prefix+r'headers=(\d+)(?=\s|$)',tail));finishes=list(re.finditer(prefix+r'finish=(\d+)(?=\s|$)',tail))
        if len(headers)>1 or len(finishes)>1:raise ValueError('duplicate cold read response')
        if finishes and(not headers or finishes[0].start()<=headers[0].end()):raise ValueError('cold read response order differs')
        if headers and finishes and headers[0][1]=='200'and finishes[0][1]=='0':completed.append((read['offset']+finishes[0].end(),read))
    if not completed or not native.ready_for_view(serial,view):return None
    finish,read=min(completed,key=lambda item:item[0])
    return {'view':view,'app':app,'closed':closed,'path':path,'generation':2,'admission_offset':admitted.start(),'admission_end':admitted.end(),'old_node':old_node,'new_node':_positive(focus[1][1]),'focus_old_offset':focus[0].start(),'focus_new_offset':focus[1].start(),'focus_end':focus[1].end(),'read':read,'read_finish_end':finish}

def current_body(frame,serial,view,shell,*,after=0):
    matches=[m for m in shell.PATTERN.finditer(serial)if m[1]=='body'and int(m[2])==view]
    if not matches or matches[-1].start()<after:return False
    proof=shell.proofs(matches[-1][0])[0];_,source,count,nonuniform,regions=proof
    return geometry.body_matches(frame,source,count,nonuniform,regions,shell)

def review_record(raw,expected,digest,body=None):
    import json
    def closed(pairs):
        value={}
        for key,item in pairs:
            if key in value:raise ValueError('duplicate review field')
            value[key]=item
        return value
    record=json.loads(raw,object_pairs_hook=closed);keys=set(expected)|{'sha256'}|({'input_point','dialog_bounds'}if body else set())
    if set(record)!=keys or record['sha256']!=digest or any(record[key]!=value for key,value in expected.items()):raise ValueError('fresh rendered file review differs')
    if body:
        point=record['input_point'];bounds=record['dialog_bounds'];x,y,w,h=body
        if not isinstance(point,list)or len(point)!=2 or not isinstance(bounds,list)or len(bounds)!=4 or any(type(v)is not int for v in point+bounds):raise ValueError('integer rendered dialog geometry required')
        dx,dy,dw,dh=bounds;expected_width=min(448,w-32) # RenameDialog sm:max-w-md; Shadcn fixed centered dialog.
        if abs(dw-expected_width)>2 or not 0<dh<=h-32 or abs(dx+dw/2-(x+w/2))>2 or abs(dy+dh/2-(y+h/2))>2 or not(dx+16<=point[0]<dx+dw-16 and dy+16<=point[1]<dy+dh-16):raise ValueError('reviewed input outside source-authenticated centered Rename dialog')
    return record

def fresh_observation(observation,frame,completed_ns):
    import hashlib
    started=observation.get('started_ns');finished=observation.get('finished_ns')
    return (type(started)is int and type(finished)is int and type(completed_ns)is int and 0<=completed_ns<started<=finished and observation.get('width')==frame[0]and observation.get('height')==frame[1]and observation.get('rgb_sha256')==hashlib.sha256(frame[2]).hexdigest())

def bounded_deadline(now, seconds, total=None):
    """A stage can shorten, never renew, a sealed workflow deadline."""
    return min(now+seconds,total)if total is not None else now+seconds

_FOCUS_POINTER=re.compile(r'\binput-dispatch command=ViewPointer \{ window: (?P<window>None|Some\(WindowId\(NodeId\(\d+\)\)\)), kind: (?P<kind>\d+), x: (?P<x>-?\d+), y: (?P<y>-?\d+), button: (?P<button>\d+), buttons: (?P<buttons>\d+), modifiers: (?P<modifiers>\d+), dx: (?P<dx>-?\d+), dy: (?P<dy>-?\d+) \} result=(?P<result>[^\r\n]+)')
_FOCUS_APPLIED=re.compile(r'\binput-dispatch command=ViewFocus \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), active: true \} result=([^\r\n]+)')
def library_focus_completion(serial,point,*,after):
    point=geometry.safe_library_focus_point(point);tail=serial[after:];pointers=list(_FOCUS_POINTER.finditer(tail));buttons=[m for m in pointers if int(m['kind'])in (0,1)]
    if len(buttons)>2 or any(int(m['kind'])not in (0,1,2,3)or(int(m['kind'])in (2,3)and int(m['buttons']))for m in pointers):raise ValueError('duplicate/double/drag input during planned focus')
    for index,match in enumerate(buttons):
        expected=index
        if match['window']!='None' or(int(match['x']),int(match['y']))!=point or int(match['kind'])!=expected or int(match['button'])!=1 or int(match['buttons'])!=(1 if index==0 else 0)or any(int(match[name])for name in ('modifiers','dx','dy'))or match['result']!='Ok(Completed)':raise ValueError('owned shell chrome press/release differs')
    focus=list(_FOCUS_APPLIED.finditer(tail))
    if len(focus)>1:raise ValueError('duplicate/ambiguous native focus completion')
    if focus and(not buttons or focus[0].start()<=buttons[0].end()or focus[0][2]!='Ok(Completed)'):raise ValueError('native focus order/status differs')
    if len(buttons)!=2 or len(focus)!=1:return None
    down,up=buttons;applied=focus[0];node=_positive(applied[1])
    return {'owner':'attached-shell-2','target_view':3,'point':list(point),'window_node':node,'pointer_down_offset':after+down.start(),'pointer_release_offset':after+up.start(),'pointer_release_end':after+up.end(),'focus_offset':after+applied.start(),'focus_end':after+applied.end()}

_CONTROL=re.compile(r'\binput-dispatch command=ViewKey \{ window: Some\(WindowId\(NodeId\((\d+)\)\)\), key: LeftControl, state: (Pressed|Released), modifiers: (\d+) \} result=([^\r\n]+)')
def selection_control(serial,view,token,down,*,after):
    tail=serial[after:];adopt=list(re.finditer(rf'\bShell input adopted view={view} token={token} key=17 label=0 down={int(down)}(?=\r?\n|$)',tail));complete=list(re.finditer(rf'\bShell input completed view={view} token={token} status=(\d+)(?=\r?\n|$)',tail))
    if len(adopt)!=1 or len(complete)!=1 or complete[0][1]!='0' or complete[0].start()<=adopt[0].end():raise ValueError('unique same-view control adoption/completion required')
    commands=list(_CONTROL.finditer(tail,adopt[0].end(),complete[0].start()))
    if len(commands)!=1 or commands[0][2]!=('Pressed'if down else'Released')or int(commands[0][3])!=(SYSTEM_CTRL if down else 0)or commands[0][4]!='Ok(Completed)':raise ValueError('actual control target/modifier dispatch differs')
    return {'view':view,'token':token,'window_node':_positive(commands[0][1]),'down':down,'adopt_offset':after+adopt[0].start(),'dispatch_offset':after+commands[0].start(),'complete_end':after+complete[0].end()}

def selection_unchanged(serial,*,after):
    tail=serial[after:]
    if re.search(r'\binput-dispatch command=ViewFocus\b',tail)or _LAUNCH.search(tail):raise ValueError('selection focus/new-view changed')

def selection_pointer(serial,node,point,*,after):
    selection_unchanged(serial,after=after);tail=serial[after:];packets=list(_FOCUS_POINTER.finditer(tail));buttons=[m for m in packets if int(m['kind'])in(0,1)]
    if len(buttons)>2 or any(int(m['kind'])not in(0,1,2,3)or(int(m['kind'])in(2,3)and int(m['buttons']))for m in packets):raise ValueError('duplicate/drag selection pointer')
    if any(m[2]=='Released'for m in _CONTROL.finditer(tail)):raise ValueError('control released before pointer completion')
    for index,m in enumerate(buttons):
        if m['window']!=f'Some(WindowId(NodeId({node})))'or(int(m['x']),int(m['y']))!=tuple(point)or int(m['kind'])!=index or int(m['button'])!=1 or int(m['buttons'])!=(1 if index==0 else 0)or int(m['modifiers'])!=BROWSER_POINTER_CTRL or int(m['dx'])or int(m['dy'])or m['result']!='Ok(Completed)':raise ValueError('same-target modified row press/release differs')
    if len(buttons)!=2:return None
    return {'window_node':node,'point':list(point),'down_offset':after+buttons[0].start(),'release_offset':after+buttons[1].start(),'release_end':after+buttons[1].end()}

def selection_park(serial,node,*,after):
    selection_unchanged(serial,after=after);packets=list(_FOCUS_POINTER.finditer(serial[after:]));moves=[m for m in packets if int(m['kind'])==2]
    if len(packets)>1 or any(int(m['kind'])!=2 for m in packets):raise ValueError('extra pointer event during planned park')
    if not moves:return None
    m=moves[0]
    if m['window']!=f'Some(WindowId(NodeId({node})))'or(int(m['x']),int(m['y']))!=(360,18)or int(m['modifiers'])!=BROWSER_POINTER_UNMODIFIED or any(int(m[n])for n in('button','buttons','dx','dy'))or m['result']!='Ok(Completed)':raise ValueError('owned zero-button toolbar park differs')
    return {'window_node':node,'point':[408,142],'move_offset':after+m.start(),'move_end':after+m.end()}

POST_RENAME_REVIEW={'role':'post-rename-normal','directory':'','rows':['CopyTarget','MoveTarget','Source','arm-colors.png','arm-tone.wav','renamed.txt'],'present':'renamed.txt','absent':'arm-notes.txt','normal_listing':True}
def _mutation_finish(serial,request):
    prefix=rf'\bderp-local dispatch cpp={request["cpp"]} generation={request["generation"]} key={request["key"]} '
    headers=list(re.finditer(prefix+r'headers=(\d+)(?=\s|$)',serial[request['offset']:]))
    finishes=list(re.finditer(prefix+r'finish=(\d+)(?=\s|$)',serial[request['offset']:]))
    if len(headers)>1 or len(finishes)>1:raise ValueError('duplicate native mutation response')
    if headers and headers[0][1]!='200':raise ValueError('native mutation/readback failed')
    if finishes and(not headers or finishes[0][1]!='0' or finishes[0].start()<=headers[0].end()):raise ValueError('native mutation/readback finish differs')
    return request['offset']+finishes[0].end()if headers and finishes else None

def rename_responses(serial,after,receipt):
    posts=[row for row in receipt.requests(serial,'POST','/api/files/rename')if row['offset']>=after]
    if len(posts)>1:raise ValueError('duplicate rename submission')
    if not posts:return None
    post=posts[0]
    if post['generation']!=2:raise ValueError('rename connection generation differs')
    post_end=_mutation_finish(serial,post)
    if post_end is None:return None
    reads=[row for row in receipt.requests(serial,'GET','/api/files?virtual_browser=true&dir=&offset=0')if row['offset']>post_end]
    read=reads[0]if reads else None;read_end=None
    if read:
        if read['generation']!=post['generation']or read['cpp']<=post['cpp']or read['key']<=post['key']:raise ValueError('fresh native rename readback ownership differs')
        read_end=_mutation_finish(serial,read)
    return {'post':post,'post_finish_end':post_end,'get':read if read_end is not None else None,'get_finish_end':read_end}

def focus_library(c,dismiss_after,baseline):
    """One planned safe title click; normal-row focused admission stays strict.

    ViewPointer Completed acknowledges native enqueue/release ownership. Actual
    ViewFocus Completed plus a later focused raster proves applied activation;
    this does not invent an application key or DOM mouse-up completion token.
    """
    if 'library_focus'in c['result']:raise ValueError('planned Library focus cannot be retried')
    record={'phase':'precondition','target_view':3,'dismiss_after':dismiss_after,'baseline_hex':baseline.hex()};c['result']['library_focus']=record
    def save():(c['out']/'library-focus.json').write_text(json.dumps(record,indent=2)+'\n')
    save();point=None;dismiss_token=None
    def ready(frame,serial):
        nonlocal point,dismiss_token
        dismiss_token=c['receipt'].key_completed(serial,2,'esc',False,after=dismiss_after)
        if dismiss_token is None or type(c['last_completed'].get(2))is not int or c['last_completed'][2]<=0 or not c['display_ready'](frame,serial)or not fresh_observation(c['observation'],frame,c['last_completed'].get(2,0))or not c['receipt'].popup_ready(frame,serial,None,dismiss_after,c['shell']):return False
        try:point=c['geometry'].inactive_library_focus_point(frame,serial,3,c['shell'],c['receipt'],baseline);return True
        except ValueError:return False
    c['wait']('library-focus-precondition',ready);point=geometry.safe_library_focus_point(point);pre=c['stages']['library-focus-precondition'];after=c['anchor']('library-focus');sent=time.monotonic_ns();record.update(phase='click-attempt',point=list(point),pre_capture=pre['capture'],pre_serial_end=pre['serial_end'],dismiss_key_token=dismiss_token,dismiss_completion_seen_ns=c['last_completed'][2],after=after,sent_ns=sent);save();c['click'](*point);seen=None;owned=None
    def completed(frame,serial):
        nonlocal seen,owned
        current=library_focus_completion(serial,point,after=after)
        if current is None:return False
        if seen is None:seen=time.monotonic_ns();owned=current;record.update(phase='completion-observed',receipt=owned,completion_seen_ns=seen);save();return False
        if current!=owned:raise ValueError('planned focus receipt changed/duplicated')
        if not fresh_observation(c['observation'],frame,max(sent,seen)):return False
        if not c['geometry'].normal(frame,serial,3,c['shell'],c['receipt'],baseline,6,c['rows']):return False
        overlay=c['receipt']._latest_overlay(frame,serial,c['shell'])
        return overlay is not None and overlay[0]>=after
    c['wait']('library-focus-complete',completed);stage=c['stages']['library-focus-complete'];record.update(phase='complete',capture=stage['capture'],serial_end=stage['serial_end']);save();return record

class Driver:
    def __init__(self,context):
        self.c=context;self.root=3;self.foreground=3;self.roots=[3];self.counter=0;self.renamed=False;self.records=[];self.backgrounds={};self.observed_after={};self.locations={3:""}
        import time
        self.observed_after[3]=time.monotonic_ns()
    def stage(self,name):
        self.counter+=1;return f'native-files-{self.counter:02}-{name}'
    def body(self,serial,view):
        return self.c['native'].body_region_bounds(next(p[4]for p in reversed(self.c['shell'].proofs(serial))if p[0]==view))
    def loaded(self,frame,serial,view):
        if not self.c['loaded'](frame,serial,view)or not current_body(frame,serial,view,self.c['shell']):return False
        if view<3:return True # Primary browser survival has no native app chrome.
        try:return self.c['geometry'].body(frame,serial,view,self.c['shell'],self.c['receipt'])is not None
        except ValueError:return False
    def review(self,name,expected,*,point=False,normal_names=None):
        import json,time
        c=self.c;out=c['out'];deadline=bounded_deadline(time.monotonic(),60,c['deadline']);sequence=0;checkpoint=out/(name+'-checkpoint.json');reviewed=out/(name+'-reviewed.json');refresh=out/(name+'-refresh.json')
        while True:
            if not c['alive']()or time.monotonic()>=deadline:raise TimeoutError('rendered review '+name)
            capture=f'{name}-inspection-{sequence:02}.ppm';frame=c['capture'](capture);serial=c['text']()
            if not self.loaded(frame,serial,self.foreground):raise ValueError('review capture is not the current native view')
            if normal_names is not None and not self.observed_rows(frame,serial,self.foreground,len(normal_names)):raise ValueError('normal listing review is stale/modal/unfocused')
            digest=c['inputs'].sha(out/capture);checkpoint.write_text(json.dumps({'capture':capture,'sha256':digest,'expected':{**expected,'capture':capture,'inspection_sequence':sequence},'view':self.foreground,'serial_end':len(serial),'point_required':point},indent=2)+'\n')
            while not reviewed.exists()and not refresh.exists():
                if not c['alive']()or time.monotonic()>deadline:raise TimeoutError('rendered review '+name)
                time.sleep(.1)
            if not c['alive']()or time.monotonic()>=deadline:raise TimeoutError('rendered review '+name)
            if reviewed.exists():
                record=review_record(reviewed.read_text(),{**expected,'capture':capture,'inspection_sequence':sequence},digest,self.body(serial,self.foreground)if point else None);self.records.append({'review':name,'capture':capture,'sha256':digest,'view':self.foreground,'serial_end':len(serial),'body':list(self.body(serial,self.foreground)),'record':record});return record
            # A refresh is observation through the SAME QMP peer, never replayed
            # input or a restarted stage/VM. Every capture remains retained.
            request=json.loads(refresh.read_text())
            if request!={'sha256':digest,'capture':capture,'inspection_sequence':sequence}:raise ValueError('stale inspection refresh')
            refresh.rename(out/f'{name}-refresh-{sequence:02}.json');sequence+=1
    def background(self,frame,body):return geometry.background(frame,body)
    def normal_rows(self,frame,serial,view,count):
        if not self.loaded(frame,serial,view):return False
        return self.c['geometry'].normal(frame,serial,view,self.c['shell'],self.c['receipt'],self.backgrounds.get(view),count,self.c['rows'])
    def observed_rows(self,frame,serial,view,count):
        c=self.c;completed=max(c['last_completed'].get(view,0),self.observed_after.get(view,0))
        if not fresh_observation(c['observation'],frame,completed):return False
        return self.normal_rows(frame,serial,view,count)
    def rows_wait(self,name,view,count,extra=None):
        import json
        c=self.c;frame=c['wait'](name,lambda f,s:self.observed_rows(f,s,view,count)and(extra(f,s)if extra else True));stage=c['stages'][name]
        entries=c['result'].setdefault('native_row_observations',[]);entries.append({'stage':name,'view':view,'count':count,'capture':stage['capture'],'serial_end':stage['serial_end'],'completed_ns':max(c['last_completed'].get(view,0),self.observed_after.get(view,0))})
        (c['out']/'native-rows.json').write_text(json.dumps(entries,indent=2)+'\n');return frame
    def visible_rows(self,frame,serial,view,count):
        if not self.loaded(frame,serial,view):return False
        try:return len(self.c['rows'](frame,self.body(serial,view)))==count
        except ValueError:return False
    def after_response(self,name,view,path,after,*,method='GET',extra=None,select_response=None):
        import time
        c=self.c;seen=None;boundary=None
        def ready(frame,serial):
            nonlocal seen,boundary
            response=select_response(serial)if select_response is not None else c['receipt'].response(serial,method,path,after=after)
            if not response:return False
            if seen is None:seen=time.monotonic_ns();self.observed_after[view]=seen;boundary=response;return False
            if response!=boundary:raise ValueError('response ownership changed while observing')
            accepted=fresh_observation(c['observation'],frame,max(seen,c['last_completed'].get(view,0)))and self.loaded(frame,serial,view)and(extra(frame,serial)if extra else True)
            if accepted:
                import json
                entries=c['result'].setdefault('native_observation_boundaries',[]);entries.append({'stage':name,'view':view,'method':method,'path':path,'after':after,'receipt':boundary,'seen_ns':seen,'capture':c['observation']['capture'],'serial_end':len(serial)})
                (c['out']/'native-boundaries.json').write_text(json.dumps(entries,indent=2)+'\n')
            return accepted
        return c['wait'](name,ready,45)
    def rename_ready(self,after):
        c=self.c
        if 'rename_readiness'in c['result']:raise ValueError('rename readiness cannot be retried')
        record={'phase':'waiting','view':self.root,'source':'arm-notes.txt','destination':'renamed.txt','after':after};c['result']['rename_readiness']=record
        def save():(c['out']/'rename-readiness.json').write_text(json.dumps(record,indent=2)+'\n')
        def pair(serial):return rename_responses(serial,after,c['receipt'])
        save();post_stage=self.stage('rename-post-observed');self.after_response(post_stage,self.root,'/api/files/rename',after,method='POST',select_response=lambda s:(value['post']if(value:=pair(s))else None));post=c['result']['native_observation_boundaries'][-1];value=pair(c['text']());record.update(post=post,post_finish_end=value['post_finish_end']);save();self.renamed=True;names=self.names('')
        normal_stage=self.stage('rename-normal');self.after_response(normal_stage,self.root,'/api/files?virtual_browser=true&dir=&offset=0',value['post_finish_end'],extra=lambda f,s:self.normal_rows(f,s,self.root,len(names)),select_response=lambda s:(value['get']if(value:=pair(s))else None));read=c['result']['native_observation_boundaries'][-1];value=pair(c['text']());record.update(get=read,get_finish_end=value['get_finish_end']);save()
        self.review(self.stage('post-rename-normal'),POST_RENAME_REVIEW,normal_names=names);record.update(phase='complete',review=dict(self.records[-1]),ready_ns=time.monotonic_ns());save();return record
    def dismiss(self,view,names):
        c=self.c;before=c['capture'](self.stage('before-dismiss')+'.ppm');body=self.body(c['text'](),view);was_modal=self.background(before,body)[:6]!=self.backgrounds[view][:6];after=c['anchor'](self.stage('dismiss'));c['tap']('esc',view=view)
        def changed(frame):
            width=frame[0];x,y,w,h=map(int,body);return b''.join(frame[2][(py*width+x)*3:(py*width+x+w)*3]for py in range(y,y+h))
        prior=changed(before)
        # Selection clearing can change pixels outside the coarse proof samples;
        # retain the latest matching owner proof then require fresh body pixels.
        # A real backdrop dismissal additionally requires a fresh body proof.
        self.rows_wait(self.stage('dismissed-listing'),view,len(names),lambda f,s:current_body(f,s,view,c['shell'],after=after if was_modal else 0)and changed(f)!=prior)
    def names(self,directory):
        if directory=='':return ['CopyTarget','MoveTarget','Source','arm-colors.png','arm-tone.wav','renamed.txt']if self.renamed else ['CopyTarget','MoveTarget','Source','arm-colors.png','arm-notes.txt','arm-tone.wav']
        if directory=='CopyTarget':return ['Source','keep.txt']
        if directory=='MoveTarget':return ['keep.txt']
        return ['payload.txt']
    def row(self,view,names,name):
        c=self.c
        if names.count(name)!=1:raise ValueError('unambiguous native fixture row required')
        frame=self.rows_wait(self.stage('rows'),view,len(names));x,y,w,h=self.body(c['text'](),view);centers=c['rows'](frame,(x,y,w,h));return x+min(160,w//2),round(centers[names.index(name)])
    def select(self,view,names,name):
        c=self.c;records=c['result'].setdefault('native_selections',[]);expected=[(3,'','arm-notes.txt'),(self.roots[1]if len(self.roots)>1 else None,'','Source'),(self.roots[1]if len(self.roots)>1 else None,'CopyTarget','Source')]
        if len(records)>=3 or(view,self.locations.get(view),name)!=expected[len(records)]:raise ValueError('unexpected/retried modified selection')
        record={'phase':'precondition','view':view,'directory':self.locations[view],'name':name,'names':list(names),'index':names.index(name)};records.append(record)
        def save():(c['out']/'native-selections.json').write_text(json.dumps(records,indent=2)+'\n')
        save();point=self.row(view,names,name);row_stage=list(c['stages'])[-1];record.update(row_stage=row_stage,point=list(point));down=c['anchor'](self.stage('select-control-down'));c['press']('ctrl',True,view);s=c['text']();token=c['receipt'].key_completed(s,view,'ctrl',True,after=down);control=selection_control(s,view,token,True,after=down);node=control['window_node'];after=c['anchor'](self.stage('select-pointer'));record.update(phase='pointer-attempt',down_after=down,control_down=control,pointer_after=after,pointer_sent_ns=time.monotonic_ns());save();record['click_qmp_ids']=c['click'](*point);save();owned=None;seen=None
        def delivered(frame,serial):
            nonlocal owned,seen
            current=selection_pointer(serial,node,(point[0]-geometry.BODY[0],point[1]-geometry.BODY[1]),after=after)
            if current is None:return False
            owned=current;seen=time.monotonic_ns();return True
        pointer_stage=self.stage('select-pointer-complete');c['wait'](pointer_stage,delivered);record.update(phase='pointer-complete',pointer=owned,pointer_seen_ns=seen,pointer_stage=pointer_stage);save()
        # No finally/rescue release: pointer failure while Ctrl-held stops input.
        up=c['anchor'](self.stage('select-control-up'));c['press']('ctrl',False,view);s=c['text']();control_up=selection_control(s,view,c['receipt'].key_completed(s,view,'ctrl',False,after=up),False,after=up);selection_unchanged(s,after=after)
        if control_up['window_node']!=node or control_up['adopt_offset']<owned['release_end']:raise ValueError('selection control release target/order differs')
        record.update(control_up=control_up,up_after=up,up_seen_ns=c['last_completed'][view]);ready=self.stage('select-park-ready-rows');frame=self.rows_wait(ready,view,len(names));park=c['geometry'].selection_park_point(frame,c['text'](),view,c['shell'],c['receipt'],self.backgrounds[view],names,c['rows']);park_after=c['anchor'](self.stage('select-park'));record.update(phase='park-attempt',park_ready_stage=ready,park_point=list(park),park_after=park_after,park_sent_ns=time.monotonic_ns());save();record['park_qmp_id']=c['point'](*park);save();parked=None;park_seen=None
        def moved(frame,serial):
            nonlocal parked,park_seen
            current=selection_park(serial,node,after=park_after)
            if current is None:return False
            parked=current;park_seen=time.monotonic_ns();return True
        park_stage=self.stage('select-park-complete');c['wait'](park_stage,moved);record.update(park=parked,park_seen_ns=park_seen,park_stage=park_stage);self.observed_after[view]=park_seen
        selected=self.stage('selected-rows');self.rows_wait(selected,view,len(names),lambda f,s:c['geometry'].selected(f,s,view,c['shell'],c['receipt'],self.backgrounds[view],names,record['index'],c['rows']));selection_unchanged(c['text'](),after=after);record.update(phase='complete',selected_stage=selected);save()
    def navigate(self,view,names,name,path):
        from urllib.parse import quote
        c=self.c;point=self.row(view,names,name);after=c['anchor'](self.stage('navigate'));c['click'](*point)
        self.after_response(self.stage('directory'),view,f'/api/files?virtual_browser=true&dir={quote(path,safe="")}&offset=0',after);self.locations[view]=path;self.foreground=view
    def launch_chord(self,action,after,path,*,closed=None):
        c=self.c;records=c['result'].setdefault('native_launch_handoffs',[])
        if any(r['action']==action or r.get('phase')!='complete'for r in records):raise ValueError('launch handoff cannot be retried after input/failure')
        launch_precondition(c['text']()[:after],self.foreground,closed,c['receipt'])
        codes=['ctrl','shift','t']if closed is not None else['ctrl','n'];masks=[4,5,5]if closed is not None else[4,4];record={'phase':'downs','action':action,'after':after,'old_view':self.foreground,'path':path,'closed':closed,'downs':[],'releases':[]};records.append(record)
        def save():(c['out']/'native-launch-handoffs.json').write_text(json.dumps(records,indent=2)+'\n')
        save();node=None
        for code,mask in zip(codes,masks):
            edge=c['press'](code,True,self.foreground);binding=launch_key(c['text'](),edge,mask,node=node);node=binding['window_node'];record['downs'].append({'physical':edge,'binding':binding});save()
        trigger=record['downs'][-1]['binding'];prefix=c['text']()[after:trigger['dispatch_end']]
        if _LAUNCH.search(prefix)or re.search(r'\binput-dispatch command=ViewFocus\b',prefix):raise ValueError('focus/admission changed before launch trigger')
        record.update(phase='held-awaiting-new-owner',old_node=node);save();owned=None;seen=None
        def ready(frame,serial):
            nonlocal owned,seen
            current=launch_handoff(serial,after,trigger,node,path,closed,c['receipt'],c['native'])
            if current is None:return False
            if owned is None:owned=current;seen=time.monotonic_ns();return False
            if current!=owned:raise ValueError('launch ownership changed during observation')
            return fresh_observation(c['observation'],frame,seen)and self.loaded(frame,serial,owned['view'])and current_body(frame,serial,owned['view'],c['shell'],after=owned['admission_end'])and(closed is not None or self.visible_rows(frame,serial,owned['view'],6))
        stage=self.stage('launch-new-owner');frame=c['wait'](stage,ready,45);record.update(phase='releases',handoff=owned,seen_ns=seen,stage=stage,capture=c['stages'][stage]['capture'],serial_end=c['stages'][stage]['serial_end']);save()
        # Only the actually admitted/current-focus view owns these existing
        # reverse edges. No finally/rescue release if the held stage fails.
        self.foreground=owned['view'];self.observed_after[self.foreground]=seen
        for code,mask in zip(reversed(codes),[5,4,0]if closed is not None else[4,0]):
            edge=c['press'](code,False,self.foreground);serial=c['text']();binding=launch_key(serial,edge,mask,node=owned['new_node'])
            if re.search(r'\binput-dispatch command=ViewFocus\b',serial[owned['focus_end']:])or _LAUNCH.search(serial[owned['admission_end']:]):raise ValueError('launch release owner changed')
            record['releases'].append({'physical':edge,'binding':binding});save()
        record.update(phase='complete',completed_ns=time.monotonic_ns(),completed_serial_end=len(c['text']()));save();return owned['view'],frame
    def root_view(self):
        c=self.c;action=self.stage('new-root');after=c['anchor'](action);path='/api/files?virtual_browser=true&dir=&offset=0';view,_=self.launch_chord(action,after,path)
        frame=self.after_response(self.stage('root-observed'),view,path,after,extra=lambda f,s:self.visible_rows(f,s,view,6));self.locations[view]='';self.roots.append(view);self.backgrounds[view]=self.background(frame,self.body(c['text'](),view));return view
    def close(self,view,fallback):
        c=self.c;x,y,w,h=self.body(c['text'](),view);c['click'](x+w-18,y-18)
        c['wait'](self.stage(f'retired-{view}'),lambda f,s:c['receipt'].retired(s,view)and self.loaded(f,s,fallback),35);self.foreground=fallback
    def open_text(self,view,names,name,path,label,expected_crop=None):
        from urllib.parse import quote
        c=self.c;point=self.row(view,names,name);after=c['anchor'](self.stage('open-text'));c['click'](*point)
        c['wait'](self.stage('text'),lambda f,s:(fresh:=launch(s,after))and c['native'].ready_for_view(s,fresh)and c['receipt'].response(s,'GET','/api/files/text?path='+quote(path,safe=''),after=after)and self.loaded(f,s,fresh),45)
        fresh=launch(c['text'](),after);self.foreground=fresh;self.review(self.stage('text-content'),{'path':path,'readable_text':label});frame=c['parse']((c['out']/record_path(self.records[-1])).read_bytes())
        if expected_crop is not None:frame=c['wait'](self.stage('cold-glyph-match'),lambda f,s:self.loaded(f,s,fresh)and c['crop'](f)==expected_crop)
        return fresh,c['crop'](frame)
    def reopen(self,closed,path,expected_crop,label):
        from urllib.parse import quote
        c=self.c
        if closed==5 and path=='renamed.txt':
            barrier=c['result'].get('rename_readiness')
            if not barrier or(barrier.get('phase'),barrier.get('view'),barrier.get('source'),barrier.get('destination'))!=('complete',self.foreground,'arm-notes.txt','renamed.txt')or self.foreground!=self.root or'reopen_after'in barrier:raise ValueError('normal renamed listing barrier required before first history reopen')
        name=self.stage('reopen');after=c['anchor'](name)
        if closed==5 and path=='renamed.txt':barrier.update(reopen_action=name,reopen_after=after);(c['out']/'rename-readiness.json').write_text(json.dumps(barrier,indent=2)+'\n')
        fresh,_=self.launch_chord(name,after,'/api/files/text?path='+quote(path,safe=''),closed=closed)
        c['wait'](self.stage('reopened'),lambda f,s:self.loaded(f,s,fresh)and fresh_observation(c['observation'],f,c['last_completed'][fresh])and c['crop'](f)==expected_crop,45)
        self.review(self.stage('reopened-content'),{'path':path,'readable_text':label});return self.foreground
    def paste(self,view,cut):
        c=self.c;after=c['anchor'](self.stage('paste'));c['chord']('ctrl','v',view=view)
        c['wait'](self.stage('transfer'),lambda f,s:transfer(s,view,cut,after=after)and self.loaded(f,s,view),45);record=transfer(c['text'](),view,cut,after=after);record['after']=after;self.records.append({'transfer':record});self.dismiss(view,['Source','keep.txt'])
    def run(self,closed_text,saved_crop):
        c=self.c;root=self.root;c['wait'](self.stage('root-listing-ready'),lambda f,s:self.visible_rows(f,s,root,6)and fresh_observation(c['observation'],f,self.observed_after[root]));self.review(self.stage('root-order'),{'rows':self.names(''),'normal_listing':True});self.backgrounds[root]=self.background(c['parse']((c['out']/self.records[-1]['capture']).read_bytes()),self.records[-1]['body'])
        self.select(root,self.names(''),'arm-notes.txt');after=c['anchor'](self.stage('rename'));c['tap']('f2',view=root)
        c['wait'](self.stage('rename-dialog'),lambda f,s:self.loaded(f,s,root)and current_body(f,s,root,c['shell'],after=after))
        record=self.review(self.stage('rename-input'),{'dialog':'Rename','input_name':'arm-notes.txt'},point=True);c['click'](*record['input_point']);c['chord']('ctrl','a',view=root)
        for char in 'renamed.txt':c['tap']('dot'if char=='.'else char,view=root)
        self.review(self.stage('rename-intent'),{'dialog':'Rename','input_name':'renamed.txt'});after=c['anchor'](self.stage('rename-submit'));c['tap']('ret',view=root)
        self.rename_ready(after)
        fresh=self.reopen(closed_text,'renamed.txt',saved_crop,'native saved 71');original=c['capture'](self.stage('rename-original')+'.ppm');c['click'](180,184);c['chord']('ctrl','a',view=fresh)
        for char in 'native rename 74':c['tap']('spc'if char==' 'else char,view=fresh)
        after=c['anchor'](self.stage('rename-save'));c['chord']('ctrl','s',view=fresh);frame=c['wait'](self.stage('rename-saved'),lambda f,s:c['receipt'].response(s,'POST','/api/files/edit',after=after)and self.loaded(f,s,fresh)and c['crop'](f)!=c['crop'](original));c['click'](400,141);self.review(self.stage('rename-saved-content'),{'path':'renamed.txt','readable_text':'native rename 74','editor_caret_visible':False});saved=c['crop'](c['parse']((c['out']/self.records[-1]['capture']).read_bytes()));self.close(fresh,root);fresh=self.reopen(fresh,'renamed.txt',saved,'native rename 74');self.close(fresh,root)
        self.navigate(root,self.names(''),'Source','Source');source,source_crop=self.open_text(root,['payload.txt'],'payload.txt','Source/payload.txt','Native file job 73');self.close(source,root)
        copy=self.root_view();self.select(copy,self.names(''),'Source');c['chord']('ctrl','c',view=copy);self.dismiss(copy,self.names(''));self.navigate(copy,self.names(''),'CopyTarget','CopyTarget');self.paste(copy,False)
        self.navigate(copy,['Source','keep.txt'],'Source','CopyTarget/Source');copied,copied_crop=self.open_text(copy,['payload.txt'],'payload.txt','CopyTarget/Source/payload.txt','Native file job 73',source_crop)
        if copied_crop!=source_crop:raise ValueError('cold native copy glyphs differ from original source')
        self.close(copied,copy);after=c['anchor'](self.stage('copy-parent'));c['chord']('alt','up',view=copy);self.after_response(self.stage('copy-parent-ready'),copy,'/api/files?virtual_browser=true&dir=CopyTarget&offset=0',after);self.locations[copy]='CopyTarget';self.select(copy,['Source','keep.txt'],'Source');c['chord']('ctrl','x',view=copy);self.dismiss(copy,['Source','keep.txt'])
        moved=self.root_view();self.navigate(moved,self.names(''),'MoveTarget','MoveTarget');self.paste(moved,True);fresh=self.reopen(copied,'MoveTarget/Source/payload.txt',source_crop,'Native file job 73');self.close(fresh,moved)
        original=self.root_view();self.navigate(original,self.names(''),'Source','Source');source,again=self.open_text(original,['payload.txt'],'payload.txt','Source/payload.txt','Native file job 73',source_crop)
        if again!=source_crop:raise ValueError('original native source changed after copy/move')
        self.close(source,original);check=self.root_view();self.navigate(check,self.names(''),'CopyTarget','CopyTarget');self.row(check,['keep.txt'],'keep.txt');self.review(self.stage('copy-removed'),{'directory':'CopyTarget','rows':['keep.txt']})
        final=self.root_view();c['result']['native_file_operations']={'complete':True,'records':self.records,'roots':self.roots};return final
    def retire_all(self):
        for index in range(len(self.roots)-1,-1,-1):self.close(self.roots[index],self.roots[index-1]if index else 1)
        self.c['result']['native_file_operations']['all_roots_retired']=True

def record_path(record):return record['capture']

# These helpers manage only the Popen objects created by the harness. They never
# search for or signal personal/unrelated processes.
def cleanup_owned(children):
    import subprocess
    records=[]
    for name,process in children:
        if process is None:continue
        record={'name':name,'pid':process.pid,'terminate':False,'kill':False}
        try:
            if process.poll()is None:
                record['terminate']=True;process.terminate()
                try:process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    record['termination_timeout']=True;record['kill']=True;process.kill();process.wait(timeout=10)
            record['exit']=process.poll()
        except Exception as error:record['error']=repr(error)
        records.append(record)
    return records

from contextlib import contextmanager
@contextmanager
def failure_diagnostics(out,get_call):
    try:yield
    except BaseException as error:
        import json
        record={'error':repr(error)}
        try:
            call=get_call();record['status']=call('query-status');record['registers']=call('human-monitor-command',{'command-line':'info registers'})
        except Exception as diagnostic_error:record['diagnostic_error']=repr(diagnostic_error)
        (out/'failure.json').write_text(json.dumps(record,indent=2)+'\n')
        raise
