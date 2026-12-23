"""Probe the experimental x86_64 Nova render uAPI in Linux 5c47761b4044."""
from contextlib import ExitStack, contextmanager
import ctypes as ct
import errno
import fcntl
import mmap
import os
import sys


class Info(ct.Structure):
    _fields_ = [('id', ct.c_uint32), ('size', ct.c_uint32), ('data', ct.c_uint64)]


class Gpu(ct.Structure):
    _fields_ = [
        ('architecture', ct.c_uint32), ('chipid', ct.c_uint32),
        ('vram_size', ct.c_uint64), ('vram_bar_size', ct.c_uint64),
        ('gpu_name', ct.c_char * 64), ('gpu_short_name', ct.c_char * 64),
        ('gpu_gid', ct.c_uint8 * 16),
    ]


class Gem(ct.Structure):
    _fields_ = [('handle', ct.c_uint32), ('pad', ct.c_uint32), ('size', ct.c_uint64)]


class Local(ct.Structure):
    _fields_ = [('size', ct.c_uint64), ('handle', ct.c_uint32), ('flags', ct.c_uint32)]


class Copy(ct.Structure):
    _fields_ = [('src_handle', ct.c_uint32), ('dst_handle', ct.c_uint32),
                ('src_offset', ct.c_uint64), ('dst_offset', ct.c_uint64),
                ('bytes', ct.c_uint32), ('flags', ct.c_uint32)]


class Close(ct.Structure):
    _fields_ = [('handle', ct.c_uint32), ('pad', ct.c_uint32)]


# include/uapi/drm/{nova_drm,drm}.h. The Nova requests are DRM_IOWR,
# generic GEM_CLOSE is DRM_IOW. GEM_MAP returns the mmap offset in the size slot.
INFO = 0xc0106440
GEM_CREATE = 0xc0106441
GEM_INFO = 0xc0106442
GEM_MAP = 0xc0106443
GEM_COPY = 0xc0206444
LOCAL = 0xc0106446
GEM_CLOSE = 0x40086409
COPY_MAX = 128 * 1024


# xf86drm.h. Both drmDevice unions contain pointers only. Access their
# PCI members only after checking bustype.
DRM_NODE_RENDER = 2
DRM_BUS_PCI = 0


class PciBus(ct.Structure):
    _fields_ = [('domain', ct.c_uint16), ('bus', ct.c_uint8),
                ('dev', ct.c_uint8), ('func', ct.c_uint8)]


class PciDevice(ct.Structure):
    _fields_ = [('vendor_id', ct.c_uint16), ('device_id', ct.c_uint16),
                ('subvendor_id', ct.c_uint16), ('subdevice_id', ct.c_uint16),
                ('revision_id', ct.c_uint8)]


class DrmDevice(ct.Structure):
    _fields_ = [('nodes', ct.POINTER(ct.c_char_p)), ('available_nodes', ct.c_int),
                ('bustype', ct.c_int), ('businfo', ct.POINTER(PciBus)),
                ('deviceinfo', ct.POINTER(PciDevice))]


DevicePtr = ct.POINTER(DrmDevice)


def _render_pci(ptr, dev_id):
    if not ptr or not ptr.contents.available_nodes & (1 << DRM_NODE_RENDER):
        return None
    device = ptr.contents
    path = device.nodes[DRM_NODE_RENDER] if device.nodes else None
    if not path or os.stat(path).st_rdev != dev_id:
        return None
    if device.bustype != DRM_BUS_PCI or not device.businfo or not device.deviceinfo:
        raise RuntimeError(f'{path!r} missing libdrm PCI information, bus={device.bustype}')
    card = device.deviceinfo.contents
    if (card.vendor_id, card.device_id) != (0x10de, 0x2531):
        raise RuntimeError(f'unexpected PCI ID {card.vendor_id:04x}:{card.device_id:04x}')
    bus = device.businfo.contents
    return f'{bus.domain:04x}:{bus.bus:02x}:{bus.dev:02x}.{bus.func}'


