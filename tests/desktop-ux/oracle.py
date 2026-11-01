"""Desktop UX evidence: admission, content, identity and persistence stay separate."""
import ast
import copy
import struct
import hashlib
import re

CRASH = re.compile(r'TEST FAIL|KERNEL PANIC|panicked at|VERIFICATION FAILED|ASSERTION FAILED|native .*fatal|executor.*(?:crash|fault)', re.I)
PROOF = re.compile(r'shell-(body|overlay) view=(\d+) source=([0-9a-f]{16}) output=([0-9a-f]{16}) samples=(\d+) nonuniform=(true|false) regions=(\[.*\])')
LAUNCH = re.compile(r'derp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=(true|false)(?=\s|$)')


def parse_ppm(data):
    index = 0
    def token():
        nonlocal index
        while index < len(data):
            if data[index] in b' \r\n\t': index += 1
            elif data[index] == 35:
                end = data.find(b'\n', index)
                if end < 0: raise ValueError('PPM comment')
                index = end + 1
            else: break
        start = index
        while index < len(data) and data[index] not in b' \r\n\t#': index += 1
        return data[start:index]
    if token() != b'P6': raise ValueError('P6 required')
    values = [token() for _ in range(3)]
    if any(not v.isdigit() for v in values): raise ValueError('invalid PPM')
    width, height, maximum = map(int, values)
    if min(width, height) <= 0 or maximum != 255: raise ValueError('invalid geometry')
    if index >= len(data) or data[index] not in b' \r\n\t': raise ValueError('missing raster')
    pixels = data[index + 1:]
    if len(pixels) != width * height * 3: raise ValueError('incomplete raster')
    return width, height, pixels


def region_bytes(frame, region):
    width, height, pixels = frame
    x, y, w, h = region
    if min(x, y) < 0 or min(w, h) <= 0 or x + w > width or y + h > height:
        raise ValueError('region outside frame')
    return b''.join(pixels[(row * width + x) * 3:(row * width + x + w) * 3]
                    for row in range(y, y + h))


def changed_pixels(before, after, region):
    if before[:2] != after[:2]: raise ValueError('mode changed')
    a, b = region_bytes(before, region), region_bytes(after, region)
    return sum(a[i:i+3] != b[i:i+3] for i in range(0, len(a), 3))


