"""Intel physical GPU selection in the ordinary AluminOS system runner."""
from contextlib import contextmanager
import os
from pathlib import Path
import re
import struct
import time
import intel_gpu_probe as ownership

_active = None
_lpss_device = None
_BUNDLED_QEMU = ownership.ROOT/'target/intel-qemu/build/qemu-system-x86_64'
QEMU = _BUNDLED_QEMU if _BUNDLED_QEMU.is_file() else Path('/usr/bin/qemu-system-x86_64')


def preflight():
    if not QEMU.is_file() or not os.access(QEMU, os.X_OK):
        raise ValueError(f'Missing Intel QEMU executable: {QEMU}')

def enabled():
    value=os.environ.get('ALUMINOS_INTEL_GPU','0')
    if value not in ('0','1'):raise ValueError('ALUMINOS_INTEL_GPU must be 0 or 1')
    return value=='1'

def lpss_i2c_enabled():
    value = os.environ.get('ALUMINOS_VFIO_LPSS_I2C', '0')
    if value not in ('0', '1'):
        raise ValueError('ALUMINOS_VFIO_LPSS_I2C must be 0 or 1')
    return value == '1'

def _discover_lpss_touchpad_bdf():
    for dev in sorted(Path('/sys/bus/pci/devices').iterdir()):
        try:
            vendor = int((dev / 'vendor').read_text().strip(), 16)
            device = int((dev / 'device').read_text().strip(), 16)
        except Exception:
            continue
        if vendor == 0x8086 and device == 0xe451:
            return dev.name
    return None

@contextmanager
def _assign_lpss_group(target_bdf):
    group_dir = Path('/sys/bus/pci/devices') / target_bdf / 'iommu_group/devices'
    if not group_dir.is_dir():
        raise RuntimeError(f'missing IOMMU group for LPSS device {target_bdf}')
    members = sorted(p.name for p in group_dir.iterdir())
    ownership.run('modprobe', 'vfio-pci')
    try:
        for bdf in members:
            dev = Path('/sys/bus/pci/devices') / bdf
            ownership.syswrite(dev / 'driver_override', 'vfio-pci')
            if (dev / 'driver').exists():
                ownership.syswrite(dev / 'driver/unbind', bdf)
            ownership.syswrite(Path('/sys/bus/pci/drivers_probe'), bdf)
        yield target_bdf
    finally:
        for bdf in members:
            dev = Path('/sys/bus/pci/devices') / bdf
            try:
                if (dev / 'driver').exists() and (dev / 'driver').resolve().name == 'vfio-pci':
                    ownership.syswrite(dev / 'driver/unbind', bdf)
                ownership.syswrite(dev / 'driver_override', '\n')
                if not (dev / 'driver').exists():
                    ownership.syswrite(Path('/sys/bus/pci/drivers_probe'), bdf)
            except Exception:
                pass

@contextmanager
def assignment(out, seconds):
    """Called inside the normal runner's exclusive VFIO lock, before any VM."""
    global _active, _lpss_device
    if not enabled():
        yield
        return
    if _active is not None:raise RuntimeError('nested Intel assignment')
    preflight()
    directory=out/'intel';directory.mkdir()
    lpss_bdf = _discover_lpss_touchpad_bdf() if lpss_i2c_enabled() else None
    with ownership.assigned(directory,seconds):
        _active=directory
        try:
            if lpss_bdf is not None:
                with _assign_lpss_group(lpss_bdf) as dev:
                    _lpss_device = dev
                    try:
                        yield
                    finally:
                        _lpss_device = None
            else:
                yield
        finally:_active=None

def gpu_device():
    return f'vfio-pci,host={ownership.DEVICE},bus=pcie.0,addr=0x6,x-igd-opregion=on,rombar=0,ats=off'

