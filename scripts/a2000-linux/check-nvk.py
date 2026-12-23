"""Exercise the guest Nova ICD through the public x86-64 Vulkan loader."""
from contextlib import ExitStack
import ctypes as ct
import os
import sys
import time

U32 = ct.c_uint32
U64 = ct.c_uint64
Ptr = ct.c_void_p
Header = [('type', U32), ('next', Ptr)]
BUFFER_SIZE = 256 * 1024
COPY_SIZE = 128 * 1024
SRC_OFFSET = 4096 - 4
DST_OFFSET = 2 * 4096 + 4
WIDTH, HEIGHT = 640, 384
IMAGE_BYTES = WIDTH * HEIGHT * 4
TIMEOUT_NS = 3_000_000_000
GROUPS, LOCAL_SIZE = 64, 64
WORDS = GROUPS * LOCAL_SIZE
GUARD = 4096
STORAGE_SIZE = WORDS * 4 + 2 * GUARD


class App(ct.Structure):
    _fields_ = Header + [('name', ct.c_char_p), ('version', U32), ('engine', ct.c_char_p),
                         ('engine_version', U32), ('api', U32)]


class Instance(ct.Structure):
    _fields_ = Header + [('flags', U32), ('app', ct.POINTER(App)), ('layer_count', U32),
                         ('layers', Ptr), ('extension_count', U32), ('extensions', Ptr)]


class Drm(ct.Structure):
    _fields_ = Header + [('has_primary', U32), ('has_render', U32)] + [
        (field, ct.c_int64) for field in ('card_major', 'card_minor', 'major', 'minor')]


class Pci(ct.Structure):
    _fields_ = Header + [(field, U32) for field in ('domain', 'bus', 'device', 'function')]


class Driver(ct.Structure):
    _fields_ = Header + [('id', U32), ('name', ct.c_char * 256), ('info', ct.c_char * 256),
                         ('conformance', ct.c_uint8 * 4)]


class Properties(ct.Structure):
    # The limits and sparse properties following deviceName are opaque here.
    _fields_ = Header + [('api', U32), ('version', U32), ('vendor', U32), ('device', U32),
                         ('kind', U32), ('name', ct.c_char * 256), ('tail', ct.c_uint64 * 256)]


class Family(ct.Structure):
    _fields_ = [('flags', U32), ('count', U32), ('timestamp_bits', U32), ('granularity', U32 * 3)]


class QueueInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('family', U32), ('count', U32),
                         ('priorities', ct.POINTER(ct.c_float))]


class DeviceInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('queue_count', U32), ('queues', ct.POINTER(QueueInfo)),
                         ('layer_count', U32), ('layers', Ptr), ('extension_count', U32),
                         ('extensions', Ptr), ('features', Ptr)]


class MemoryType(ct.Structure):
    _fields_ = [('flags', U32), ('heap', U32)]


class Heap(ct.Structure):
    _fields_ = [('size', U64), ('flags', U32)]


class Memory(ct.Structure):
    _fields_ = [('type_count', U32), ('types', MemoryType * 32),
                ('heap_count', U32), ('heaps', Heap * 16)]


class BufferInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('size', U64), ('usage', U32), ('sharing', U32),
                         ('family_count', U32), ('families', Ptr)]


class Requirements(ct.Structure):
    _fields_ = [('size', U64), ('alignment', U64), ('type_bits', U32)]


class Allocation(ct.Structure):
    _fields_ = Header + [('size', U64), ('index', U32)]


class PoolInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('family', U32)]


class Commands(ct.Structure):
    _fields_ = Header + [('pool', Ptr), ('level', U32), ('count', U32)]


class Begin(ct.Structure):
    _fields_ = Header + [('flags', U32), ('inheritance', Ptr)]


class Copy(ct.Structure):
    _fields_ = [('src', U64), ('dst', U64), ('size', U64)]


class Barrier(ct.Structure):
    _fields_ = Header + [('src_access', U32), ('dst_access', U32)]


class FenceInfo(ct.Structure):
    _fields_ = Header + [('flags', U32)]


class Submit(ct.Structure):
    _fields_ = Header + [('wait_count', U32), ('waits', Ptr), ('stages', Ptr),
                         ('count', U32), ('commands', ct.POINTER(Ptr)),
                         ('signal_count', U32), ('signals', Ptr)]


class TimelineFeature(ct.Structure):
    _fields_ = Header + [('enabled', U32)]


class SemaphoreType(ct.Structure):
    _fields_ = Header + [('kind', U32), ('initial', U64)]


class SemaphoreInfo(ct.Structure):
    _fields_ = Header + [('flags', U32)]


class TimelineSubmit(ct.Structure):
    _fields_ = Header + [('wait_count', U32), ('wait_values', ct.POINTER(U64)),
                         ('signal_count', U32), ('signal_values', ct.POINTER(U64))]


class SemaphoreWait(ct.Structure):
    _fields_ = Header + [('flags', U32), ('count', U32), ('semaphores', ct.POINTER(Ptr)),
                         ('values', ct.POINTER(U64))]


class ShaderModuleInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('size', ct.c_size_t), ('code', ct.POINTER(U32))]


class Binding(ct.Structure):
    _fields_ = [('binding', U32), ('kind', U32), ('count', U32), ('stages', U32), ('samplers', Ptr)]


class SetLayoutInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('count', U32), ('bindings', ct.POINTER(Binding))]


class PoolSize(ct.Structure):
    _fields_ = [('kind', U32), ('count', U32)]


class DescriptorPoolInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('sets', U32), ('count', U32), ('sizes', ct.POINTER(PoolSize))]


class DescriptorAllocation(ct.Structure):
    _fields_ = Header + [('pool', Ptr), ('count', U32), ('layouts', ct.POINTER(Ptr))]


class DescriptorBuffer(ct.Structure):
    _fields_ = [('buffer', Ptr), ('offset', U64), ('size', U64)]