def discover(fd):
    drm = ct.CDLL('libdrm.so.2')
    devices = ct.POINTER(DevicePtr)
    drm.drmGetDevices2.argtypes = [ct.c_uint32, devices, ct.c_int]
    drm.drmGetDevices2.restype = ct.c_int
    drm.drmGetDeviceFromDevId.argtypes = [ct.c_uint64, ct.c_uint32, devices]
    drm.drmGetDeviceFromDevId.restype = ct.c_int
    drm.drmFreeDevices.argtypes = [devices, ct.c_int]
    drm.drmFreeDevices.restype = None
    drm.drmFreeDevice.argtypes = [devices]
    drm.drmFreeDevice.restype = None

    dev_id = os.fstat(fd).st_rdev
    number = f'{os.major(dev_id)}:{os.minor(dev_id)}'
    capacity = drm.drmGetDevices2(0, None, 0)
    found = (DevicePtr * max(capacity, 0))()
    count = drm.drmGetDevices2(0, found, capacity) if capacity > 0 else capacity
    direct = DevicePtr()
    status = drm.drmGetDeviceFromDevId(dev_id, 0, ct.pointer(direct))
    try:
        print(f'A2000: LIBDRM render={number} drmGetDevices2={count} drmGetDeviceFromDevId={status}')
        if count <= 0 or status != 0:
            raise RuntimeError('libdrm device discovery failed')
        pci = _render_pci(direct, dev_id)
        if not pci:
            raise RuntimeError('drmGetDeviceFromDevId returned the wrong render node')
        matches = [bdf for i in range(count) if (bdf := _render_pci(found[i], dev_id))]
        if matches != [pci]:
            raise RuntimeError(f'drmGetDevices2 returned {matches}, expected [{pci}]')
        if pci not in os.path.realpath(f'/sys/dev/char/{number}').split('/'):
            raise RuntimeError(f'libdrm PCI address {pci} does not match sysfs for {number}')
    finally:
        if status == 0:
            drm.drmFreeDevice(ct.pointer(direct))
        if count > 0:
            drm.drmFreeDevices(found, count)
    print(f'A2000: LIBDRM PASS pci={pci} id=10de:2531 render={number}')


def clock(fd):
    def sample():
        ns = ct.c_uint64()
        req = Info(2, ct.sizeof(ns), ct.addressof(ns))
        fcntl.ioctl(fd, INFO, req)
        if req.size != 8:
            raise RuntimeError('invalid PTIMER size')
        return ns.value
    first, last = sample(), sample()
    if not 0 < first < last:
        raise RuntimeError(f'invalid PTIMER samples {first}, {last}')
    print(f'A2000: PTIMER PASS delta={last-first}')


def check(fd):
    info = Info(id=0)  # DRM_NOVA_INFO_GPU, NULL pointer queries size.
    fcntl.ioctl(fd, INFO, info)
    gpu = Gpu()
    if info.size != ct.sizeof(gpu):
        raise RuntimeError(f'unexpected Nova GPU info size {info.size}')
    info.data = ct.addressof(gpu)
    fcntl.ioctl(fd, INFO, info)
    if info.size != ct.sizeof(gpu) or (gpu.architecture, gpu.chipid) != (0x17, 0x176):
        raise RuntimeError('expected complete Ampere GA106 information')
    if not gpu.vram_size or not gpu.vram_bar_size or b'RTX A2000' not in gpu.gpu_name:
        raise RuntimeError('missing RTX A2000 or memory information')
    print(f'A2000: INFO {gpu.gpu_name.decode()} GA106 vram={gpu.vram_size} bar1={gpu.vram_bar_size}')

    page = os.sysconf('SC_PAGE_SIZE')
    create = Gem(size=page + 1)
    fcntl.ioctl(fd, GEM_CREATE, create)
    if not create.handle:
        raise RuntimeError('GEM_CREATE returned a null handle')
    try:
        query = Gem(handle=create.handle)
        fcntl.ioctl(fd, GEM_INFO, query)
        if query.size != 2 * page:
            raise RuntimeError(f'unexpected page-aligned GEM size {query.size}')
    finally:
        fcntl.ioctl(fd, GEM_CLOSE, Close(handle=create.handle))
    try:
        fcntl.ioctl(fd, GEM_INFO, Gem(handle=create.handle))
    except OSError as error:
        if error.errno != errno.ENOENT:
            raise
    else:
        raise RuntimeError('GEM_INFO accepted a closed handle')
    print(f'A2000: GEM requested={page + 1} size={query.size} closed=ENOENT')


