"""Actual local request receipts; pixels and physical input remain independent."""
import re

def requests(serial,method,path):
    pattern=r'\bderp-local admission cpp=(\d+) generation=([1-9]\d*) method='+re.escape(method)+r' path='+re.escape(path)+r' key=Key \{ generation: ConnectionGeneration\(([1-9]\d*)\), id: ([1-9]\d*) \}'
    result=[]
    for found in re.finditer(pattern,serial):
        if found[2]!=found[3]:raise ValueError('local request/key generation differs')
        result.append({'cpp':int(found[1]),'generation':int(found[2]),'key':int(found[4]),'offset':found.start()})
    return result

def response(serial,method,path,*,after=0,status=200,finished=True):
    for request in requests(serial,method,path):
        if request['offset']<after:continue
        tail=serial[request['offset']:];cpp=request['cpp'];generation=request['generation'];key=request['key']
        prefix=rf'\bderp-local dispatch cpp={cpp} generation={generation} key={key} '
        header=re.search(prefix+rf'headers={status}(?=\s|$)',tail)
        if header is None:continue
        if finished and not re.search(prefix+r'finish=0(?=\s|$)',tail[header.end():]):continue
        return request
    return None

def feed(serial,view):
    subscriptions=re.findall(rf'\bderp-feed subscribe view={view} channel=([1-9]\d*) subscription=([1-9]\d*)(?=\s|$)',serial)
    if len(subscriptions)!=1:return False
    channel=subscriptions[0][0]
    started=re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch=([1-9]\d*) kind=0(?=\s|$)',serial)
    if not started:return False
    if not re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch={subscriptions[0][1]} kind=2(?=\s|$)',serial[started.end():]):return False
    if re.search(rf'\bderp-feed delivery view={view} status=\d+ quarantined(?=\s|$)',serial):return False
    return response(serial,'GET','/api/events/stream',finished=False) is not None

def retired(serial,view):
    cursor=0
    for pattern in [rf'\bShell retirement cancel view={view}(?=\s|$)',rf'\bShell retirement collected view={view}(?=\s|$)',rf'\bShell retirement barrier view={view}(?=\s|$)',rf'\bderp-native closed view={view} result=Ok\(\(\)\)(?=\s|$)']:
        found=re.search(pattern,serial[cursor:])
        if not found:return False
        cursor+=found.end()
    return True

def no_external_api(log):
    return re.search(r'\b(?:GET|POST|HEAD) /(?:api(?:/|\?)|assets/|desktop(?:\s|/|\?))',log) is None

def key_completed(serial,view,code,down,*,after=0):
    """Only this exact adopted transition's token can satisfy physical pacing."""
    if len(code)==1 and code.isascii()and code.isalnum():key,label=ord(code.upper()),ord(code)
    elif code=='spc':key,label=32,32
    elif code in ('dot','minus'):key,label=0,{'dot':46,'minus':45}[code]
    elif code in ('ctrl','shift','esc','f2','ret','alt','up'):key,label={'ctrl':17,'shift':16,'esc':27,'f2':113,'ret':13,'alt':18,'up':38}[code],0
    else:raise ValueError('unsupported native text pacing key')
    tail=serial[after:];adopted=re.findall(rf'\bShell input adopted view={view} token=([1-9]\d*) key={key} label={label} down={int(down)}(?=\r?\n|$)',tail)
    if len(adopted)>1:raise ValueError('duplicate physical key adoption')
    if not adopted:return None
    token=int(adopted[0]);completed=re.findall(rf'\bShell input completed view={view} token={token} status=(\d+)(?=\r?\n|$)',tail)
    if len(completed)>1 or (completed and completed!=['0']):raise ValueError('failed or duplicate physical key completion')
    return token if completed else None

def _latest_overlay(frame,serial,shell):
    matches=[match for match in shell.PATTERN.finditer(serial)if match[1]=='overlay'and match[2]=='2']
    if not matches:return None
    match=matches[-1];proof=shell.proofs(match[0],'overlay')[0];identity,source,count,nonuniform,regions=proof
    if not nonuniform or count<64:return None
    width,height,pixels=frame
    if len(pixels)!=width*height*3:return None
    actual,samples=shell.fingerprint(pixels,width,height,regions)
    return (match.start(),regions)if actual==source and samples==count else None

def popup_ready(frame,serial,kind,after,shell,*,overlay_after=None):
    """Current ownership and latest raster, never a historical arbitrary popup.

    A same-geometry selection reuses its fresh Server-open ownership anchor but
    requires a new overlay after the selection action. UI region deduplication
    deliberately emits no repeated identical interactive-region batch.
    """
    if kind not in (None,'server','launcher'):raise ValueError('unknown native popup')
    batches=list(re.finditer(r'\bshell-regions count=(\d+)(?=\r?\n|$)',serial))
    if not batches:return False
    batch=batches[-1]
    if batch.start()<after:return False
    lines=list(re.finditer(r'\bshell-region x=(-?\d+) y=(-?\d+) width=(\d+) height=(\d+)(?=\r?\n|$)',serial[batch.end():]))
    if len(lines)!=int(batch[1]):return False
    interactive=[tuple(map(int,line.groups()))for line in lines]
    region_end=batch.end()+(lines[-1].end()if lines else 0)
    latest=_latest_overlay(frame,serial,shell)
    if latest is None:return False
    position,visible=latest
    if position<max(region_end,after if overlay_after is None else overlay_after):return False
    def expected(rect):
        x,y,width,height=rect
        return (x,y,width,height)==(14,53,340,594)if kind=='launcher'else(x,y,width)==(650,53,360)and height>250
    if kind is None:
        panel=(0,0,frame[0],40)
        if panel not in interactive or panel not in visible:return False
        return not any(40<=y<100 and height>80 and width>200 for x,y,width,height in (*interactive,*visible))
    owned=[rect for rect in interactive if expected(rect)];rendered=[rect for rect in visible if expected(rect)]
    return len(owned)==len(rendered)==1 and owned[0]==rendered[0]