class WriteDescriptor(ct.Structure):
    _fields_ = Header + [('dest', Ptr), ('binding', U32), ('element', U32), ('count', U32),
                         ('kind', U32), ('images', Ptr), ('buffers', ct.POINTER(DescriptorBuffer)),
                         ('views', Ptr)]


class PipelineLayoutInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('count', U32), ('layouts', ct.POINTER(Ptr)),
                         ('range_count', U32), ('ranges', Ptr)]


class ShaderStage(ct.Structure):
    _fields_ = Header + [('flags', U32), ('stage', U32), ('module', Ptr), ('name', ct.c_char_p),
                         ('specialization', Ptr)]


class ComputePipelineInfo(ct.Structure):
    _fields_ = Header + [('flags', U32), ('stage', ShaderStage), ('layout', Ptr), ('base', Ptr),
                         ('index', ct.c_int32)]


class Capabilities(ct.Structure):
    _fields_ = [('minimum', U32), ('maximum', U32), ('current', U32 * 2),
                ('smallest', U32 * 2), ('largest', U32 * 2), ('layers', U32),
                ('transforms', U32), ('transform', U32), ('alpha', U32), ('usage', U32)]


class Format(ct.Structure):
    _fields_ = [('format', U32), ('space', U32)]


class Swapchain(ct.Structure):
    _fields_ = Header + [('flags', U32), ('surface', Ptr), ('minimum', U32), ('format', U32),
                         ('space', U32), ('extent', U32 * 2), ('layers', U32), ('usage', U32),
                         ('sharing', U32), ('family_count', U32), ('families', Ptr),
                         ('transform', U32), ('alpha', U32), ('mode', U32), ('clipped', U32),
                         ('old', Ptr)]


class ImageBarrier(ct.Structure):
    _fields_ = Header + [('src_access', U32), ('dst_access', U32), ('old', U32), ('new', U32),
                         ('src_family', U32), ('dst_family', U32), ('image', Ptr),
                         ('subresources', U32 * 5)]


class ImageCopy(ct.Structure):
    _fields_ = [('offset', U64), ('row', U32), ('height', U32), ('layers', U32 * 4),
                ('origin', ct.c_int32 * 3), ('extent', U32 * 3)]


class Present(ct.Structure):
    _fields_ = Header + [('wait_count', U32), ('waits', Ptr), ('count', U32),
                         ('chains', ct.POINTER(Ptr)), ('indices', ct.POINTER(U32)), ('results', Ptr)]


def bind_device(vk, timeline=False, compute=False):
    def bind(name, result, *args):
        fn = getattr(vk, name)
        fn.argtypes = args
        fn.restype = result

    bind('vkGetPhysicalDeviceQueueFamilyProperties', None, Ptr, ct.POINTER(U32), ct.POINTER(Family))
    bind('vkGetPhysicalDeviceMemoryProperties', None, Ptr, ct.POINTER(Memory))
    bind('vkGetDeviceQueue', None, Ptr, U32, U32, ct.POINTER(Ptr))
    for kind, info in [('Device', DeviceInfo), ('Buffer', BufferInfo),
                       ('CommandPool', PoolInfo), ('Fence', FenceInfo)]:
        bind('vkCreate' + kind, ct.c_int, Ptr, ct.POINTER(info), Ptr, ct.POINTER(Ptr))
        if kind == 'Device':
            bind('vkDestroyDevice', None, Ptr, Ptr)
        else:
            bind('vkDestroy' + kind, None, Ptr, Ptr, Ptr)
    bind('vkGetBufferMemoryRequirements', None, Ptr, Ptr, ct.POINTER(Requirements))
    bind('vkAllocateMemory', ct.c_int, Ptr, ct.POINTER(Allocation), Ptr, ct.POINTER(Ptr))
    bind('vkFreeMemory', None, Ptr, Ptr, Ptr)
    bind('vkBindBufferMemory', ct.c_int, Ptr, Ptr, Ptr, U64)
    bind('vkMapMemory', ct.c_int, Ptr, Ptr, U64, U64, U32, ct.POINTER(Ptr))
    bind('vkUnmapMemory', None, Ptr, Ptr)
    bind('vkAllocateCommandBuffers', ct.c_int, Ptr, ct.POINTER(Commands), ct.POINTER(Ptr))
    bind('vkBeginCommandBuffer', ct.c_int, Ptr, ct.POINTER(Begin))
    bind('vkCmdCopyBuffer', None, Ptr, Ptr, Ptr, U32, ct.POINTER(Copy))
    bind('vkCmdPipelineBarrier', None, Ptr, U32, U32, U32, U32, ct.POINTER(Barrier), U32, Ptr, U32, Ptr)
    bind('vkEndCommandBuffer', ct.c_int, Ptr)
    bind('vkQueueSubmit', ct.c_int, Ptr, U32, ct.POINTER(Submit), Ptr)
    bind('vkWaitForFences', ct.c_int, Ptr, U32, ct.POINTER(Ptr), U32, U64)
    if timeline:
        bind('vkCreateSemaphore', ct.c_int, Ptr, ct.POINTER(SemaphoreInfo), Ptr, ct.POINTER(Ptr))
        bind('vkDestroySemaphore', None, Ptr, Ptr, Ptr)
        bind('vkGetSemaphoreCounterValue', ct.c_int, Ptr, Ptr, ct.POINTER(U64))
        bind('vkWaitSemaphores', ct.c_int, Ptr, ct.POINTER(SemaphoreWait), U64)
    if compute:
        for kind, info in [('ShaderModule', ShaderModuleInfo), ('DescriptorSetLayout', SetLayoutInfo),
                           ('DescriptorPool', DescriptorPoolInfo), ('PipelineLayout', PipelineLayoutInfo)]:
            bind('vkCreate' + kind, ct.c_int, Ptr, ct.POINTER(info), Ptr, ct.POINTER(Ptr))
            bind('vkDestroy' + kind, None, Ptr, Ptr, Ptr)
        bind('vkAllocateDescriptorSets', ct.c_int, Ptr, ct.POINTER(DescriptorAllocation), ct.POINTER(Ptr))
        bind('vkUpdateDescriptorSets', None, Ptr, U32, ct.POINTER(WriteDescriptor), U32, Ptr)
        bind('vkCreateComputePipelines', ct.c_int, Ptr, Ptr, U32, ct.POINTER(ComputePipelineInfo),
             Ptr, ct.POINTER(Ptr))
        bind('vkDestroyPipeline', None, Ptr, Ptr, Ptr)
        bind('vkCmdBindPipeline', None, Ptr, U32, Ptr)
        bind('vkCmdBindDescriptorSets', None, Ptr, U32, Ptr, U32, U32, ct.POINTER(Ptr), U32, Ptr)
        bind('vkCmdDispatch', None, Ptr, U32, U32, U32)
    bind('vkGetPhysicalDeviceSurfaceSupportKHR', ct.c_int, Ptr, U32, Ptr, ct.POINTER(U32))
    bind('vkGetPhysicalDeviceSurfaceCapabilitiesKHR', ct.c_int, Ptr, Ptr, ct.POINTER(Capabilities))
    bind('vkGetPhysicalDeviceSurfaceFormatsKHR', ct.c_int, Ptr, Ptr, ct.POINTER(U32), ct.POINTER(Format))
    bind('vkCreateSwapchainKHR', ct.c_int, Ptr, ct.POINTER(Swapchain), Ptr, ct.POINTER(Ptr))
    bind('vkDestroySwapchainKHR', None, Ptr, Ptr, Ptr)
    bind('vkGetSwapchainImagesKHR', ct.c_int, Ptr, Ptr, ct.POINTER(U32), ct.POINTER(Ptr))
    bind('vkAcquireNextImageKHR', ct.c_int, Ptr, Ptr, U64, Ptr, Ptr, ct.POINTER(U32))
    bind('vkCmdCopyBufferToImage', None, Ptr, Ptr, Ptr, U32, U32, ct.POINTER(ImageCopy))
    bind('vkQueuePresentKHR', ct.c_int, Ptr, ct.POINTER(Present))
    bind('vkQueueWaitIdle', ct.c_int, Ptr)


