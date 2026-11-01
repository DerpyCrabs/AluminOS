"""Observe production clipboard completion; never drive input or native APIs.

Serial and guest gateway order are independent. Their fresh action slices and
one job identity correlate evidence without inventing cross-stream timestamps.
The clipboard generation is its opaque u64 epoch, not a connection revision.
"""
from dataclasses import asdict, dataclass
import hashlib
import http.client
import json
from pathlib import Path
import re
import time
from urllib.parse import quote, unquote, urlsplit


@dataclass(frozen=True)
class ClipboardRead:
    view:int
    clipboard_generation:int
    count:int
    cut:bool
    line:int


@dataclass(frozen=True)
class ClipboardComplete:
    view:int
    clipboard_generation:int
    success:bool
    accepted:bool
    line:int


@dataclass(frozen=True)
class GuestTransfer:
    read:ClipboardRead
    complete:ClipboardComplete
    job_id:str
    post_line:int
    poll_lines:tuple


READ=re.compile(r'derp-native clipboard-read view=(\d+) generation=(\d+) count=(\d+) cut=(true|false)')
COMPLETE=re.compile(r'derp-native clipboard-complete view=(\d+) generation=(\d+) success=(true|false) accepted=(true|false)')
REQUEST=re.compile(r'DERP (POST|GET) (/api/file-jobs(?:/[^\s]+)?) status=(\d+)')


def observe(serial,requests,view,cut):
    """Use ONLY current action slices; incomplete evidence cannot qualify."""
    reads=[];completes=[]
    for index,line in enumerate(serial.splitlines()):
        if match:=READ.fullmatch(line):
            reads.append(ClipboardRead(*(int(match[n]) for n in (1,2,3)),match[4]=='true',index))
        if match:=COMPLETE.fullmatch(line):
            completes.append(ClipboardComplete(*(int(match[n]) for n in (1,2)),match[3]=='true',match[4]=='true',index))
    if not reads or not completes:return None
    if len(reads)!=1 or len(completes)!=1:raise ValueError('ambiguous native clipboard transfer')
    read,complete=reads[0],completes[0]
    if (read.view!=view or complete.view!=view or read.cut!=cut or read.count!=1 or
        not 0<read.clipboard_generation<2**64 or complete.clipboard_generation!=read.clipboard_generation or
        complete.line<=read.line or not complete.success or not complete.accepted):
        raise ValueError('native clipboard identity/order/outcome differs')
    posts=[];polls=[]
    for index,line in enumerate(requests.splitlines()):
        if not (match:=REQUEST.fullmatch(line)):continue
        method,path,status=match[1],match[2],int(match[3])
        if method=='POST':posts.append((index,path,status))
        elif path.startswith('/api/file-jobs/'):
            token=path[len('/api/file-jobs/'):];identity=unquote(token,errors='strict')
            if not identity or len(identity)>128 or quote(identity,safe='')!=token:
                raise ValueError('noncanonical guest job identity')
            polls.append((index,identity,status))
    if not posts or not polls:return None
    if len(posts)!=1 or posts[0][1:]!=('/api/file-jobs',200):raise ValueError('unique successful guest job POST required')
    if len({row[1] for row in polls})!=1 or any(row[0]<=posts[0][0] or row[2]!=200 for row in polls):
        raise ValueError('guest job poll identity/order/status differs')
    return GuestTransfer(read,complete,polls[0][1],posts[0][0],tuple(row[0] for row in polls))


def validate_job(transfer,status,body,expected_payload_bytes):
    """A final HOST response supplements, and never substitutes, guest proof."""
    if not isinstance(transfer,GuestTransfer):raise ValueError('guest completion proof required')
    if status!=200:raise ValueError('host job HTTP status differs')
    job=json.loads(body)
    operation='move' if transfer.read.cut else 'copy'
    if (not isinstance(job,dict) or job.get('id')!=transfer.job_id or job.get('operation')!=operation or
        job.get('status')!='completed' or job.get('errors')!=[] or job.get('conflict') is not None):
        raise ValueError('host final job identity/outcome differs')
    if any(type(job.get(name)) is not int for name in ('total','completed','skipped','bytes')):
        raise ValueError('host job counters are not integers')
    if job['total']!=transfer.read.count or job['completed']!=job['total'] or job['skipped']!=0 or job['bytes']<0:
        raise ValueError('host job counters differ')
    # The copied server counts copied payload bytes; a fast move/rename counts
    # zero. Native counters are not substituted for this host contract.
    if type(expected_payload_bytes) is not int or expected_payload_bytes<0 or job['bytes'] not in ({0,expected_payload_bytes} if transfer.read.cut else {expected_payload_bytes}):
        raise ValueError('host payload byte counter differs')
    return job


def verify_host(origin,transfer,output,expected_payload_bytes):
    if not isinstance(transfer,GuestTransfer):raise ValueError('guest completion proof required before HOST GET')
    output=Path(output)
    if output.exists():raise ValueError('preserve existing HOST job evidence; no retry')
    url=urlsplit(origin)
    connection=(http.client.HTTPSConnection if url.scheme=='https' else http.client.HTTPConnection)(url.hostname,url.port,timeout=5)
    path='/api/file-jobs/'+quote(transfer.job_id,safe='')
    record={'namespace':'HOST-independent-final-job-verification','method':'GET','path':path,
            'origin':origin,'guest':asdict(transfer),'started_ns':time.monotonic_ns()}
    body=b'';status=None
    try:
        connection.request('GET',path);response=connection.getresponse();status=response.status
        record.update(status=status,headers=dict(response.getheaders()))
        body=response.read();record.update(body_hex=body.hex(),body_sha256=hashlib.sha256(body).hexdigest())
    except Exception as error:
        record['exception']=repr(error);raise
    finally:
        record['finished_ns']=time.monotonic_ns()
        # Persist raw response/error and its digest BEFORE asserting job fields.
        output.write_text(json.dumps(record,indent=2,sort_keys=True)+'\n')
        output.with_suffix('.sha256').write_text(hashlib.sha256(output.read_bytes()).hexdigest()+'\n')
        connection.close()
    job=validate_job(transfer,status,body,expected_payload_bytes)
    return {'namespace':record['namespace'],'path':str(output),'sha256':hashlib.sha256(output.read_bytes()).hexdigest(),
            'job':job,'guest':asdict(transfer)}