class RenderInfo(ct.Structure):
    _fields_ = [(name, ct.c_uint32) for name in (
        'eng3d', 'compute', 'copy', 'gpfifo', 'eng2d', 'm2mf', 'nvdec', 'gpc_mask',
        'gpc_count', 'tpc_count', 'sm_count', 'sm', 'sm_per_tpc', 'max_warps_per_sm',
    )] + [('tpc_masks', ct.c_uint32 * 32)]


def inventory(fd):
    info = Info(id=1)
    fcntl.ioctl(fd, INFO, info)
    render = RenderInfo()
    if info.size != ct.sizeof(render):
        raise RuntimeError(f'unexpected render info size {info.size}')
    info.data = ct.addressof(render)
    fcntl.ioctl(fd, INFO, info)
    if (info.size != ct.sizeof(render) or render.gpc_count != render.gpc_mask.bit_count() or
            not render.gpc_count or render.sm != 86 or not render.sm_per_tpc or
            not render.max_warps_per_sm or render.sm_count != render.tpc_count * render.sm_per_tpc or
            render.tpc_count != sum(mask.bit_count() for mask in render.tpc_masks) or
            any(bool(mask) != bool(render.gpc_mask & (1 << i)) for i, mask in enumerate(render.tpc_masks)) or
            (render.eng3d, render.compute, render.copy, render.gpfifo) != (0xc797, 0xc7c0, 0xc7b5, 0xc56f)):
        raise RuntimeError('inconsistent GA106 topology or classes')
    print(f'A2000: TOPOLOGY PASS SM={render.sm} SMs={render.sm_count} GPCs={render.gpc_count} '
          f'TPCs={render.tpc_count} warps={render.max_warps_per_sm} NVDEC={render.nvdec:#x}')


def mapping(fd, path):
    page = os.sysconf('SC_PAGE_SIZE')
    obj = Gem(size=page + 1)
    fcntl.ioctl(fd, GEM_CREATE, obj)

    def rejected(node, flags, expected):
        try:
            fcntl.ioctl(node, GEM_MAP, Gem(handle=obj.handle, pad=flags))
        except OSError as error:
            if error.errno == expected:
                return
            raise
        raise RuntimeError('accepted invalid GEM_MAP')

    try:
        request = Gem(handle=obj.handle)
        fcntl.ioctl(fd, GEM_MAP, request)
        offset = request.size
        if not offset or offset % page:
            raise RuntimeError('invalid mmap offset')
        rejected(fd, 1, errno.EINVAL)
        with open(path, 'r+b', buffering=0) as other:
            rejected(other.fileno(), 0, errno.ENOENT)
        with mmap.mmap(fd, page * 2, offset=offset) as a, mmap.mmap(fd, page * 2, offset=offset) as b:
            if any(a[:]):
                raise RuntimeError('new GEM storage was not zeroed')
            a[page - 1:page + 2] = b'GPU'
            if b[page - 1:page + 2] != b'GPU':
                raise RuntimeError('mappings disagree across the page boundary')
    finally:
        fcntl.ioctl(fd, GEM_CLOSE, Close(handle=obj.handle))
    rejected(fd, 0, errno.ENOENT)
    print('A2000: GEM_MAP PASS shared=2 foreign=ENOENT closed=ENOENT')


@contextmanager
def copy_buffer(fd, size):
    obj = Gem(size=size)
    fcntl.ioctl(fd, GEM_CREATE, obj)
    try:
        query = Gem(handle=obj.handle)
        fcntl.ioctl(fd, GEM_MAP, query)
        with mmap.mmap(fd, size, offset=query.size) as data:
            yield obj.handle, data
    finally:
        fcntl.ioctl(fd, GEM_CLOSE, Close(handle=obj.handle))


