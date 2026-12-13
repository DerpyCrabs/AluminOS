"""Read the guest's fixed observation ring without pausing or polling the guest."""
import json
from pathlib import Path
import re
import struct
import time
import frame_layout

MAGIC=0x3152435458554c41
CAPACITIES=(4096,16384) # Keep archived captures readable.
KINDS={1:'input',2:'key-adopted',3:'key-completed',4:'view-create',5:'bridge-ready',
       6:'request-start',7:'request-finish',8:'paint-ready',9:'presented',10:'content-ready',11:'operation-start',12:'operation-error',13:'operation-cancel',14:'content-presented',
       15:'animation-pulse',16:'work-start',17:'work-end',18:'layout-begin',19:'layout-window',20:'layout-end',21:'layout-control',22:'user-mark',23:'layout-popup',24:'layout-output',25:'scanout-stage-start',26:'scanout-stage-end',27:'scanout-copy-end',28:'scanout-submitted',29:'scanout-begun',30:'copy-queue-ns',31:'copy-fence-ns',32:'copy-drain-ns',33:'copy-verify-ns',34:'performance-lease',35:'scanout-source-address',36:'scanout-source-extent',37:'scanout-source-storage',38:'task-running',39:'performance-wait',40:'input-routed',41:'input-rendered',42:'input-finished',43:'gpu-capture-start',44:'gpu-encode-start',45:'gpu-submitted',46:'gpu-presented',47:'gpu-upload-bytes',48:'gpu-textures',49:'gpu-draws',50:'gpu-paint-begin',51:'gpu-paint-submitted',52:'gpu-paint-ready',53:'gpu-paint-cancelled',54:'gpu-render-ns',55:'gpu-scanout-copy-ns',56:'input-output',57:'input-output-count',58:'layout-presented',59:'gpu-paint-image',60:'gpu-source-image',61:'gpu-source-count',62:'gpu-paint-video',63:'video-frame-timing',64:'video-clock-observed',65:'video-clock-media',66:'video-clock-state'}
KINDS.update({67:'gpu-cached-textures',68:'gpu-copied-pixels'})
KINDS.update({80:'file-read-start',81:'file-read-reply',82:'file-read-copied'})
KINDS.update({83:'file-metadata-start',84:'file-metadata-admitted',85:'file-metadata-inline-end',86:'file-metadata-reply'})
KINDS[87]='block-read-phase'


def decode(data):
    if len(data)<48:raise ValueError('short trace header')
    magic,version,capacity,size,sequence,dropped=struct.unpack_from('<6Q',data)
    if magic!=MAGIC or version!=1 or capacity not in CAPACITIES or size!=56 or len(data)!=48+capacity*size:
        raise ValueError('unsupported trace layout')
    rows=[];torn=[]
    for offset in range(48,len(data),size):
        begin,ns,kind,view,operation,detail,end=struct.unpack_from('<7Q',data,offset)
        if begin==end==0:continue
        if begin!=end or begin==0:
            torn.append(offset);continue
        # Header can precede a concurrent append; collect it next time instead.
        if begin>sequence or begin<=max(0,sequence-capacity):continue
        if kind not in KINDS:raise ValueError(f'unknown trace kind {kind}')
        rows.append({'sequence':begin,'guest_ns':ns,'kind':KINDS[kind],'view':view,'operation':operation,'detail':detail})
    rows.sort(key=lambda r:r['sequence'])
    if len({r['sequence'] for r in rows})!=len(rows):raise ValueError('duplicate trace sequence')
    return {'sequence':sequence,'dropped':dropped,'torn_offsets':torn,'events':rows}


class Collector:
    def __init__(self,session,output):
        self.session=session;self.output=Path(output);self.output.mkdir(parents=True,exist_ok=True)
        self.events=[];self.seen=set();self.last_ns=0;self.index=0;self.descriptor=None;self.sequence=None;self.layouts=frame_layout.Layouts();self.pending=[]
    def flush(self):
        """Decode retained snapshots in capture order outside the input interval."""
        for receipt in self.pending:
            snapshot=decode(Path(receipt['path']).read_bytes())
            parsed={k:v for k,v in snapshot.items() if k!='events'}
            parsed.update(receipt)
            with (self.output/'reads.jsonl').open('a') as stream:stream.write(json.dumps(parsed)+'\n')
            with (self.output/'events.jsonl').open('a') as stream:
                for row in snapshot['events']:
                    if row['sequence'] not in self.seen:
                        stream.write(json.dumps(row)+'\n');self.seen.add(row['sequence']);self.layouts.observe(row)
            self.events=snapshot['events'];self.sequence=snapshot['sequence']
        self.pending.clear()

    def collect(self,force=False,defer=False):
        now=time.monotonic_ns()
        # Keep the established 250 ms capture cadence; the guest ring covers
        # startup bursts. Decode outside interaction to avoid host-side stalls.
        if not force and now-self.last_ns<250_000_000:return
        # One VM owns this collector. During interaction use the authenticated
        # descriptor; the final immediate collection revalidates serial identity.
        if not defer or self.descriptor is None:
            serial=self.session.serial()
            # Serial is a live file: end-of-file can split the decimal size.
            # Only a newline publishes the complete descriptor.
            matches=re.findall(r'^AluminOS: UX-TRACE v=1 physical=(0x[0-9a-f]+) bytes=(\d+)\r?\n',serial,re.M)
            if not matches:
                if self.descriptor is not None:raise ValueError('guest trace descriptor disappeared')
                return
            if len(matches)!=1:raise ValueError('ambiguous guest trace descriptor')
            physical,size=map(lambda x:int(x,0),matches[0]);descriptor=(physical,size)
            if size not in (48+c*56 for c in CAPACITIES) or physical<=0:raise ValueError('invalid guest trace extent')
            if self.descriptor is not None and self.descriptor!=descriptor:raise ValueError('guest trace identity changed')
            self.descriptor=descriptor
        physical,size=self.descriptor
        path=self.output/f'ring-{self.index:04}.bin';self.index+=1
        start=time.monotonic_ns()
        self.session.call('pmemsave',{'val':physical,'size':size,'filename':str(path.resolve())})
        end=time.monotonic_ns()
        receipt=dict(host_start_ns=start,host_end_ns=end,physical=physical,path=str(path),read_ms=(end-start)/1e6)
        # Raw captures and their timing survive even if final decoding rejects
        # a damaged snapshot. No per-event JSON or layout parsing in defer mode.
        with (self.output/'captures.jsonl').open('a') as stream:stream.write(json.dumps(receipt)+'\n')
        self.pending.append(receipt);self.last_ns=end
        if not defer:self.flush()
        return self.sequence