def content(frame, body):
    x, y, w, h = body
    # Exclude chrome, scrollbar, resize corner and toolbar. A blinking caret
    # cannot satisfy the independent endpoint and substantial-damage checks.
    return (x + 8, y + min(76, h // 3), max(1, w - 32), max(1, h - min(76, h // 3) - 24))


class ObservedFrame(tuple):
    def __new__(cls, frame, layout):
        result=super().__new__(cls,frame)
        result.presented_layout=layout
        return result


def control_bounds(frame,target):
    layout=getattr(frame,'presented_layout',None)
    if layout is None:raise ValueError('no stable scanout layout for this capture')
    bounds=layout['controls'].get(target)
    if bounds is None:raise ValueError('control is not in the presented frame')
    region_bytes(frame,bounds)
    return bounds


def focused_bounds(frame):
    """Use the scanout transaction; legacy pixel fixtures remain independently testable."""
    if hasattr(frame,'presented_layout'):
        layout=frame.presented_layout
        if layout is None:raise ValueError('no stable scanout layout for this capture')
        bounds=layout['windows'].get(layout['focused'])
        if bounds is None:raise ValueError('no presented focused window')
        region_bytes(frame,bounds)
        return bounds
    width, height, pixels = frame
    def rgb(x, y): return pixels[(y * width + x) * 3:(y * width + x) * 3 + 3]
    def focused(value): return abs(value[0]-55)<=2 and abs(value[1]-122)<=2 and abs(value[2]-190)<=2
    rows = []
    for y in range(40, height):
        points = [x for x in range(width) if focused(rgb(x, y))]
        if len(points) >= 140: rows.append((y, min(points), max(points) + 1))
    groups = []
    for row in rows:
        if not groups or row[0] != groups[-1][-1][0] + 1: groups.append([])
        groups[-1].append(row)
    bands=groups
    groups = [g for g in bands if len(g) >= 20 and len(g) <= 36]
    if not groups:
        # The normal browser address field splits its36px title into two blue
        # bands. Match their common native edges and combined title height.
        for index,first in enumerate(bands):
            for last in bands[index+1:]:
                span=last[-1][0]-first[0][0]+1
                if not 32<=span<=36:continue
                if len(first)+len(last)<20:continue
                if abs(first[0][1]-last[-1][1])>2 or abs(first[0][2]-last[-1][2])>2:continue
                groups.append(first+last)
    if not groups: raise ValueError('no focused native titlebar')
    group = max(groups, key=lambda g: max(r[2]-r[1] for r in g))
    top = group[0][0] - 1
    left = min(r[1] for r in group) - 1
    right = max(r[2] for r in group) + 1
    candidates = []
    for y in range(top + 100, height):
        count = sum(rgb(x, y) == b'\x25\x3b\x56' for x in range(max(left, right - 18), min(width, right)))
        if count >= 4: candidates.append(y)
    if not candidates: raise ValueError('no matching native resize corner')
    bottom = max(candidates) + 1
    return (max(0, left), top, right - max(0, left), bottom - top)


def body_bounds(bounds):
    x, y, w, h = bounds
    if h <= 36: raise ValueError('no content')
    return x, y + 36, w, h - 36


def launches(serial):
    return [{'view':int(v), 'app':int(a), 'reopen':r == 'true'} for v,a,r in LAUNCH.findall(serial)]


def fingerprint(frame, regions):
    width, height, pixels = frame
    value, count = 0xcbf29ce484222325, 0
    for x, y, w, h in regions:
        region_bytes(frame, (x, y, w, h))
        for sy in range(8):
            for sx in range(8):
                px, py = x + sx * w // 8, y + sy * h // 8
                data = px.to_bytes(4, 'little') + py.to_bytes(4, 'little') + pixels[(py*width+px)*3:(py*width+px)*3+3]
                for byte in data: value = ((value ^ byte) * 0x100000001b3) & ((1<<64)-1)
                count += 1
    return value, count


def latest_proof(serial, view, kind='body'):
    matches = [m for m in PROOF.finditer(serial) if m[1] == kind and int(m[2]) == view]
    if not matches: return None
    m = matches[-1]
    result = {'source':int(m[3],16), 'output':int(m[4],16), 'count':int(m[5]),
              'nonuniform':m[6] == 'true', 'regions':ast.literal_eval(m[7]), 'offset':m.start()}
    if result['source'] != result['output'] or not result['nonuniform'] or result['count'] < 64:
        raise ValueError('invalid latest proof')
    return result


def attest(frame, serial, view):
    proof = latest_proof(serial, view)
    if proof is None: return {'available':False}
    if fingerprint(frame, proof['regions']) != (proof['source'], proof['count']):
        raise ValueError('latest target body does not match scanout')
    return {'available':True, 'view':view, 'samples':proof['count']}


def qualify(record, *, require_ack=False):
    if record.get('guest_crash'): raise ValueError('guest crash')
    if record.get('view') != record.get('expected_view'): raise ValueError('wrong window')
    if record.get('capture_ns', 0) <= record.get('sent_ns', 0): raise ValueError('stale capture')
    if not record.get('qmp_accepted'): raise ValueError('input not admitted')
    ack = record.get('ack_ns')
    if require_ack and ack is None: raise ValueError('missing guest ACK')
    if ack is not None and not record['sent_ns'] <= ack <= record['capture_ns']: raise ValueError('invalid ACK order')
    if record.get('latest_proof_valid') is False: raise ValueError('invalid latest proof')
    if not record.get('semantic_pixels') or not record.get('operation_evidence'): raise ValueError('content not qualified')
    if record.get('changed_pixels', 0) < 128 and not record.get('new_window'):
        raise ValueError('no substantial fresh content')
    return {'action_to_content_upper_ms':(record['capture_ns']-record['sent_ns'])/1e6,
            'action_to_ack_observed_upper_ms':None if ack is None else (ack-record['sent_ns'])/1e6,
            'ack_available':ack is not None}


def classify_run(result, serial):
    """Derived verdict only; preserve raw JSON and earlier action outcomes."""
    derived=copy.deepcopy(result);fatal=CRASH.search(serial)
    derived['guest_fatal']=None if fatal is None else {'marker':fatal.group(0),'serial_offset':fatal.start()}
    derived['overall_verdict']='guest-failure' if fatal else 'see-stage-outcomes'
    for stage in derived.get('stages',[]):
        if stage.get('stage')=='cleanup' and any(not row.get('closed',False) for row in stage.get('result',[]) if isinstance(row,dict)):
            stage.update(raw_status=stage.get('status'),status='blocked',category='partial-cleanup')
    return derived


def file_digest(path):
    if path.is_symlink() or not path.is_file(): raise ValueError('expected regular owned file')
    return hashlib.sha256(path.read_bytes()).hexdigest()


def browser_content(frame, body):
    data=region_bytes(frame,body)
    colors=(b'\xe4\xed\xf5',b'\xb4\x32\x46')
    counts=[sum(data[i:i+3]==color for i in range(0,len(data),3)) for color in colors]
    return counts[0]>=4096 and counts[1]>=4096


def text_region(body):
    x,y,w,h=body
    if w<248 or h<68:raise ValueError('text viewport too small for known line')
    return x+12,y+52,236,16


def editor_text_region(body):
    x,y,w,h=body
    if w<=24 or h<=64:raise ValueError('editor text viewport too small')
    return x+12,y+52,w-24,h-64


def text_content(frame, body, target='aarch64'):
    # Existing independently inspected ordinary document glyph fixture,
    # translated with measured native content geometry. Loading/caret fail.
    # Current embedded text header is h-10 and document padding is p-3.
    # Keep each reviewed glyph golden, translated through that normal layout.
    data=region_bytes(frame,text_region(body))
    expected={'aarch64':'0e91350f7355ea0890b014fec11c0a982ed40eda5c226bf3d614999718de67c0',
              'x86_64':'44eddc242e00bf58410705d9e6d96ae55c9d8d036e28c19d80991114e2636ae3'}
    if target not in expected:raise ValueError('text raster target unspecified')
    return hashlib.sha256(data).hexdigest()==expected[target]


def launcher_address(frame):
    if hasattr(frame,"presented_layout"):return control_bounds(frame,1)
    width,height,pixels=frame
    if len(pixels)!=width*height*3 or not launcher_open(frame):
        raise ValueError('no current normal launcher')
    background,border=b'\x11\x1d\x2e',b'\x3a\x50\x6f'
    def pixel(x,y):return pixels[(y*width+x)*3:(y*width+x)*3+3]
    # The existing closed launcher region/palette stays exact. Locate the
    # single-line input's rendered outline, not text-free interior row runs:
    # a retained URL may divide those rows even though the input is unchanged.
    limit=min(width,325);lines=[]
    for y in range(330,min(height,510)):
        start=None
        for x in range(38,limit+1):
            same=x<limit and pixel(x,y)==border
            if same and start is None:start=x
            if not same and start is not None:
                if x-start>=100:lines.append((y,start,x))
                start=None
    candidates=[]
    for i,(top,start,end) in enumerate(lines):
        for bottom,lower_start,lower_end in lines[i+1:]:
            if bottom-top>64:break
            if bottom-top<21 or (start,end)!=(lower_start,lower_end):continue
            # Five-pixel rounded corners leave straight one-pixel side edges.
            # Both edges and both padding strips must belong to the same box.
            sides=range(top+5,bottom-4)
            lefts=[x for x in range(max(38,start-8),start+1)
                   if all(pixel(x,y)==border for y in sides)]
            rights=[x for x in range(end-1,min(limit,end+8))
                    if all(pixel(x,y)==border for y in sides)]
            if len(lefts)!=1 or len(rights)!=1:continue
            left,right=lefts[0],rights[0]
            if left>=start or right<end:continue
            if any(sum(pixel(x,y)==background for x in range(left+1,right))<100
                   for y in (top+2,bottom-2)):continue
            candidates.append((left+1,top+1,right-left-1,bottom-top-1))
    if len(candidates)!=1:raise ValueError('no unique normal launcher URL field')
    return candidates[0]


def launcher_open(frame):
    if hasattr(frame,"presented_layout"):
        return frame.presented_layout is not None and 1 in frame.presented_layout["controls"]
    width,height,pixels=frame
    return width>354 and height>400 and all(pixels[(y*width+20)*3:(y*width+20)*3+3]==b'\x1b\x29\x3c' for y in (80,120,180,250))


def geometry_matches(actual,expected):
    return len(actual)==len(expected)==4 and all(abs(a-b)<=2 for a,b in zip(actual,expected))


def focus_point(bounds, higher, browser=False):
    x,y,w,h=bounds;py=y+18;mark=x+20
    covered=lambda px:any(a<=px<a+rw and b<=py<b+rh for a,b,rw,rh in higher)
    if not covered(mark):return mark,py
    if browser:raise ValueError('browser window mark occluded; focus blocked')
    # Application titles contain a plain span. Exclude the close control and
    # subtract every higher window before selecting a visible title slice.
    intervals=[(x+12,x+w-46)]
    for a,b,rw,rh in higher:
        if not b<=py<b+rh:continue
        next_intervals=[]
        for left,right in intervals:
            if a>=right or a+rw<=left:next_intervals.append((left,right));continue
            if left<a:next_intervals.append((left,a))
            if a+rw<right:next_intervals.append((a+rw,right))
        intervals=next_intervals
    intervals=[span for span in intervals if span[1]-span[0]>=4]
    if not intervals:raise ValueError('target title occluded; focus blocked')
    left,right=max(intervals,key=lambda span:span[1]-span[0]);return (left+right)//2,py


def row_centers(frame, body):
    """Measure colored file icons in the real normal table's 40px first column.

    The current renderer uses20px icons and responsive cell padding. Its
    virtualization estimate is37/53, while older builds used48; no one of those
    estimates is treated as a measured click coordinate.
    """
    width,height,pixels=frame;x,y,w,h=body;occupied=[]
    for py in range(y+24,min(height,y+h-12)):
        count=0
        for px in range(x+7,min(width,x+34)):
            r,g,b=pixels[(py*width+px)*3:(py*width+px)*3+3]
            count+=max(r,g,b)-min(r,g,b)>=60 and max(r,g,b)>=100
        if count>=2:occupied.append(py)
    groups=[]
    for py in occupied:
        if not groups or py-groups[-1][-1]>4:groups.append([])
        groups[-1].append(py)
    centers=[(g[0]+g[-1])/2 for g in groups if 5<=g[-1]-g[0]+1<=28]
    if not centers:raise ValueError('no measured normal file rows')
    if len(centers)>2:
        runs=[]
        for start in range(len(centers)-1):
            pitch=centers[start+1]-centers[start]
            if pitch<29:continue
            run=centers[start:start+2]
            for center in centers[start+2:]:
                if abs(center-run[-1]-pitch)>2:break
                run.append(center)
            runs.append(run)
        if not runs:raise ValueError('ambiguous icon groups, no measured row pitch')
        centers=max(runs,key=len)
    return centers


def wave_prefix(data):
    if len(data)<12 or data[:4]!=b'RIFF' or data[8:12]!=b'WAVE':raise ValueError('not PCM WAV')
    offset=12;format=None
    while offset+8<=len(data):
        kind=data[offset:offset+4];size=struct.unpack_from('<I',data,offset+4)[0];start=offset+8
        if kind==b'fmt ':
            if size<16 or start+16>len(data):raise ValueError('incomplete WAV format')
            codec,channels,rate,byte_rate,align,bits=struct.unpack_from('<HHIIHH',data,start)
            if codec!=1 or channels!=2 or bits!=16 or rate<=0 or align!=4 or byte_rate!=rate*align:raise ValueError('unexpected PCM format')
            format={'rate':rate,'channels':channels,'sample_bits':bits,'block_align':align}
        if kind==b'data':
            if format is None:raise ValueError('WAV missing format')
            count=len(data)-start
            if count%format['block_align']:raise ValueError('partial PCM frame')
            return dict(format,data_offset=start,declared_data_bytes=size,observed_data_bytes=count,
                        observed_frames=count//format['block_align'],nonzero=any(data[start:]))
        offset=start+size+(size%2)
    raise ValueError('WAV data not yet available')
