"""Offline diagnostic phase decoding, never normal frontend acceptance."""
import json,re
PREFIX=re.compile(r'Derp close callback rejected for view (\d+): DERP-SCHED-SNAPSHOT (\{.*\})\s*$')
KINDS={'lazy-load','lazy-exit','lazy-render','text-import','text-map','text-module-eval',
       'dispatch-enqueue','dispatch-arm','dispatch-armed','dispatch-fire','dispatch-drain','dispatch-flush',
       'fiber-resume','fiber-return','timeout-admit','timeout-fire','timeout-cancel',
       'immediate-admit','immediate-fire','immediate-cancel','micro-admit','micro-fire','micro-cancel','timer-fallback'}
def integer(value):return type(value) is int and 0<=value<2**53
def unique_object(pairs):
    value={}
    for key,item in pairs:
        if key in value:raise ValueError('duplicate snapshot field')
        value[key]=item
    return value
def snapshot(line):
    found=PREFIX.search(line)
    if not found or len(('DERP-SCHED-SNAPSHOT '+found[2]).encode())>8192:return None
    try:value=json.loads(found[2],object_pairs_hook=unique_object)
    except (ValueError,TypeError):return None
    if not isinstance(value,dict) or set(value)-{'timerCallbacksObserved'}!={'overflow','count','counts','tail','timers','dispatchers'} or value.get('overflow') is not False:return None
    if 'timerCallbacksObserved' in value and type(value['timerCallbacksObserved']) is not bool:return None
    count=value.get('count');counts=value.get('counts');tail=value.get('tail')
    # Conservatively reject a completely full trace even if no later writer
    # had the chance to set overflow. Missing phases then prove nothing.
    if not integer(count) or count>=4096 or not isinstance(counts,dict) or any(k not in KINDS or not integer(v) for k,v in counts.items()) or sum(counts.values())!=count:return None
    if not isinstance(tail,list) or len(tail)>16 or any(not isinstance(row,list) or len(row)!=3 or not isinstance(row[0],str) or row[0] not in KINDS or not integer(row[1]) or not integer(row[2]) for row in tail):return None
    for key in ('timers','dispatchers'):
        ids=value.get(key)
        if not isinstance(ids,list) or len(ids)>32 or any(not integer(i) or i==0 for i in ids) or len(set(ids))!=len(ids):return None
    return {'view':int(found[1]),**value}
def snapshots(serial):
    return [record for line in serial.splitlines() if (record:=snapshot(line)) is not None]

FOCUS=re.compile(r'\bViewFocus \{ window: (None|Some\(WindowId\(NodeId\((\d+)\)\)\)), active: (true|false) \} result=Ok\(Completed\)')
def focused_window(serial):
    """Last completed native focus transition; busy/queued intent is not ACK."""
    matches=list(FOCUS.finditer(serial))
    if not matches:return None
    last=matches[-1]
    return int(last[2]) if last[2] and last[3]=='true' else None

def live_diagnostic_veto(serial):
    """Finite synchronous-veto evidence, never real host-save/flush parity."""
    records=snapshots(serial)
    if len(records)!=2 or {record['view'] for record in records}!={3,4}:return None
    for view in (3,4):
        if not re.search(rf'\bShell application close view={view} request-status=6(?=\s|$)',serial):return None
        if re.search(rf'\b(?:Shell retirement cancel view=|derp-native closed view=){view}(?=\s|$)',serial):return None
    starts=list(re.finditer(r'\bderp-feed delivery view=(\d+) channel=(\d+) epoch=(\d+) kind=0(?=\s|$)',serial))
    if len(starts)!=1 or starts[0][1]!='3' or re.search(r'\bderp-feed delivery view=\d+ channel=\d+ epoch=\d+ kind=1(?=\s|$)',serial):return None
    streams=list(re.finditer(r'\bhttps-admission cpp=(\d+) path=/api/events/stream accepted-before=\d+(?=\s|$)',serial))
    if len(streams)!=2 or not streams[0].start()<starts[0].start()<streams[1].start():return None
    ids=[]
    for stream in streams:
        cpp=int(stream[1]);accepted=re.search(rf'\bhttps-admission cpp={cpp} native=(\d+) accepted-after=\d+(?=\s|$)',serial)
        if not accepted:return None
        identity=int(accepted[1]);ids.append(identity)
        if not re.search(rf'\bbrowser-response id={identity} headers=200(?=\s|$)',serial) or re.search(rf'\bbrowser-response id={identity} finish=',serial):return None
    if len(set(ids))!=2:return None
    return {'producer_view':3,'producer_channel':int(starts[0][2]),'producer_lease':int(starts[0][3]),'primary_native':ids[0],'app_native':ids[1]}