def checked(fn, *args):
    result = fn(*args)
    if result:
        raise RuntimeError(f'{fn.__name__} failed {result}')


def check_present(fn, *args):
    # Suboptimal is a successful acquire/present. A compositor configure can
    # arrive during these two frames even when the pixel extent stays fixed.
    result = fn(*args)
    if result not in (0, 1000001003):  # VK_SUCCESS, VK_SUBOPTIMAL_KHR
        raise RuntimeError(f'{fn.__name__} failed {result}')


def transfer_family(families):
    for index, family in enumerate(families):
        # TRANSFER, with neither GRAPHICS nor COMPUTE.
        if family.count and family.flags & 7 == 4:
            return index
    raise RuntimeError('no dedicated Vulkan transfer queue')


def memory_type(props, bits):
    # HOST_VISIBLE | HOST_COHERENT, preferring HOST_CACHED.
    for mask in (0x0e, 0x06):
        for i in range(props.type_count):
            if bits & (1 << i) and props.types[i].flags & mask == mask:
                return i
    raise RuntimeError('no compatible coherent host-visible Vulkan memory')


def buffer(vk, device, props, usage, buffers, allocations, size=BUFFER_SIZE):
    info = BufferInfo(type=12, size=size, usage=usage)
    obj, memory, address = Ptr(), Ptr(), Ptr()
    checked(vk.vkCreateBuffer, device, ct.byref(info), None, ct.byref(obj))
    buffers.callback(vk.vkDestroyBuffer, device, obj, None)
    req = Requirements()
    vk.vkGetBufferMemoryRequirements(device, obj, ct.byref(req))
    index = memory_type(props, req.type_bits)
    alloc = Allocation(type=5, size=req.size, index=index)
    checked(vk.vkAllocateMemory, device, ct.byref(alloc), None, ct.byref(memory))
    allocations.callback(vk.vkFreeMemory, device, memory, None)
    checked(vk.vkBindBufferMemory, device, obj, memory, 0)
    checked(vk.vkMapMemory, device, memory, 0, size, 0, ct.byref(address))
    allocations.callback(vk.vkUnmapMemory, device, memory)
    if not address:
        raise RuntimeError('null Vulkan mapping')
    return obj, address


def compare(src, dst, original, initial):
    if src != original:
        raise RuntimeError('Vulkan copy changed source')
    end = DST_OFFSET + COPY_SIZE
    if dst[:DST_OFFSET] != initial[:DST_OFFSET] or dst[end:] != initial[end:]:
        raise RuntimeError('Vulkan copy changed destination outside region')
    if dst[DST_OFFSET:end] != original[SRC_OFFSET:SRC_OFFSET + COPY_SIZE]:
        raise RuntimeError('Vulkan copy data mismatch')


def commands(vk, device, family, objects):
    pool, cmd = Ptr(), Ptr()
    info = PoolInfo(type=39, family=family)
    checked(vk.vkCreateCommandPool, device, ct.byref(info), None, ct.byref(pool))
    objects.callback(vk.vkDestroyCommandPool, device, pool, None)
    alloc = Commands(type=40, pool=pool, count=1)
    checked(vk.vkAllocateCommandBuffers, device, ct.byref(alloc), ct.byref(cmd))
    checked(vk.vkBeginCommandBuffer, cmd, ct.byref(Begin(type=42)))
    return cmd


def new_fence(vk, device, objects):
    fence = Ptr()
    checked(vk.vkCreateFence, device, ct.byref(FenceInfo(type=8)), None, ct.byref(fence))
    objects.callback(vk.vkDestroyFence, device, fence, None)
    return fence


