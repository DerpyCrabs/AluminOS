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
        tail=serial[request['offset']:];cpp=request['cpp']
        if not re.search(rf'\bbrowser-response id={cpp} headers={status}(?=\s|$)',tail):continue
        if finished and not re.search(rf'\bbrowser-response id={cpp} finish=0(?=\s|$)',tail):continue
        return request
    return None

def feed(serial,view):
    subscriptions=re.findall(rf'\bderp-feed subscribe view={view} channel=([1-9]\d*) subscription=([1-9]\d*)(?=\s|$)',serial)
    if len(subscriptions)!=1:return False
    channel=subscriptions[0][0]
    started=re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch=([1-9]\d*) kind=0(?=\s|$)',serial)
    if not started:return False
    if not re.search(rf'\bderp-feed delivery view={view} channel={channel} epoch={started[1]} kind=2(?=\s|$)',serial[started.end():]):return False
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
    elif code in ('ctrl','shift','esc'):key,label={'ctrl':17,'shift':16,'esc':27}[code],0
    else:raise ValueError('unsupported native text pacing key')
    tail=serial[after:];adopted=re.findall(rf'\bShell input adopted view={view} token=([1-9]\d*) key={key} label={label} down={int(down)}(?=\r?\n|$)',tail)
    if len(adopted)>1:raise ValueError('duplicate physical key adoption')
    if not adopted:return None
    token=int(adopted[0]);completed=re.findall(rf'\bShell input completed view={view} token={token} status=(\d+)(?=\r?\n|$)',tail)
    if len(completed)>1 or (completed and completed!=['0']):raise ValueError('failed or duplicate physical key completion')
    return token if completed else None