def check_prime(fd, path):
    page = os.sysconf('SC_PAGE_SIZE')
    fcntl.ioctl(fd, 0x644f)
    def file_id(node):
        value = ct.c_uint64()
        fcntl.ioctl(node, 0xc0086458, value)
        return value.value

    with copy_buffer(fd, page) as (handle, original), open(path, 'r+b', buffering=0) as other:
        with os.fdopen(os.dup(fd), 'rb') as duplicate:
            if file_id(fd) != file_id(duplicate) or file_id(fd) == file_id(other):
                raise RuntimeError('R615 file identity must follow the open file description')
        for layout in (0, 1):
            surface = (ct.c_uint32 * 6)(0, layout | 0x100, page * 2, 0, 0, 0)
            fcntl.ioctl(fd, 0xc018644b, surface)
            try:
                if surface[1] != layout:
                    raise RuntimeError('R615 shmem layout or compression mismatch')
                bad_fd = ct.c_int(other.fileno())
                export = (ct.c_uint64 * 3)(surface[0], ct.addressof(bad_fd), 4)
                try:
                    fcntl.ioctl(fd, 0xc018644d, export)
                except OSError as exc:
                    if exc.errno != errno.EINVAL:
                        raise
                else:
                    raise RuntimeError('R615 exported GEM to an unrelated file')
            finally:
                fcntl.ioctl(fd, GEM_CLOSE, Close(handle=surface[0]))
        prime = (ct.c_uint32 * 3)(handle, os.O_CLOEXEC | os.O_RDWR, 0)
        fcntl.ioctl(fd, 0xc00c642d, prime)
        try:
            prime[0] = prime[1] = 0
            fcntl.ioctl(other, 0xc00c642e, prime)
        finally:
            os.close(prime[2])
        identity = (ct.c_uint32 * 2)(prime[0], 0)
        fcntl.ioctl(other, 0xc008644e, identity)
        if identity[1] != 1:
            raise RuntimeError('R615 did not recognize imported PRIME handle')
        query = Gem(handle=prime[0])
        fcntl.ioctl(other, 0xc010644a, query)
        with mmap.mmap(other.fileno(), page, offset=query.size) as shared:
            shared[:4] = b'PRIM'
            if original[:4] != b'PRIM':
                raise RuntimeError('cross-file PRIME alias lost')
        fcntl.ioctl(other, GEM_CLOSE, Close(handle=prime[0]))
        fcntl.ioctl(other, 0xc008644e, identity)
        if identity[1] != 0x7fffffff:
            raise RuntimeError('R615 recognized a closed handle')
    print('A2000: R615 PRIME PASS shared=2 closed=unknown')


