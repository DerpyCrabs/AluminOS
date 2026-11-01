"""Native-only file workflow observation. No host/backend HTTP access.

Clipboard epochs, connection generations and request/response keys are distinct.
Cold guest reads/rendered inspection remain required in addition to these receipts.
"""
import re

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
    requests=list(_REQUEST.finditer(serial));posts=[r for r in requests if r[3]=='POST'];polls=[r for r in requests if r[3]=='GET']
    if len(posts)!=1 or not polls or posts[0][4]!='/api/file-jobs':raise ValueError('unique local job POST and poll required')
    post=posts[0];generation=_positive(post[2]);cpp=_positive(post[1]);key=_positive(post[6]);seen_cpp={cpp};seen_key={key}
    if post[5]!=post[2] or post.start()<=read.end():raise ValueError('POST native generation/order differs')
    post_end=_delivered(serial,post,complete.start());jobs=set()
    for poll in polls:
        identity=(_positive(poll[1]),_positive(poll[6]))
        if identity[0] in seen_cpp or identity[1] in seen_key or poll[2]!=post[2] or poll[5]!=post[2] or poll.start()<=post_end:raise ValueError('local job poll ownership/order differs')
        seen_cpp.add(identity[0]);seen_key.add(identity[1]);job=re.fullmatch(r'/api/file-jobs/(local-([1-9]\d*)-([1-9]\d*))',poll[4])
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