def wait_fence(vk, device, fence):
    status = vk.vkWaitForFences(device, 1, ct.byref(fence), 1, TIMEOUT_NS)
    if status:
        # A command buffer may still be pending. Destroying its pool or
        # freeing the allocations is invalid. End this guest probe process.
        print(f'vkWaitForFences failed {status}', file=sys.stderr, flush=True)
        os._exit(1)


def submit_and_wait(vk, device, queue, cmd, objects):
    checked(vk.vkEndCommandBuffer, cmd)
    fence = new_fence(vk, device, objects)
    submit = Submit(type=4, count=1, commands=ct.pointer(cmd))
    checked(vk.vkQueueSubmit, queue, 1, ct.byref(submit), fence)
    wait_fence(vk, device, fence)


def record_copy(vk, cmd, src, dst, region):
    vk.vkCmdCopyBuffer(cmd, src, dst, 1, ct.byref(region))
    # Make TRANSFER_WRITE visible to HOST_READ before the completion signal.
    barrier = Barrier(type=46, src_access=0x1000, dst_access=0x2000)
    vk.vkCmdPipelineBarrier(cmd, 0x1000, 0x4000, 0, 1, ct.byref(barrier), 0, None, 0, None)


def source_pattern(seed=0):
    return b''.join((((i * 0x9e3779b1) & 0xffffffff) ^ seed).to_bytes(4, 'little')
                    for i in range(BUFFER_SIZE // 4))


def transfer(vk, physical, device, family, queue):
    props = Memory()
    vk.vkGetPhysicalDeviceMemoryProperties(physical, ct.byref(props))
    with ExitStack() as allocations, ExitStack() as objects:
        src, a = buffer(vk, device, props, 1, objects, allocations)
        dst, b = buffer(vk, device, props, 2, objects, allocations)
        original = source_pattern()
        initial = b'\xa5' * BUFFER_SIZE
        ct.memmove(a, original, BUFFER_SIZE)
        ct.memmove(b, initial, BUFFER_SIZE)

        cmd = commands(vk, device, family, objects)
        record_copy(vk, cmd, src, dst, Copy(SRC_OFFSET, DST_OFFSET, COPY_SIZE))
        submit_and_wait(vk, device, queue, cmd, objects)
        compare(ct.string_at(a, BUFFER_SIZE), ct.string_at(b, BUFFER_SIZE), original, initial)


def wayland_window(stack, request):
    sdl = ct.CDLL('libSDL3.so.0')

    def bind(name, result, *args):
        fn = getattr(sdl, name)
        fn.argtypes = args
        fn.restype = result

    bind('SDL_Init', ct.c_bool, U32)
    bind('SDL_Quit', None)
    bind('SDL_GetError', ct.c_char_p)
    bind('SDL_GetCurrentVideoDriver', ct.c_char_p)
    bind('SDL_CreateWindow', Ptr, ct.c_char_p, ct.c_int, ct.c_int, U64)
    bind('SDL_DestroyWindow', None, Ptr)
    bind('SDL_PumpEvents', None)
    bind('SDL_Vulkan_GetInstanceExtensions', ct.POINTER(ct.c_char_p), ct.POINTER(U32))
    bind('SDL_Vulkan_CreateSurface', ct.c_bool, Ptr, Ptr, Ptr, ct.POINTER(Ptr))
    bind('SDL_Vulkan_DestroySurface', None, Ptr, Ptr, Ptr)
    if not sdl.SDL_Init(0x20):  # SDL_INIT_VIDEO
        raise RuntimeError(f'SDL_Init failed {sdl.SDL_GetError()!r}')
    stack.callback(sdl.SDL_Quit)
    if sdl.SDL_GetCurrentVideoDriver() != b'wayland':
        raise RuntimeError('SDL did not select Wayland')
    # SDL_WINDOW_VULKAN | SDL_WINDOW_BORDERLESS. The fixed client area
    # provides exact screenshot coordinates without client-side decorations.
    window = sdl.SDL_CreateWindow(b'Nova / NVK transfer', WIDTH, HEIGHT, 0x10000010)
    if not window:
        raise RuntimeError(f'SDL_CreateWindow failed {sdl.SDL_GetError()!r}')
    stack.callback(sdl.SDL_DestroyWindow, window)
    count = U32()
    names = sdl.SDL_Vulkan_GetInstanceExtensions(ct.byref(count))
    if not names or not {b'VK_KHR_surface', b'VK_KHR_wayland_surface'} <= set(names[:count.value]):
        raise RuntimeError('missing Wayland Vulkan instance extensions')
    request.extension_count = count.value
    request.extensions = ct.cast(names, Ptr)
    return sdl, window


def swapchain(vk, physical, device, surface, objects):
    caps, count = Capabilities(), U32()
    checked(vk.vkGetPhysicalDeviceSurfaceCapabilitiesKHR, physical, surface, ct.byref(caps))
    if (not caps.usage & 2 or not caps.alpha & 3 or
            any(caps.current[i] not in (0xffffffff, n) or
                not caps.smallest[i] <= n <= caps.largest[i]
                for i, n in enumerate((WIDTH, HEIGHT)))):
        raise RuntimeError(f'incompatible surface {caps.current[:]} usage={caps.usage} alpha={caps.alpha}')
    get = vk.vkGetPhysicalDeviceSurfaceFormatsKHR
    checked(get, physical, surface, ct.byref(count), None)
    formats = (Format * count.value)()
    checked(get, physical, surface, ct.byref(count), formats)
    # BGRA8 UNORM or sRGB, both display the exact bytes copied to the image.
    choices = [f.format for f in formats[:count.value] if f.space == 0]
    fmt = next((f for f in (44, 50) if f in choices), None)
    if fmt is None:
        raise RuntimeError(f'BGRA8 not available in {choices}')
    info = Swapchain(type=1000001000, surface=surface, minimum=caps.minimum,
                     format=fmt, extent=(WIDTH, HEIGHT), layers=1, usage=2,
                     transform=caps.transform, alpha=1 if caps.alpha & 1 else 2, mode=2)
    chain = Ptr()
    checked(vk.vkCreateSwapchainKHR, device, ct.byref(info), None, ct.byref(chain))
    objects.callback(vk.vkDestroySwapchainKHR, device, chain, None)
    checked(vk.vkGetSwapchainImagesKHR, device, chain, ct.byref(count), None)
    images = (Ptr * count.value)()
    checked(vk.vkGetSwapchainImagesKHR, device, chain, ct.byref(count), images)
    print(f'A2000: NVK swapchain images={count.value} format={fmt}', flush=True)
    return chain, images[:count.value]


def pattern(frame):
    # BGRA8. Swap both the shapes and the direction of the chevrons so
    # screenshots distinguish a stale frame from a channel-order error.
    pixels = bytearray(b'\x20\x18\x10\xff' * (WIDTH * HEIGHT))

    def span(y, x, half, rgb):
        lo = 4 * (y * WIDTH + x - half)
        hi = 4 * (y * WIDTH + x + half + 1)
        pixels[lo:hi] = (rgb | 0xff000000).to_bytes(4, 'little') * (2 * half + 1)

    left, right, direction = (160, 480, 1) if frame == 1 else (480, 160, -1)
    for y in range(-108, 109):
        row = HEIGHT // 2 + y
        span(row, right, 108 - abs(y), 0x20c8e0)
        if abs(y) <= 100:
            span(row, left, int((100 ** 2 - y ** 2) ** 0.5), 0xff7030)
        if abs(y) <= 32:
            for x in (-12, 12):
                span(row, 320 + direction * (x + 16 - abs(y)), 5, 0xf3fbff)
    return bytes(pixels)


def draw_frame(vk, device, queue, family, chain, images, src, objects):
    # Fence waits keep both submissions strictly ordered and allow the
    # staging buffer to be reused without a second transfer queue.
    index = U32()
    acquired = new_fence(vk, device, objects)
    check_present(vk.vkAcquireNextImageKHR, device, chain, TIMEOUT_NS, None, acquired, ct.byref(index))
    wait_fence(vk, device, acquired)
    cmd = commands(vk, device, family, objects)
    barrier = ImageBarrier(type=45, dst_access=0x1000, new=7, src_family=0xffffffff,
                           dst_family=0xffffffff, image=images[index.value],
                           subresources=(1, 0, 1, 0, 1))
    # UNDEFINED -> TRANSFER_DST_OPTIMAL -> PRESENT_SRC_KHR.
    vk.vkCmdPipelineBarrier(cmd, 1, 0x1000, 0, 0, None, 0, None, 1, ct.byref(barrier))
    region = ImageCopy(layers=(1, 0, 0, 1), extent=(WIDTH, HEIGHT, 1))
    vk.vkCmdCopyBufferToImage(cmd, src, images[index.value], 7, 1, ct.byref(region))
    barrier.src_access, barrier.dst_access = 0x1000, 0
    barrier.old, barrier.new = 7, 1000001002
    vk.vkCmdPipelineBarrier(cmd, 0x1000, 0x2000, 0, 0, None, 0, None, 1, ct.byref(barrier))
    submit_and_wait(vk, device, queue, cmd, objects)
    present = Present(type=1000001001, count=1, chains=ct.pointer(chain), indices=ct.pointer(index))
    check_present(vk.vkQueuePresentKHR, queue, ct.byref(present))
    checked(vk.vkQueueWaitIdle, queue)


def wayland(vk, physical, device, family, queue, sdl, surface):
    deadline = time.monotonic() + 300
    runtime = os.environ['XDG_RUNTIME_DIR']
    props = Memory()
    vk.vkGetPhysicalDeviceMemoryProperties(physical, ct.byref(props))
    with ExitStack() as allocations, ExitStack() as objects:
        chain, images = swapchain(vk, physical, device, surface, objects)
        src, address = buffer(vk, device, props, 1, objects, allocations, IMAGE_BYTES)
        for frame in (1, 2):
            ct.memmove(address, pattern(frame), IMAGE_BYTES)
            draw_frame(vk, device, queue, family, chain, images, src, objects)
            sdl.SDL_PumpEvents()
            with open(f'{runtime}/nvk-frame-{frame}', 'x') as marker:
                marker.write('ready\n')
            print(f'A2000: NVK PRESENT frame={frame}', flush=True)
            while time.monotonic() < deadline:
                sdl.SDL_PumpEvents()
                if os.path.exists(f'{runtime}/nvk-stop'):
                    if frame == 1:
                        raise RuntimeError('Wayland check stopped before frame 2')
                    return
                if frame == 1 and os.path.exists(f'{runtime}/nvk-next'):
                    break
                time.sleep(0.02)
            else:
                raise TimeoutError('Wayland frame handshake timed out')


def device_family(vk, physical, compute=False):
    count = U32()
    vk.vkGetPhysicalDeviceQueueFamilyProperties(physical, ct.byref(count), None)
    families = (Family * count.value)()
    vk.vkGetPhysicalDeviceQueueFamilyProperties(physical, ct.byref(count), families)
    if compute:
        if not count.value or not families[0].count or not families[0].flags & 2:
            raise RuntimeError('NVK family 0 lacks a Vulkan compute queue')
        return 0
    return transfer_family(families[:count.value])


def open_device(vk, physical, family, resources, surface=None, timeline=False, count=1):
    priorities = (ct.c_float * count)(*([1.0] * count))
    q = QueueInfo(type=2, family=family, count=count, priorities=priorities)
    info = DeviceInfo(type=3, queue_count=1, queues=ct.pointer(q))
    if timeline:
        feature = TimelineFeature(type=1000207000, enabled=1)
        info.next = ct.addressof(feature)
    if surface:
        supported = U32()
        checked(vk.vkGetPhysicalDeviceSurfaceSupportKHR, physical, family, surface, ct.byref(supported))
        if not supported.value:
            raise RuntimeError(f'queue family {family} does not support presentation')
        extensions = (ct.c_char_p * 1)(b'VK_KHR_swapchain')
        info.extension_count = 1
        info.extensions = ct.cast(extensions, Ptr)
    device, queue = Ptr(), Ptr()
    checked(vk.vkCreateDevice, physical, ct.byref(info), None, ct.byref(device))
    resources.callback(vk.vkDestroyDevice, device, None)
    vk.vkGetDeviceQueue(device, family, 0, ct.byref(queue))
    if not queue:
        raise RuntimeError('null Vulkan transfer queue')
    return device, queue


def check_device(vk, physical, copy, sdl=None, surface=None):
    bind_device(vk)
    family = device_family(vk, physical)
    with ExitStack() as resources:
        device, queue = open_device(vk, physical, family, resources, surface)
        print(f'A2000: NVK DEVICE PASS family={family}', flush=True)
        if copy:
            transfer(vk, physical, device, family, queue)
        if surface:
            wayland(vk, physical, device, family, queue, sdl, surface)
    if copy:
        print(f'A2000: NVK COPY PASS bytes={COPY_SIZE} family={family} src={SRC_OFFSET} dst={DST_OFFSET}')


def check_compute(original, actual, rounds=1):
    if actual[:GUARD] != original[:GUARD] or actual[-GUARD:] != original[-GUARD:]:
        raise RuntimeError('Vulkan compute changed storage buffer guard bytes')
    source = memoryview(original)[GUARD:-GUARD].cast('I')
    result = memoryview(actual)[GUARD:-GUARD].cast('I')
    if len(source) != WORDS or len(result) != WORDS:
        raise RuntimeError('unexpected compute buffer size')
    for i, word in enumerate(source):
        expected = word
        for _ in range(rounds):
            expected = ((expected * 1664525 + 1013904223) & 0xffffffff) ^ (i << 12)
        if result[i] != expected:
            raise RuntimeError(f'compute word {i} is {result[i]:#x}, expected {expected:#x}')


def compute_pipeline(vk, device, storage, objects):
    def create(kind, info):
        handle = Ptr()
        checked(getattr(vk, 'vkCreate' + kind), device, ct.byref(info), None, ct.byref(handle))
        objects.callback(getattr(vk, 'vkDestroy' + kind), device, handle, None)
        return handle

    # One storage descriptor, visible only to the compute stage.
    binding = Binding(kind=7, count=1, stages=0x20)
    schema = create('DescriptorSetLayout', SetLayoutInfo(type=32, count=1, bindings=ct.pointer(binding)))
    size = PoolSize(kind=7, count=1)
    pool = create('DescriptorPool', DescriptorPoolInfo(type=33, sets=1, count=1, sizes=ct.pointer(size)))
    alloc = DescriptorAllocation(type=34, pool=pool, count=1, layouts=ct.pointer(schema))
    descriptors = Ptr()
    checked(vk.vkAllocateDescriptorSets, device, ct.byref(alloc), ct.byref(descriptors))
    region = DescriptorBuffer(buffer=storage, offset=GUARD, size=WORDS * 4)
    write = WriteDescriptor(type=35, dest=descriptors, count=1, kind=7, buffers=ct.pointer(region))
    vk.vkUpdateDescriptorSets(device, 1, ct.byref(write), 0, None)

    layout = create('PipelineLayout', PipelineLayoutInfo(type=30, count=1, layouts=ct.pointer(schema)))
    with open(os.path.join(os.path.dirname(__file__), 'check-nvk.spv'), 'rb') as stream:
        code = stream.read()
    if len(code) < 20 or len(code) % 4 or code[:4] != b'\x03\x02\x23\x07':
        raise RuntimeError('invalid compute SPIR-V')
    words = (U32 * (len(code) // 4)).from_buffer_copy(code)
    shader = create('ShaderModule', ShaderModuleInfo(type=16, size=len(code), code=words))
    stage = ShaderStage(type=18, stage=0x20, module=shader, name=b'main')
    info = ComputePipelineInfo(type=29, stage=stage, layout=layout, index=-1)
    pipeline = Ptr()
    checked(vk.vkCreateComputePipelines, device, None, 1, ct.byref(info), None, ct.byref(pipeline))
    objects.callback(vk.vkDestroyPipeline, device, pipeline, None)
    return pipeline, layout, descriptors


def submit_dependent(vk, device, family, primary, cmd, objects):
    """Submit work on the alias before submitting its dependency on queue zero."""
    alias, sem = Ptr(), Ptr()
    vk.vkGetDeviceQueue(device, family, 1, ct.byref(alias))
    if not alias or alias.value == primary.value:
        raise RuntimeError('missing independent second graphics queue')
    kind = SemaphoreType(type=1000207002, kind=1)
    info = SemaphoreInfo(type=9, next=ct.addressof(kind))
    checked(vk.vkCreateSemaphore, device, ct.byref(info), None, ct.byref(sem))
    objects.callback(vk.vkDestroySemaphore, device, sem, None)
    checked(vk.vkEndCommandBuffer, cmd)
    fence = new_fence(vk, device, objects)
    point, stage = ct.pointer(U64((1 << 32) + 1)), U32(0x10000)  # ALL_COMMANDS
    wait = TimelineSubmit(type=1000207003, wait_count=1, wait_values=point)
    consume = Submit(type=4, next=ct.addressof(wait), wait_count=1, waits=ct.addressof(sem),
                     stages=ct.addressof(stage), count=1, commands=ct.pointer(cmd))
    signal = TimelineSubmit(type=1000207003, signal_count=1, signal_values=point)
    produce = Submit(type=4, next=ct.addressof(signal), signal_count=1, signals=ct.addressof(sem))
    checked(vk.vkQueueSubmit, alias, 1, ct.byref(consume), fence)
    status = vk.vkWaitForFences(device, 1, ct.byref(fence), 1, 0)
    checked(vk.vkQueueSubmit, primary, 1, ct.byref(produce), None)
    wait_fence(vk, device, fence)
    checked(vk.vkQueueWaitIdle, primary)
    checked(vk.vkQueueWaitIdle, alias)
    if status != 2:  # VK_TIMEOUT
        raise RuntimeError(f'queue dependency did not block compute, status={status}')
    print('A2000: NVK QUEUES PASS family=0 wait=1 signal=0 point=4294967297')


def compute(vk, physical):
    bind_device(vk, timeline=True, compute=True)
    family = device_family(vk, physical, compute=True)
    props = Memory()
    vk.vkGetPhysicalDeviceMemoryProperties(physical, ct.byref(props))
    with ExitStack() as devices, ExitStack() as allocations, ExitStack() as objects:
        device, queue = open_device(vk, physical, family, devices, timeline=True, count=2)
        print(f'A2000: NVK DEVICE PASS family={family}', flush=True)
        storage, address = buffer(vk, device, props, 0x20, objects, allocations, STORAGE_SIZE)
        original = source_pattern(0xa2000001)[:STORAGE_SIZE]
        ct.memmove(address, original, STORAGE_SIZE)
        pipeline, layout, descriptors = compute_pipeline(vk, device, storage, objects)
        cmd = commands(vk, device, family, objects)
        vk.vkCmdBindPipeline(cmd, 1, pipeline)
        vk.vkCmdBindDescriptorSets(cmd, 1, layout, 0, 1, ct.byref(descriptors), 0, None)
        vk.vkCmdDispatch(cmd, GROUPS, 1, 1)
        # COMPUTE_SHADER / SHADER_WRITE -> HOST / HOST_READ before the fence.
        barrier = Barrier(type=46, src_access=0x40, dst_access=0x2000)
        vk.vkCmdPipelineBarrier(cmd, 0x800, 0x4000, 0, 1, ct.byref(barrier), 0, None, 0, None)
        submit_dependent(vk, device, family, queue, cmd, objects)
        check_compute(original, ct.string_at(address, STORAGE_SIZE))
        # Prepare before submission so the VA snapshot can stay unchanged.
        # A non-idempotent chain longer than the FIFO catches missing work,
        # duplicate execution and a fence signalled before the last write.
        batch = [commands(vk, device, family, objects) for _ in range(33)]
        for cmd in batch:
            barrier.dst_access = 0x60  # SHADER_READ | SHADER_WRITE
            vk.vkCmdPipelineBarrier(cmd, 0x800, 0x800, 0, 1, ct.byref(barrier), 0, None, 0, None)
            vk.vkCmdBindPipeline(cmd, 1, pipeline)
            vk.vkCmdBindDescriptorSets(cmd, 1, layout, 0, 1, ct.byref(descriptors), 0, None)
            vk.vkCmdDispatch(cmd, GROUPS, 1, 1)
            if cmd is batch[-1]:
                barrier.dst_access = 0x2000
                vk.vkCmdPipelineBarrier(cmd, 0x800, 0x4000, 0, 1, ct.byref(barrier), 0, None, 0, None)
            checked(vk.vkEndCommandBuffer, cmd)
        for cmd in batch:
            submit = Submit(type=4, count=1, commands=ct.pointer(cmd))
            checked(vk.vkQueueSubmit, queue, 1, ct.byref(submit), None)
        fence = new_fence(vk, device, objects)
        checked(vk.vkQueueSubmit, queue, 0, None, fence)
        wait_fence(vk, device, fence)
        check_compute(original, ct.string_at(address, STORAGE_SIZE), 1 + len(batch))
        print(f'A2000: NVK chained compute PASS submissions={len(batch)}')
    print(f'A2000: NVK COMPUTE PASS family={family} groups={GROUPS} local={LOCAL_SIZE} '
          f'words={WORDS} guard={GUARD}')


class TransferClient:
    def __init__(self, vk, physical, family, props, index, devices, allocations, objects):
        self.device, self.queue = open_device(vk, physical, family, devices, timeline=True)
        self.src, self.a = buffer(vk, self.device, props, 1, objects, allocations)
        self.dst, self.b = buffer(vk, self.device, props, 2, objects, allocations)
        self.original = source_pattern((0xa2000001, 0x5dfffffe)[index])
        self.expected = bytearray([0xa5 if index == 0 else 0x5a]) * BUFFER_SIZE
        ct.memmove(self.a, self.original, BUFFER_SIZE)
        ct.memmove(self.b, bytes(self.expected), BUFFER_SIZE)
        self.point = 0
        self.timeline = Ptr()
        kind = SemaphoreType(type=1000207002, kind=1, initial=0)
        info = SemaphoreInfo(type=9, next=ct.addressof(kind))
        checked(vk.vkCreateSemaphore, self.device, ct.byref(info), None, ct.byref(self.timeline))
        objects.callback(vk.vkDestroySemaphore, self.device, self.timeline, None)

    def copy(self, vk, family, objects, offset, size, point):
        cmd = commands(vk, self.device, family, objects)
        region = Copy(SRC_OFFSET + offset, DST_OFFSET + offset, size)
        record_copy(vk, cmd, self.src, self.dst, region)
        checked(vk.vkEndCommandBuffer, cmd)
        value = ct.pointer(U64(point))
        signal = TimelineSubmit(type=1000207003, signal_count=1, signal_values=value)
        submit = Submit(type=4, next=ct.addressof(signal), count=1, commands=ct.pointer(cmd),
                        signal_count=1, signals=ct.addressof(self.timeline))
        checked(vk.vkQueueSubmit, self.queue, 1, ct.byref(submit), None)
        wait = SemaphoreWait(type=1000207004, count=1, semaphores=ct.pointer(self.timeline), values=value)
        status = vk.vkWaitSemaphores(self.device, ct.byref(wait), TIMEOUT_NS)
        if status:
            # As with fence timeouts, the queue might still own these buffers.
            print(f'vkWaitSemaphores point={point} failed {status}', file=sys.stderr, flush=True)
            os._exit(1)
        self.point = point
        self.expected[region.dst:region.dst + size] = self.original[region.src:region.src + size]

    def verify(self, vk, index):
        counter = U64()
        checked(vk.vkGetSemaphoreCounterValue, self.device, self.timeline, ct.byref(counter))
        if counter.value != self.point:
            raise RuntimeError(f'device {index} timeline {counter.value}, expected {self.point}')
        if ct.string_at(self.a, BUFFER_SIZE) != self.original:
            raise RuntimeError(f'device {index} source changed')
        if ct.string_at(self.b, BUFFER_SIZE) != self.expected:
            raise RuntimeError(f'device {index} destination mismatch at timeline {self.point}')


def isolation(vk, physical):
    bind_device(vk, timeline=True)
    family = device_family(vk, physical)
    props = Memory()
    vk.vkGetPhysicalDeviceMemoryProperties(physical, ct.byref(props))
    with ExitStack() as devices, ExitStack() as allocations, ExitStack() as objects:
        clients = [TransferClient(vk, physical, family, props, i, devices, allocations, objects)
                   for i in range(2)]
        if clients[0].device.value == clients[1].device.value:
            raise RuntimeError('duplicate logical Vulkan device')
        for i, client in enumerate(clients):
            client.verify(vk, i)
        # Match the low 32 bits on both timelines. Alternate clients without
        # recycling their allocations, preserving the previous copy as a guard.
        for step, size in enumerate((65536, 32768, 49152, 16384)):
            active = step % 2
            point = ((active + 1) << 32) + 1 + step // 2
            clients[active].copy(vk, family, objects, (step // 2) * COPY_SIZE, size, point)
            for i, client in enumerate(clients):
                client.verify(vk, i)
        for client in clients:
            checked(vk.vkQueueWaitIdle, client.queue)
    print(f'A2000: NVK ISOLATION PASS devices=2 family={family} copies=4 order=ABAB '
          f'timeline={clients[0].point},{clients[1].point}')


def verify(props, driver, drm, pci, dev):
    bdf = f'{pci.domain:04x}:{pci.bus:02x}:{pci.device:02x}.{pci.function}'
    if (props.vendor != 0x10de or props.device != 0x2531 or props.kind != 2 or
            b'RTX A2000' not in props.name or driver.id != 24 or driver.name != b'NVK' or
            not drm.has_render or (drm.major, drm.minor) != (os.major(dev), os.minor(dev)) or
            bdf not in os.path.realpath(f'/sys/dev/char/{drm.major}:{drm.minor}').split('/')):
        raise RuntimeError(f'unexpected Vulkan device {props.name!r} {driver.name!r} '
                           f'{drm.major}:{drm.minor} {bdf}')
    print(f'A2000: NVK ENUM PASS pci={bdf} render={drm.major}:{drm.minor} '
          f'driver={driver.name.decode()} device={props.name.decode()} Mesa={driver.info.decode()}')


def enumerate_device(dev, mode=None):
    vk = ct.CDLL('libvulkan.so.1')
    vk.vkCreateInstance.argtypes = [ct.POINTER(Instance), Ptr, ct.POINTER(Ptr)]
    vk.vkEnumeratePhysicalDevices.argtypes = [Ptr, ct.POINTER(U32), ct.POINTER(Ptr)]
    vk.vkGetPhysicalDeviceProperties2.argtypes = [Ptr, ct.POINTER(Properties)]
    vk.vkGetPhysicalDeviceProperties2.restype = None
    vk.vkDestroyInstance.argtypes = [Ptr, Ptr]
    vk.vkDestroyInstance.restype = None
    app = App(name=b'Nova enumeration', api=(1 << 22) | (3 << 12))
    request = Instance(type=1, app=ct.pointer(app))
    instance = Ptr()
    with ExitStack() as stack:
        sdl, surface = None, Ptr()
        if mode == '--wayland':
            sdl, window = wayland_window(stack, request)
        checked(vk.vkCreateInstance, ct.byref(request), None, ct.byref(instance))
        stack.callback(vk.vkDestroyInstance, instance, None)
        if sdl:
            if not sdl.SDL_Vulkan_CreateSurface(window, instance, None, ct.byref(surface)):
                raise RuntimeError(f'SDL_Vulkan_CreateSurface failed {sdl.SDL_GetError()!r}')
            stack.callback(sdl.SDL_Vulkan_DestroySurface, instance, surface, None)
        count = U32(1)
        device = Ptr()
        result = vk.vkEnumeratePhysicalDevices(instance, ct.byref(count), ct.byref(device))
        if result or count.value != 1 or not device:
            raise RuntimeError(f'vkEnumeratePhysicalDevices returned {result} count={count.value}')
        drm = Drm(type=1000353000)
        pci = Pci(type=1000212000, next=ct.addressof(drm))
        driver = Driver(type=1000196000, next=ct.addressof(pci))
        props = Properties(type=1000059001, next=ct.addressof(driver))
        vk.vkGetPhysicalDeviceProperties2(device, ct.byref(props))
        verify(props, driver, drm, pci, dev)
        if mode == '--isolation':
            isolation(vk, device)
        elif mode == '--compute':
            compute(vk, device)
        elif mode:
            check_device(vk, device, mode == '--transfer', sdl, surface)
    if mode == '--wayland':
        print(f'A2000: NVK WAYLAND PASS frames=2 size={WIDTH}x{HEIGHT}')


if __name__ == '__main__':
    modes = ('--create-device', '--transfer', '--wayland', '--isolation', '--compute')
    if len(sys.argv) != 2 and (len(sys.argv) != 3 or sys.argv[2] not in modes):
        raise SystemExit(f'usage: check-nvk.py RENDER_NODE [{"|".join(modes)}]')
    enumerate_device(os.stat(sys.argv[1]).st_rdev, sys.argv[2] if len(sys.argv) == 3 else None)