def arguments():
    if not enabled():return []
    if _active is None:raise RuntimeError('Intel arguments require active ownership')
    args = ['-device',gpu_device()]
    if _lpss_device is not None:
        args += ['-device', f'vfio-pci,host={_lpss_device},bus=pcie.0,addr=0x9,rombar=0']
    return args

WIRING_MODULE = '    module_path: boot():/intel.vbt\n    module_string: aluminos-intel-vbt-v1\n'

def stage_wiring(esp):
    if not enabled():
        return
    if _active is None:
        raise RuntimeError('missing Intel ownership for display wiring')
    data = (_active/'intel.vbt').read_bytes()
    if not data.startswith(b'$VBT') or not 32 <= len(data) <= 65535:
        raise ValueError('invalid host Intel VBT')
    (esp/'intel.vbt').write_bytes(data)
    with (esp/'limine.conf').open('a') as config:
        config.write(WIRING_MODULE)
    return data


def started(process):
    if not enabled():return
    if _active is None:raise RuntimeError('Intel QEMU requires active ownership')
    stat=Path(f'/proc/{process.pid}/stat')
    if not stat.exists() and process.poll() is not None:return
    ownership.write_json(_active/'qemu-owner.json',dict(pid=process.pid,start=stat.read_text().split()[21]))

def reaped(process):
    if not enabled():return
    if process.poll() is None:raise RuntimeError('cannot release live Intel QEMU owner')
    if _active is None:raise RuntimeError('Intel owner disappeared before QEMU exit')
    (_active/'qemu-owner.json').unlink(missing_ok=True)

