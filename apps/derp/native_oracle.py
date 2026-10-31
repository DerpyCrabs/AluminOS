"""Native app launch evidence; pixels and guest interaction are checked separately."""
import re
import hashlib

def ready_for_view(serial, view):
    return re.search(rf'\bderp-native ready view={view}(?=\s|$)', serial) is not None

def module_assets(requests):
    return tuple(sorted(set(re.findall(r'DERP GET (/assets/\S+) status=200(?:\s|$)', requests))))

def launch_prerequisites(serial, requests, view):
    return (view >= 3 and ready_for_view(serial, view)
            and len(module_assets(requests)) >= 10
            and 'https start error=Capacity' not in serial)

def reopen_identity(serial, closed_view):
    """Require completed close, the same app identity and a fresh monotonic view.

    This establishes identity only; callers still require ready/HTTP/pixels.
    """
    initial = re.search(rf'\bderp-native launch view={closed_view} status=0 producer=1 app=(\d+) reopen=false(?=\s|$)', serial)
    if not initial:
        return None
    closed = re.search(rf'\bderp-native closed view={closed_view} result=Ok\(\(\)\)(?=\s|$)', serial[initial.end():])
    if not closed:
        return None
    after_close = serial[initial.end() + closed.end():]
    for launch in re.finditer(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=true(?=\s|$)', after_close):
        view, app = map(int, launch.groups())
        if app == int(initial[1]) and view > closed_view:
            return app, view
    return None

# Independently inspected/accepted cold10 text4-025.ppm, SHA256
# 54bdc7733da9899e6f6b4ea6d325b60ccc32ea7880f2fcc118590e223d51d0ce.
# Only the actual document glyphs “Derp ARM acceptance document” are sampled;
# toolbar and Loading-editor states cannot substitute for content readiness.
TEXT_REFERENCE_CAPTURE_SHA256 = '54bdc7733da9899e6f6b4ea6d325b60ccc32ea7880f2fcc118590e223d51d0ce'
TEXT_REGION = (60, 176, 296, 192)
TEXT_REGION_SHA256 = '0e91350f7355ea0890b014fec11c0a982ed40eda5c226bf3d614999718de67c0'

def text_content_rendered(width, height, pixels):
    if (width,height) not in ((1024,768),(1280,800),(1920,1080)) or len(pixels) != width * height * 3:
        return False
    left, top, right, bottom = TEXT_REGION
    region = b''.join(pixels[(y * width + left) * 3:(y * width + right) * 3] for y in range(top, bottom))
    return hashlib.sha256(region).hexdigest() == TEXT_REGION_SHA256

def saturated_stream_queue(serial, requests):
    """Identify accepted ordinary work blocked behind four already-open SSEs.

    This qualifies a failure diagnosis, never usable multiview acceptance. Input,
    elapsed time, host responsiveness and pixels remain independent evidence.
    """
    live = {}
    sse_ids, open_sse = set(), set()
    candidate = None
    source = '/api/files?virtual_browser=true&dir=Source&offset=0'
    for line in serial.splitlines():
        launched = re.search(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=(?:true|false)(?=\s|$)', line)
        closed = re.search(r'\bderp-native closed view=(\d+) result=Ok\(\(\)\)(?=\s|$)', line)
        if launched and int(launched[1]) >= 3:
            live[int(launched[1])] = int(launched[2])
        if closed:
            live.pop(int(closed[1]), None)
        admitted = re.search(r'\bhttps-admission cpp=(\d+) path=(\S+) accepted-before=(\d+)(?=\s|$)', line)
        if admitted:
            cpp, path, count = int(admitted[1]), admitted[2], int(admitted[3])
            if path == '/api/events/stream':
                sse_ids.add(cpp)
            if path == source and len(open_sse) == 4 and len(set(live.values())) >= 4 and count >= 4:
                candidate = {'cpp': cpp, 'before': count, 'open_sse': sorted(open_sse), 'app_views': sorted(live)}
        accepted = re.search(r'\bhttps-admission cpp=(\d+) native=(\d+) accepted-after=(\d+)(?=\s|$)', line)
        if accepted and candidate and int(accepted[1]) == candidate['cpp']:
            if int(accepted[3]) == candidate['before'] + 1:
                candidate['native'] = int(accepted[2])
                candidate['after'] = int(accepted[3])
        header = re.search(r'\bbrowser-response id=(\d+) headers=(\d+)(?=\s|$)', line)
        finished = re.search(r'\bbrowser-response id=(\d+) finish=(\d+)(?=\s|$)', line)
        if header:
            cpp = int(header[1])
            if cpp in sse_ids and int(header[2]) == 200:
                open_sse.add(cpp)
            if candidate and cpp == candidate['cpp']:
                candidate = None
        if finished:
            open_sse.discard(int(finished[1]))
            if candidate and int(finished[1]) == candidate['cpp']:
                candidate = None
    if (not candidate or 'native' not in candidate or len(set(live.values())) < 4
            or not set(candidate['app_views']).issubset(live) or open_sse != set(candidate['open_sse'])
            or re.search(rf'\bDERP GET {re.escape(source)}(?=\s|$)', requests)):
        return None
    return candidate

def shared_feed_sources(serial, requests):
    """Finite four-app sharing proof; physical per-view progress stays separate.

    This profile's unchanged primary browser owns one preexisting page-local
    stream. The four app subscribers must add exactly one native producer.
    """
    starts = list(re.finditer(r'\bderp-feed delivery view=(\d+) channel=(\d+) epoch=(\d+) kind=0(?=\s|$)', serial))
    if len(starts) != 1 or 'https start error=Capacity' in serial:
        return None
    leader = tuple(map(int, starts[0].groups()))
    subscriptions = re.findall(r'\bderp-feed subscribe view=(\d+) channel=(\d+) subscription=(\d+)(?=\s|$)', serial)
    subscriptions = [tuple(map(int, row)) for row in subscriptions]
    if len(subscriptions) != 4 or {s[0] for s in subscriptions} != {3, 4, 5, 6}:
        return None
    if len({s[1] for s in subscriptions}) != 4 or len({s[2] for s in subscriptions}) != 4:
        return None
    if not all(ready_for_view(serial, view) for view in (3, 4, 5, 6)) or leader[:2] not in [(v, c) for v, c, _ in subscriptions]:
        return None
    apps = re.findall(r'\bderp-native launch view=(\d+) status=0 producer=1 app=(\d+) reopen=false(?=\s|$)', serial)
    if len(apps) != 4 or {int(v) for v, _ in apps} != {3, 4, 5, 6} or len({a for _, a in apps}) != 4:
        return None
    streams = list(re.finditer(r'\bhttps-admission cpp=(\d+) path=/api/events/stream accepted-before=\d+(?=\s|$)', serial))
    before = [int(m[1]) for m in streams if m.start() < starts[0].start()]
    after = [int(m[1]) for m in streams if m.start() > starts[0].start()]
    if len(before) != 1 or len(after) != 1 or before[0] == after[0]:
        return None
    for cpp in before + after:
        accepted = re.search(rf'\bhttps-admission cpp={cpp} native=(\d+) accepted-after=\d+(?=\s|$)', serial)
        if not accepted:
            return None
        identity = int(accepted[1])
        if not re.search(rf'\bbrowser-response id={identity} headers=200(?=\s|$)', serial) or re.search(rf'\bbrowser-response id={identity} finish=', serial):
            return None
    if requests.count('DERP GET /api/events/stream status=200') != 2:
        return None
    if re.search(r'\bderp-native closed view=(3|4|5|6)(?=\s|$)', serial):
        return None
    return {'primary_cpp': before[0], 'app_cpp': after[0], 'producer_view': leader[0], 'producer_lease': leader[2], 'views': [3, 4, 5, 6]}

def body_region_bounds(regions):
    """Bounding rectangle of a proof's visible regions, not hidden geometry.

    Replay callers use the first unoccluded body proof for that new view. A
    retained resize corner can split even that proof into two rectangles.
    """
    if not regions or len(regions) > 256 or any(len(r) != 4 or min(r[:2]) < 0 or min(r[2:]) <= 0 for r in regions):
        raise ValueError('invalid body proof regions')
    left = min(r[0] for r in regions)
    top = min(r[1] for r in regions)
    return left, top, max(r[0]+r[2] for r in regions)-left, max(r[1]+r[3] for r in regions)-top

def feed_handoff(serial, old_view, old_lease, old_cpp, primary_cpp):
    """Require actual old transport finish, renderer retirement/FIFO, then start.

    Data readiness and post-handoff ordinary requests need independent pixels
    and physical input. These markers alone never grant full app acceptance.
    """
    def accepted(cpp):
        found = re.search(rf'\bhttps-admission cpp={cpp} native=(\d+) accepted-after=\d+(?=\s|$)', serial)
        return int(found[1]) if found else None
    old_native, primary_native = accepted(old_cpp), accepted(primary_cpp)
    if old_native is None or primary_native is None:
        return None
    close = re.search(rf'\bShell application close view={old_view} request-status=0(?=\s|$)', serial)
    if not close:
        return None
    cancel = re.search(rf'\bShell retirement cancel view={old_view}(?=\s|$)', serial[close.end():])
    if not cancel:
        return None
    cancel_at = close.end() + cancel.end()
    # Renderer destruction/GC and the owned network completion can finish in
    # either order. BOTH must follow cancel and precede the final FIFO barrier.
    collected = re.search(rf'\bShell retirement collected view={old_view}(?=\s|$)', serial[cancel_at:])
    finished = re.search(rf'\bbrowser-response id={old_native} finish=\d+(?=\s|$)', serial[cancel_at:])
    if not collected or not finished:
        return None
    cursor = cancel_at + max(collected.end(), finished.end())
    barrier = re.search(rf'\bShell retirement barrier view={old_view}(?=\s|$)', serial[cursor:])
    if not barrier:
        return None
    cursor += barrier.end()
    closed = re.search(rf'\bderp-native closed view={old_view} result=Ok\(\(\)\)(?=\s|$)', serial[cursor:])
    if not closed:
        return None
    cursor += closed.end()
    if re.search(rf'\bderp-feed delivery view={old_view}(?=\s|$)', serial[cancel_at:]):
        return None
    starts = list(re.finditer(r'\bderp-feed delivery view=(\d+) channel=(\d+) epoch=(\d+) kind=0(?=\s|$)', serial))
    original = [m for m in starts if int(m[1]) == old_view]
    if len(original) != 1 or int(original[0][3]) != old_lease or original[0].start() >= close.start():
        return None
    later = [m for m in starts if int(m[1]) != old_view]
    if len(later) != 1 or later[0].start() < cursor:
        return None
    start = later[0];view, channel, lease = map(int, start.groups())
    if view not in (3,4,5,6) or lease <= old_lease or not ready_for_view(serial, view):
        return None
    if not re.search(rf'\bderp-feed subscribe view={view} channel={channel} subscription=\d+(?=\s|$)', serial):
        return None
    # shared_feed_sources qualifies the two original streams. A third source
    # during retirement must not disappear merely because it precedes Start.
    before_start = re.findall(r'\bhttps-admission cpp=(\d+) path=/api/events/stream accepted-before=\d+(?=\s|$)', serial[:start.start()])
    if any(int(cpp) not in (old_cpp, primary_cpp) for cpp in before_start):
        return None
    streams = list(re.finditer(r'\bhttps-admission cpp=(\d+) path=/api/events/stream accepted-before=\d+(?=\s|$)', serial[start.end():]))
    if len(streams) != 1:
        return None
    cpp = int(streams[0][1]);identity = accepted(cpp)
    if identity is None or cpp in (old_cpp, primary_cpp) or not re.search(rf'\bbrowser-response id={identity} headers=200(?=\s|$)', serial[start.end():]):
        return None
    if re.search(rf'\bbrowser-response id={primary_native} finish=', serial):
        return None
    return {'view':view,'lease':lease,'cpp':cpp,'native':identity,'old_native':old_native}

# Finite720px list-layout fixture: a newly copied Source directory is the first
# row. The old keep.txt row and dimmed operations dialog must not authorize Cut.
SOURCE_ICON_REGION=(64,208,89,229)
def source_folder_rendered(width,height,pixels):
    if (width,height) not in ((1024,768),(1280,800),(1920,1080)) or len(pixels)!=width*height*3:return False
    left,top,right,bottom=SOURCE_ICON_REGION
    return sum(1 for y in range(top,bottom) for x in range(left,right)
               if (lambda rgb:rgb[0]<110 and rgb[1]>65 and rgb[2]>180 and rgb[2]>rgb[1]+60)(pixels[(y*width+x)*3:(y*width+x)*3+3]))>=12

def library_rows_rendered(width,height,pixels,requests):
    """Finite720px fixture: loaded root response plus a real cyan/blue file icon.

    Restrict the icon column below toolbar and virtual Favorites/Most Played. Loading/spinner/chrome
    pixels elsewhere cannot authorize input or functional app acceptance. This
    is combined with the caller's per-view retained/output and overlay proofs.
    """
    if (width,height) not in ((1024,768),(1280,800),(1920,1080)) or len(pixels)!=width*height*3:return False
    if not re.search(r'DERP GET /api/files\?virtual_browser=true&dir=&offset=0 status=200(?=\s|$)',requests):return False
    return sum(1 for y in range(236,550) for x in range(64,89)
               if (lambda rgb:rgb[0]<80 and rgb[1]>80 and rgb[2]>100)(pixels[(y*width+x)*3:(y*width+x)*3+3]))>=12

def primary_content_rendered(width,height,pixels):
    """Same finite primary population ROI as the working physical launch gate."""
    if (width,height) not in ((1024,768),(1280,800),(1920,1080)) or len(pixels)!=width*height*3:return False
    return len({bytes(pixels[(y*width+x)*3:(y*width+x)*3+3])
                for y in range(130,180) for x in range(50,500)})>8

def clipboard_fixture_writable(config):
    """Reject a read-only acceptance fixture before sending paste/cut input."""
    expected=['Source','CopyTarget','MoveTarget']
    if config.get('editableFolders')!=expected:return False
    roots=config.get('mediaRoots')
    return (isinstance(roots,list) and len(roots)==1 and roots[0].get('namespaced') is False
            and roots[0].get('editableFolders')==expected)