def check_copy(fd, path):
    page = os.sysconf('SC_PAGE_SIZE')
    size = COPY_MAX + 2 * page
    spans = [(page - 4, page + 4, COPY_MAX), (size - 4, 0, 4),
             (page + 8, page - 4, page + 8), (0, size - page, page)]
    with ExitStack() as stack:
        buffers = [stack.enter_context(copy_buffer(fd, size)) for _ in range(4)]
        # Distinct words expose stale pages. Alternate two pairs of live BOs
        # and verify all four immediately on return from the synchronous ioctl.
        pattern = b''.join(((i * 0x9e3779b1) & 0xffffffff).to_bytes(4, 'little')
                           for i in range(size // 4 + 2 * len(spans)))
        copies = 0
        for start, target, length in spans:
            for index in (0, 2):
                src, a = buffers[index]
                dst, b = buffers[index + 1]
                offset = copies * 4
                a[:] = pattern[offset:offset + size]
                b[:] = bytes([0xa5 ^ copies]) * size
                expected = [data[:] for _, data in buffers]
                expected[index + 1] = b[:target] + a[start:start + length] + b[target + length:]
                fcntl.ioctl(fd, GEM_COPY, Copy(src, dst, start, target, length))
                for i, (_, data) in enumerate(buffers):
                    if data[:] != expected[i]:
                        raise RuntimeError(f'GEM_COPY mismatch BO={i} src={start} dst={target} bytes={length}')
                copies += 1

        rejected = 0

        def reject(node, request, code):
            nonlocal rejected
            try:
                fcntl.ioctl(node, GEM_COPY, request)
            except OSError as error:
                if error.errno != code:
                    raise
            else:
                raise RuntimeError(f'accepted invalid GEM_COPY {bytes(request).hex()}')
            if any(data[:] != expected[i] for i, (_, data) in enumerate(buffers)):
                raise RuntimeError('invalid GEM_COPY modified a BO')
            rejected += 1

        src, dst = buffers[0][0], buffers[1][0]
        overflow = (1 << 64) - 4
        for start, target, length in [(0, 0, 0), (0, 0, 6), (0, 0, COPY_MAX + 4),
                                      (2, 0, 4), (0, 2, 4), (size - 4, 0, 8),
                                      (0, size - 4, 8), (overflow, 0, 8), (0, overflow, 8)]:
            reject(fd, Copy(src, dst, start, target, length), errno.EINVAL)
        reject(fd, Copy(src, dst, 0, 0, 4, 1), errno.EINVAL)
        reject(fd, Copy(src, src, 0, 4, 4), errno.EINVAL)
        with copy_buffer(fd, page) as (closed, _):
            pass
        reject(fd, Copy(closed, dst, 0, 0, 4), errno.ENOENT)
        reject(fd, Copy(src, closed, 0, 0, 4), errno.ENOENT)
        # GEM handles are file-local and their numeric values may coincide.
        with open(path, 'r+b', buffering=0) as other, copy_buffer(other.fileno(), page) as (own, data):
            foreign = next(h for h, _ in buffers if h != own)
            data[:] = b'\x5a' * page
            reject(other.fileno(), Copy(own, foreign, 0, 0, 4), errno.ENOENT)
            reject(other.fileno(), Copy(foreign, own, 0, 0, 4), errno.ENOENT)
            if data[:] != b'\x5a' * page:
                raise RuntimeError('foreign GEM_COPY modified the other file')
    print(f'A2000: GEM_COPY PASS pairs=2 copies={copies} max={COPY_MAX} rejected={rejected}')


def check_raw_images(fd):
    page = ct.c_uint32()
    info = Info(id=4, size=ct.sizeof(page), data=ct.addressof(page))
    fcntl.ioctl(fd, INFO, info)
    if page.value not in (0, 65536):
        raise RuntimeError(f'unexpected raw page size {page.value}')
    for size, flags in [(4096, 0x108), (65536, 0x109), (65536, 0x10f)]:
        try:
            fcntl.ioctl(fd, LOCAL, Local(size, 0, flags))
        except OSError as error:
            if error.errno != errno.EINVAL:
                raise
        else:
            raise RuntimeError('invalid raw allocation accepted')
    if not page.value:
        return
    for kind in (8, 10, 11, 12, 13, 14):
        obj = Local(page.value, 0, 0x100 | kind)
        fcntl.ioctl(fd, LOCAL, obj)
        try:
            mapping = fcntl.ioctl(fd, LOCAL, Local(0, obj.handle, 3))
        except OSError as error:
            if error.errno != errno.EINVAL:
                raise
        else:
            os.close(mapping)
            raise RuntimeError('compressed image exported to CPU')
        finally:
            fcntl.ioctl(fd, LOCAL, Local(0, obj.handle, 1))
    print('A2000: RAW VRAM PASS kinds=6 page=65536 export=EINVAL')


def check_aperture(fd):
    page = os.sysconf('SC_PAGE_SIZE')
    size = 17 * page
    for _ in range(2):
        obj = Local(size, 0, 2)
        fcntl.ioctl(fd, LOCAL, obj)
        try:
            mapping = fcntl.ioctl(fd, LOCAL, Local(0, obj.handle, 3))
            try:
                if os.get_inheritable(mapping):
                    raise RuntimeError('BAR1 fd missing CLOEXEC')
                for length, flags in [(page, mmap.MAP_SHARED), (size, mmap.MAP_PRIVATE)]:
                    try:
                        mmap.mmap(mapping, length, flags=flags).close()
                    except OSError as e:
                        if e.errno != errno.EINVAL:
                            raise
                    else:
                        raise RuntimeError('BAR1 accepted invalid mapping')
                view = mmap.mmap(mapping, size, flags=mmap.MAP_SHARED, trackfd=False)
                try:
                    mmap.mmap(mapping, size, flags=mmap.MAP_SHARED).close()
                except OSError as e:
                    if e.errno != errno.EBUSY:
                        raise
                else:
                    raise RuntimeError('BAR1 accepted duplicate mmap')
            finally:
                os.close(mapping)
        finally:
            fcntl.ioctl(fd, LOCAL, Local(0, obj.handle, 1))
        # The VMA pins the allocation independently of the handle and fd.
        with view:
            if view[:4] != bytes(4) or view[-4:] != bytes(4):
                raise RuntimeError('BAR1 allocation was not cleared')
            view[:4] = b'head'
            view[-4:] = b'tail'
            if view[:4] != b'head' or view[-4:] != b'tail':
                raise RuntimeError('BAR1 readback mismatch after handle release')
    print(f'A2000: BAR1 PASS size={size} lifetime=VMA')


def check_fdinfo(fd):
    def parse():
        text = open(f'/proc/self/fdinfo/{fd}', 'r', encoding='utf-8').read()
        fields = {}
        for line in text.splitlines():
            if ':' in line:
                k, v = line.split(':', 1)
                fields[k.strip()] = v.strip()
        return fields

    before = parse()
    for key in ('drm-driver', 'drm-memory-vram', 'drm-resident-vram', 'drm-memory-system'):
        if key not in before:
            raise RuntimeError(f'Missing {key} in fdinfo: {before}')
    v0 = int(before['drm-memory-vram'].split()[0])
    size = 1 << 20
    obj = Local(size, 0, 0)
    fcntl.ioctl(fd, LOCAL, obj)
    try:
        during = parse()
        v1 = int(during['drm-memory-vram'].split()[0])
        if v1 < v0 + (size // 1024):
            raise RuntimeError(f'fdinfo VRAM did not grow: before={v0} KiB during={v1} KiB')
    finally:
        fcntl.ioctl(fd, LOCAL, Local(0, obj.handle, 1))
    after = parse()
    v2 = int(after['drm-memory-vram'].split()[0])
    if v2 != v0:
        raise RuntimeError(f'fdinfo VRAM did not return to baseline: before={v0} after={v2}')
    print(f'A2000: FDINFO PASS driver={before["drm-driver"]} base_kib={v0} peak_kib={v1}')


if __name__ == '__main__':
    compat = '--rm-compat' in sys.argv[2:]
    if compat:
        sys.argv.remove('--rm-compat')
        INFO, GEM_CREATE, GEM_INFO, GEM_MAP, GEM_COPY, LOCAL = (
            cmd + 0x40 for cmd in (INFO, GEM_CREATE, GEM_INFO, GEM_MAP, GEM_COPY, LOCAL))
    with open(sys.argv[1], 'r+b', buffering=0) as node:
        if compat:
            info = (ct.c_uint32 * 9)()
            fcntl.ioctl(node.fileno(), 0xc0246443, info)
            if info[0] != 0x100 or info[1] or info[2] != 0:
                raise RuntimeError(f'Unexpected R615 DRM identity {list(info)}')
            print(f'A2000: R615 DRM gpu={info[0]:#x} primary={info[2]}')
            check_prime(node.fileno(), sys.argv[1])
        check(node.fileno())
        clock(node.fileno())
        mapping(node.fileno(), sys.argv[1])
        inventory(node.fileno())
        discover(node.fileno())
        if sys.argv[2:] == ['--gem-copy']:
            check_copy(node.fileno(), sys.argv[1])
            check_aperture(node.fileno())
            check_raw_images(node.fileno())
            check_fdinfo(node.fileno())
    print('A2000: UAPI PASS')