def verify(serial, *, qualification=True):
    if not enabled():return dict(enabled=False)
    matches=re.findall(r'^AluminOS: Intel PCI ownership=flr id=8086:(7d51|b080) bdf=00:06\.0 bar0-bytes=(\d+) command=(\d+)$',serial,re.M)
    if len(matches)!=1 or matches[0][1:]!=('16777216','0'):raise ValueError('missing unique Intel PCI claim with DMA/decode disabled')
    pci_id = matches[0][0]
    is_ptl = pci_id == 'b080'
    guc_ver = '70.83.0' if is_ptl else '70.53.0'
    expected_fw = '372736' if is_ptl else '323584'
    expected_ads = '9461760' if is_ptl else '8417280'
    ggtt=re.findall(r'^AluminOS: Intel GGTT initialized table-bytes=(\d+) address-bytes=(\d+) readback=verified bme=admitted$',serial,re.M)
    if ggtt!=[('8388608','4294967296')]:raise ValueError('missing unique verified Intel GGTT initialization')
    backing=re.findall(rf'^AluminOS: Intel GuC backing version={re.escape(guc_ver)} firmware-bytes=(\d+) signature-bytes=(\d+) ggtt=02000000,02100000 upload=not-started$',serial,re.M)
    if backing!=[(expected_fw,'4096')]:raise ValueError('missing unique pinned GuC backing')
    discovery=re.findall(r'^AluminOS: Intel GuC discovery ads-bytes=(\d+) log-bytes=(\d+) params=verified engines=1 upload=not-started$',serial,re.M)
    if discovery!=[(expected_ads,'16384')]:raise ValueError('missing unique GuC discovery buffers')
    ready=re.findall(rf'^AluminOS: Intel GuC firmware=ready version={re.escape(guc_ver)} status=(0x[0-9a-f]+) submissions=0$',serial,re.M)
    if len(ready)!=1:raise ValueError('missing unique GuC READY status')
    status=int(ready[0],16)
    if status>0xffffffff or status&1 or (status>>8)&255!=0xf0 or status>>30!=2:
        raise ValueError('GuC is not running authenticated firmware')
    ct=re.findall(r'^AluminOS: Intel GuC CTB enabled bytes=(\d+) pat=(\d+)(?= |$)',serial,re.M)
    if ct!=[('24576','3')]:raise ValueError('missing unique coherent CTB registration')
    if not qualification:
        if 'AluminOS: Intel RCS registration=Reply' not in serial or 'AluminOS: Intel RCS disabled=Reply' not in serial:
            raise ValueError('missing Intel render context registration or retirement')
        if 'AluminOS: Intel RCS stream count=' in serial or 'AluminOS: Intel GuC CTB response=' in serial:
            raise ValueError('diagnostic render workload on ordinary desktop')
        return dict(enabled=True, guc_ready=True, rcs_registered=True, rcs_retired=True)
    config=verify_hwconfig(serial)
    verify_topology(serial,config[3],config[4],is_ptl=is_ptl)
    reply=re.findall(r'^AluminOS: Intel GuC CTB response=Reply \{ fence: (\d+), kind: Failure, data: (\d+), words: 2, next_head: (\d+) \} gpu-commands=0$',serial,re.M)
    if len(reply)!=1:raise ValueError('missing unique fenced CTB rejection')
    fence,error,head=map(int,reply[0])
    if not (0<fence<=65535 and 0<error<=0x0fffffff and head<4096):
        raise ValueError('invalid fenced CTB rejection')
    registered=re.findall(r'^AluminOS: Intel RCS registration=Reply \{ fence: (\d+), kind: Success, data: 0, words: 2, next_head: (\d+) \} context=1 scheduled=0$',serial,re.M)
    if len(registered)!=1:raise ValueError('missing unique RCS registration acknowledgement')
    reg_fence,reg_head=map(int,registered[0])
    if not (fence<reg_fence<=65535 and reg_head<4096):
        raise ValueError('invalid RCS registration acknowledgement')
    completed=re.findall(r'^AluminOS: Intel RCS scheduled=Reply \{ fence: (\d+), kind: Event, data: 4098, words: 4, next_head: (\d+) \} context=1 completion=0x51c0ffee high=0 gpu-commands=1 log-pending=(true|false)$',serial,re.M)
    if len(completed)!=1:raise ValueError('missing unique GPU PPGTT completion and scheduling event')
    fence,head,pending=completed[0]
    if int(fence)>65535 or not 0<=int(head)<4096:
        raise ValueError('invalid scheduling event CTB position')
    irq=re.findall(r'^AluminOS: Intel RCS IRQ count=(\d+) identity=0x80000001 msi=disabled source=masked$',serial,re.M)
    if irq!=['1']:raise ValueError('missing unique RCS user interrupt and MSI teardown')
    spaces=re.findall(r'^AluminOS: Intel RCS fence-gpu=0x07400000 space=ggtt batch-space=ppgtt$',serial,re.M)
    if len(spaces)!=1:raise ValueError('missing unique kernel fence and batch address spaces')
    repeated=re.findall(r'^AluminOS: Intel RCS repeat=(\d+) completion=(0x[0-9a-f]+) high=0 irq-count=1 identity=0x80000001 tail=(\d+) context=1$',serial,re.M)
    expected_repeated=[(str(i),hex(0x51c0ffee+i-1),str(i*160)) for i in (2,3)]
    if repeated!=expected_repeated:raise ValueError('missing ordered fresh repeated RCS completions')
    tlb=re.findall(r'^AluminOS: Intel RCS tlb-before=(\d+) sequence=(\d+) reply=Reply \{ fence: (\d+), kind: Event, data: 28673, words: 3, next_head: (\d+) \} mode=heavy cache-flush=1$',serial,re.M)
    if [event[0] for event in tlb]!=['2','3'] or not (reg_fence<int(tlb[0][1])<int(tlb[1][1])<=65535):
        raise ValueError('missing unique sequenced heavy TLB invalidations')
    if any(int(fence)>65535 or int(head)>=4096 for _,_,fence,head in tlb):
        raise ValueError('invalid TLB completion CTB position')
    remap=re.findall(r'^AluminOS: Intel RCS remap=(\d+) old-value=(0x[0-9a-f]+) disabled=Reply \{ fence: (\d+), kind: Event, data: 4098, words: 4, next_head: (\d+) \} resumed=Reply \{ fence: (\d+), kind: Event, data: 4098, words: 4, next_head: (\d+) \} ppgtt=cleaned backing=retained$',serial,re.M)
    if [(index,old) for index,old,*_ in remap]!=[('2','0xba7c0001'),('3','0xba7c0002')]:
        raise ValueError('missing unique PPGTT remaps with unchanged old targets')
    if any(max(int(df),int(rf))>65535 or max(int(dh),int(rh))>=4096 for _,_,df,dh,rf,rh in remap):
        raise ValueError('invalid remap scheduling CTB position')
    batches=re.findall(r'^AluminOS: Intel RCS batch=(\d+) value=(0x[0-9a-f]+) gpu=(0x[0-9a-f]+) ppgtt=read-only$',serial,re.M)
    expected_batches=[(str(i),hex(0xba7c0000+i),hex(0x101000+(i-1)*64)) for i in (1,2,3)]
    if batches!=expected_batches:raise ValueError('missing ordered independent PPGTT batch readbacks')
    stream=re.findall(r'^AluminOS: Intel RCS stream count=(\d+) sequence=(0x[0-9a-f]+) tail=(\d+) wraps=(\d+) fence-bits=64 irq=each batch-value=0xba7c0003$',serial,re.M)
    if stream!=[('40','0x100000028','2880','1')]:raise ValueError('missing bounded RCS stream, ring wrap and 64-bit completion')
    provider=re.findall(r'^AluminOS: Intel ANV provider address-space-switch=verified zero-bytes=8589934592 zero-ends=verified fallback=verified rebind=verified fence-irq=verified c-owner=not-started$',serial,re.M)
    if len(provider)!=1:raise ValueError('missing unique native ANV provider allocation, zero fallback and execution qualification')
    retired=re.findall(r'^AluminOS: Intel RCS disabled=Reply \{ fence: (\d+), kind: Event, data: 4098, words: 4, next_head: (\d+) \} deregistered=Reply \{ fence: (\d+), kind: Event, data: 17920, words: 3, next_head: (\d+) \} context=1 backing=retained$',serial,re.M)
    if len(retired)!=1:raise ValueError('missing unique RCS disable and deregistration events')
    disable_fence,disable_head,retire_fence,retire_head=map(int,retired[0])
    if max(disable_fence,retire_fence)>65535 or max(disable_head,retire_head)>=4096:
        raise ValueError('invalid retirement event CTB position')
    return dict(enabled=True,pci_claim=True,ggtt_readback=True,firmware_backing=True,guc_ready=True,hwconfig_readback=True,topology_readback=True,ctb_registered=True,ctb_exchange=True,rcs_registered=True,gpu_commands=True,rcs_irq=True,rcs_retired=True,rcs_batches=3,rcs_tlb=2,rcs_remaps=2,rcs_stream=40,rcs_wraps=1,anv_provider=True)

def verify_topology(serial,max_dss,max_eus,*,is_ptl=False):
    rows=re.findall(r'^AluminOS: Intel topology=Topology \{ raw: Raw \{ gmd: (\d+), geometry: (\d+), compute: (\d+), eu: (\d+) \}, arch: (\d+), release: (\d+), step: (\d+), geometry_dss: (\d+), compute_dss: (\d+), eu_mask: (\d+), total_eus: (\d+) \}$',serial,re.M)
    if len(rows)!=1:raise ValueError('missing unique Intel topology')
    gmd,geometry,compute,eu,*observed=map(int,rows[0])
    if any(n>=0xffffffff for n in (gmd,geometry,compute,eu)) or not geometry or not compute or not eu&255:
        raise ValueError('invalid topology fuse read')
    mask=(eu&255) if is_ptl else sum(3<<(2*bit) for bit in range(8) if eu&(1<<bit))
    count=(geometry|compute).bit_count()
    expected=[gmd>>22,(gmd>>14)&255,gmd&63,geometry.bit_count(),compute.bit_count(),mask,count*mask.bit_count()]
    expected_arch = 30 if is_ptl else 12
    if expected!=observed or expected[0]!=expected_arch or count>max_dss or mask.bit_count()>max_eus:
        raise ValueError('Intel topology disagrees with raw fuses or capacities')

def verify_hwconfig(serial):
    summaries=re.findall(r'^AluminOS: Intel GuC HWCONFIG bytes=(\d+) data=Summary \{ entries: (\d+), max_slices: (\d+), max_dss: (\d+), max_eus_per_dss: (\d+) \} response=verified$',serial,re.M)
    raw=re.findall(r'^AluminOS: Intel GuC HWCONFIG raw=([0-9a-f]+)$',serial,re.M)
    if len(summaries)!=1 or len(raw)!=1:raise ValueError('missing unique hardware configuration snapshot')
    expected=tuple(map(int,summaries[0]))
    if not 0<expected[0]<=65536 or len(raw[0])!=expected[0]*2 or expected[0]%4:
        raise ValueError('hardware configuration byte count')
    words=struct.unpack('<'+'I'*(expected[0]//4),bytes.fromhex(raw[0]))
    at=entries=0;capacity={}
    while at<len(words):
        if len(words)-at<2:raise ValueError('truncated hardware configuration header')
        key,length=words[at:at+2];at+=2
        if not key or not length or at+length>len(words):raise ValueError('invalid hardware configuration entry')
        slot = {1: 1, 2: 2, 70: 2, 3: 3, 71: 3}.get(key)
        if slot is not None:
            if slot in capacity or length!=1 or not words[at]:raise ValueError('ambiguous hardware capacity')
            capacity[slot]=words[at]
        entries+=1;at+=length
    observed=(expected[0],entries,capacity.get(1),capacity.get(2),capacity.get(3))
    if observed!=expected:raise ValueError('hardware configuration summary disagrees with raw bytes')
    return observed


def selected_extent(serial):
    modes = re.findall(r'^AluminOS: Intel HDMI selected=(\d+)x(\d+) clock-hz=\d+ pll=available scanout=not-started$', serial, re.M)
    if len(modes) != 1 or min(map(int, modes[0])) < 2:
        raise ValueError('missing unique Intel HDMI mode')
    return tuple(map(int, modes[0]))


def exercise_desktop(qmp, progress, deadline):
    """Exercise the native window through the selected absolute pointer."""
    width, height = selected_extent(progress())
    def send(events, marker):
        start = len(progress())
        qmp.call('input-send-event', {'events': events})
        end = min(deadline, time.monotonic() + 5)
        while time.monotonic() < end:
            if marker in progress()[start:]:
                return
            time.sleep(0.01)
        raise TimeoutError('Intel desktop input missing ' + marker)

    def move(x, y, bounds):
        events = [{'type': 'abs', 'data': {'axis': axis, 'value': round(pixel*32767/(extent-1))}}
                  for axis, pixel, extent in [('x', x, width), ('y', y, height)]]
        send(events, f'pointer={x},{y} bounds={bounds}')

    def button(down):
        send([{'type': 'btn', 'data': {'button': 'left', 'down': down}}],
             'Intel desktop capture=' + str(down).lower())

    move(230, 198, '200,180,360,240')
    button(True)
    move(310, 246, '280,228,360,240')
    button(False)
    move(635, 463, '280,228,360,240')
    button(True)
    move(699, 495, '280,228,424,272')
    button(False)


def verify_desktop(serial):
    lines = serial.splitlines()
    rows = [line for line in lines if line.startswith('AluminOS: Intel desktop presented=')]
    if not rows:
        if 'Intel primary surface live=' in serial or 'Intel display-power error=' in serial:
            raise ValueError('Intel display did not present the desktop')
        return None
    width, height = selected_extent(serial)
    states = []
    for index, row in enumerate(rows, 1):
        match = re.fullmatch(r'AluminOS: Intel desktop presented=(\d+) anv-pixels=(\d+) pointer=(-?\d+,-?\d+) bounds=(\d+,\d+,\d+,\d+)', row)
        if not match or int(match[1]) != index or int(match[2]) != width*height:
            raise ValueError('missing Intel frame or full ANV pixel comparison')
        states.append((match[3], match[4]))
    for state in [('-1,-1','200,180,360,240'), ('230,198','200,180,360,240'),
                  ('310,246','280,228,360,240'), ('635,463','280,228,360,240'),
                  ('699,495','280,228,424,272')]:
        if state not in states:
            raise ValueError('missing Intel cursor, move or resize frame')
        states = states[states.index(state)+1:]
    if lines.count(f'AluminOS: Intel desktop frames={len(rows)} shutdown=true') != 1:
        raise ValueError('Intel desktop final frame count mismatch')
    return {'frames': len(rows), 'compared_pixels_per_frame': width*height, 'move_resize': True}


def request_shutdown(qmp):
    keys=('ctrl','alt','delete')
    for down,group in ((True,keys),(False,reversed(keys))):
        qmp.call('input-send-event',{'events':[
            {'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}
            for key in group]})


def verify_runtime(returncode,serial):
    if returncode!=33:raise ValueError('Intel runtime did not exit through ordinary system shutdown')
    frame_markers=[
        'AluminOS: Intel ANV render generation=0 extent=64x64 pixels=4096 verified=1',
        'AluminOS: Intel ANV render generation=1 extent=96x64 pixels=6144 verified=1',
    ]
    lines=serial.splitlines()
    frames=[line for line in lines if line.startswith('AluminOS: Intel ANV render generation=')]
    if frames!=frame_markers*2:
        raise ValueError('expected both render generations from each of two Intel Vulkan clients')
    markers=[
        'AluminOS: Intel offscreen runtime=ready c-owner=verified gpu-value=0xc0a11c01 allocations=released triangle=verified',
        'AluminOS: Intel offscreen shutdown-command=ctrl-alt-delete',
        'AluminOS: Intel ANV instance=verified physical-devices=1 properties=verified logical-device=verified queue=verified destroyed=true',
        'AluminOS: Intel offscreen shutdown=verified context=retired input=joined',
        'AluminOS: EXT4 C program owner=stopped mount=clean',
    ]
    positions=[serial.rindex(frame_markers[-1])]
    for marker in markers:
        if serial.splitlines().count(marker)!=1:raise ValueError('missing unique Intel runtime stage: '+marker)
        positions.append(serial.index(marker))
    if positions!=sorted(positions):raise ValueError('Intel runtime shutdown order changed')
    returned=re.findall(r'^AluminOS: CXX entry=0 constructors=\d+ tls=\d+ thread=\d+ returned=true$',serial,re.M)
    if len(returned)!=1 or serial.index(returned[0])<positions[-1]:raise ValueError('native task did not retire after filesystem shutdown')
    if serial.splitlines().count('AluminOS: TEST PASS')!=1 or 'AluminOS: TEST FAIL' in serial:
        raise ValueError('Intel runtime failed final lifecycle validation')
    if serial.index('AluminOS: TEST PASS')<serial.index(returned[0]):raise ValueError('premature Intel runtime success')
    hardware=verify(serial)
    if not hardware.get('enabled'):raise ValueError('Intel runtime lacks device admission')
    return dict(anv_instance=True,anv_device=True,anv_queue=True,c_owner=True,gpu_callback=True,shutdown_command=True,context_retired=True,
                filesystem_shutdown=True,task_retired=True,triangle=True,hardware=hardware,desktop=verify_desktop(serial))
