"""Compile the two affected functions from a pinned NVK checkout in isolation."""
import os
import nvk_uploads as uploads
from pathlib import Path
import shlex
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SRC = Path(os.environ.get('NVK_SOURCE', HERE.parents[1] / 'target/mesa/host-source/src/nouveau/vulkan'))


def between(text, first, last):
    return text[text.index(first):text.index(last, text.index(first))]


def fixture(folder):
    # Exercise the actual pinned heap initialization, type flags and allocator
    # preference in generated C without depending on a full Mesa build.
    (folder / 'nvk_physical_device.h').write_text('''
#include <assert.h>
#include <stdbool.h>
#include <vulkan/vulkan_core.h>
#define ARRAY_SIZE(x) (sizeof(x) / sizeof((x)[0]))
enum { MAXWELL_A = 2, NV_DEVICE_TYPE_SOC = 1 };
struct nvk_memory_heap { uint64_t size; uint32_t flags; int available; };
struct gpu {
    struct { int cls_eng3d, type, has_transfer_queue; uint64_t vram_size_B, bar_size_B; } info;
    struct nvk_memory_heap mem_heaps[3];
    VkMemoryType mem_types[3];
    uint8_t mem_heap_count, mem_type_count;
    struct nvk_queue_family { unsigned queue_count; } queue_families[1];
};
void init(struct gpu *pdev);
unsigned alloc(const struct gpu *pdev, VkMemoryType *type, uint64_t bytes, bool image, bool shared);
''')
    physical = (SRC / 'nvk_physical_device.c').read_text()
    heap = between(physical, '   if (pdev->info.vram_size_B > 0) {', '   pdev->queue_families[')
    (folder / 'nvk_physical_device.c').write_text('''
#include "nvk_physical_device.h"
void init(struct gpu *pdev) {
    const uint64_t heap_size = 1ull << 34;
    const int nvk_get_vram_heap_available = 1, nvk_get_sysmem_heap_available = 2;
    struct { struct { bool has_get_vram_used; } kmd_info; } kmd = {{true}}, *nvkmd = &kmd;
''' + heap + '''
   pdev->queue_families[0] = (struct nvk_queue_family) {
      .queue_count = 1,
   };
   if (pdev->info.has_transfer_queue)
      return;
}
''')
    flags = between((SRC / 'nvkmd/nvkmd.h').read_text(), 'enum nvkmd_mem_flags {', '#define NVKMD_MEM_PLACEMENT_FLAGS')
    device = (SRC / 'nvk_device_memory.c').read_text()
    get_flags = between(device, 'static enum nvkmd_mem_flags\nnvk_memory_type_flags', 'VKAPI_ATTR VkResult')
    preference = between(device, '   const enum nvkmd_mem_flags flags =', '   const uint64_t aligned_size')
    (folder / 'nvk_device_memory.c').write_text('''
#include "nvk_physical_device.h"
''' + flags + get_flags + '''
unsigned alloc(const struct gpu *pdev, VkMemoryType *type, uint64_t bytes, bool image, bool shared) {
    const VkMemoryAllocateInfo req = { .allocationSize = bytes }, *pAllocateInfo = &req;
    const VkMemoryDedicatedAllocateInfo dedicated = { .image = (VkImage)(uintptr_t)image };
    const VkMemoryDedicatedAllocateInfo *dedicated_info = image ? &dedicated : NULL;
    const VkExternalMemoryHandleTypeFlagBits handle_types = shared;
    const bool pinned_to_vram = false;
''' + preference + '    return flags;\n}\n')
    (folder / 'check.c').write_text('''
#include "nvk_physical_device.h"
#define MIB (1ull << 20)
static struct gpu gpu(uint64_t bar, uint64_t vram, int cls, int soc) {
    struct gpu p = { .info = {cls, soc, 0, vram, bar} };
    init(&p);
    return p;
}
int main(void) {
    for (unsigned mb = 128; mb <= 256; mb *= 2) {
        struct gpu p = gpu(mb*MIB, 6ull<<30, MAXWELL_A, 0);
        assert(p.queue_families[0].queue_count == 2);
        assert(p.mem_heap_count == 2 && p.mem_type_count == 3);
        assert(p.mem_types[0].heapIndex == 0 && p.mem_types[0].propertyFlags == 1);
        assert(p.mem_types[1].heapIndex == 1 && p.mem_types[1].propertyFlags == 6);
        assert(p.mem_types[2].heapIndex == 1 && p.mem_types[2].propertyFlags == 14);
        assert(p.mem_heaps[1].flags == 0 && p.mem_heaps[1].size == (1ull<<34));
        assert(alloc(&p, &p.mem_types[0], 8*MIB, false, false) == 1);
        assert(alloc(&p, &p.mem_types[2], 8*MIB, false, false) == 42);
        VkMemoryType *upload = &p.mem_types[1];
        assert(alloc(&p, upload, 65535, false, false) == 42);
        assert(alloc(&p, upload, 65536, false, false) == 41);
        assert(alloc(&p, upload, 8003584, false, false) == 41);
        assert(alloc(&p, upload, mb*MIB/8, false, false) == 41);
        assert(alloc(&p, upload, mb*MIB/8+1, false, false) == 42);
        assert(alloc(&p, upload, 8*MIB, false, true) == 58);
        assert(alloc(&p, upload, 8*MIB, true, false) == 42);
    }
    const uint64_t vram = 6ull << 30;
    const uint64_t bars[] = {0, 256*MIB+1, 512*MIB, vram, 2*vram};
    for (unsigned i = 0; i < ARRAY_SIZE(bars); ++i) {
        struct gpu p = gpu(bars[i], vram, MAXWELL_A, 0);
        bool split = bars[i] && bars[i] < vram;
        assert(p.mem_heap_count == 2 + split && p.mem_type_count == 3);
        assert(p.mem_types[1].heapIndex == split && p.mem_types[1].propertyFlags == 7);
        assert(p.mem_types[2].heapIndex == 1u + split && p.mem_types[2].propertyFlags == 14);
        assert(alloc(&p, &p.mem_types[1], MIB, false, false) == 41);
        assert(alloc(&p, &p.mem_types[2], 8*MIB, false, false) == 42);
    }
    struct gpu old = gpu(128*MIB, vram, MAXWELL_A-1, 0);
    assert(old.mem_type_count == 2 && old.mem_heap_count == 2);
    struct gpu soc = gpu(0, 0, MAXWELL_A, NV_DEVICE_TYPE_SOC);
    assert(soc.mem_type_count == 2 && soc.mem_heap_count == 1);
    assert(soc.mem_types[0].propertyFlags == 11 && soc.mem_types[1].propertyFlags == 7);
}
''')


@unittest.skipUnless('NVK_SOURCE' in os.environ or SRC.is_dir(),
                     'Pinned Mesa checkout missing. Set NVK_SOURCE to src/nouveau/vulkan.')
class PrivateBuild(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.build = Path(tmp.name)
        src = self.build / 'src'
        src.mkdir()
        fixture(src)
        self.commands = []
        self.originals = []
        for stem in ('nvk_physical_device', 'nvk_device_memory'):
            obj = 'stock/' + stem + '.c.o'
            self.originals.append(obj)
            self.commands.append(shlex.join(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                                             '-Isrc', '-MD', '-MQ', obj, '-MF', obj+'.d',
                                             '-o', obj, '-c', 'src/' + stem + '.c']))
        self.common = self.originals.copy()

    def run_cc(self, *args):
        subprocess.run(args, cwd=self.build, check=True)

    def test_build(self):
        pristine = {f: f.read_bytes() for f in (self.build / 'src').iterdir()}
        uploads.build_uploads(self.build, self.commands, self.common, self.run_cc)
        self.assertNotEqual(self.common, self.originals)
        self.assertFalse((self.build / 'stock').exists())
        self.assertEqual(pristine, {f: f.read_bytes() for f in (self.build / 'src').iterdir()})
        self.run_cc('cc', '-std=c11', '-Wall', '-Wextra', '-Werror', 'src/check.c', *self.common, '-o', 'check')
        self.run_cc('./check')

    def test_layout_and_anchor_drift(self):
        for source in ('', (SRC/'nvk_physical_device.c').read_text()*2):
            with self.assertRaises(ValueError):
                uploads._physical(source)
        header = self.build/'src/nvk_physical_device.h'
        header.write_text(header.read_text().replace('mem_types[3]', 'mem_types[4]'))
        with self.assertRaises(ValueError):
            uploads.build_uploads(self.build, self.commands, self.common, self.run_cc)
        self.assertEqual(self.common, self.originals)

    def test_changed_allocator_no_partial_replacement(self):
        source = self.build/'src/nvk_device_memory.c'
        source.write_text(source.read_text().replace('const enum nvkmd_mem_flags flags =', 'unsigned flags ='))
        with self.assertRaises(ValueError):
            uploads.build_uploads(self.build, self.commands, self.common, self.run_cc)
        self.assertEqual(self.common, self.originals)


class Readback(unittest.TestCase):
    def test_cpu_present_prefers_cached_memory_on_a_hardware_device(self):
        wsi = Path(os.environ.get('WSI_SOURCE', SRC.parents[1] / 'vulkan/wsi'))
        if not (wsi / 'wsi_common.c').is_file():
            self.skipTest('Set WSI_SOURCE to the pinned src/vulkan/wsi')
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            for name in ('wsi_common.c', 'wsi_common_wayland.c'):
                (folder / name).write_bytes((wsi / name).read_bytes())
            subprocess.run(['git', 'apply', HERE/'wayland-shm.patch'], cwd=folder, check=True)
            source = (folder/'wsi_common.c').read_text()
            select = between(source, 'uint32_t\nwsi_select_memory_type(',
                             'VkResult\nwsi_create_buffer_blit_context')
            (folder/'check.c').write_text("""
#include <vulkan/vulkan_core.h>
#include <assert.h>
#include <stdbool.h>
#include <stdlib.h>
#define u_foreach_bit(i,bits) for(unsigned i=0; i<32; ++i) if((bits) & (1u<<i))
#define UNREACHABLE(message) abort()
struct wsi_device { bool sw; VkPhysicalDeviceMemoryProperties memory_props; };
""" + select + """
int main(void) {
    struct wsi_device wsi = {0};
    VkMemoryType *types = wsi.memory_props.memoryTypes;
    types[0].propertyFlags = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT;
    types[1].propertyFlags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                             VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    types[2].propertyFlags = types[1].propertyFlags | VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
    assert(wsi_select_host_memory_type(&wsi, 7) == 2);
    assert(wsi_select_host_memory_type(&wsi, 3) == 1);
    assert(wsi_select_device_memory_type(&wsi, 7) == 0);
    wsi.sw = true;
    assert(wsi_select_host_memory_type(&wsi, 7) == 2);
}
""")
            subprocess.run(['cc', '-Wall', '-Werror', 'check.c', '-o', 'check'], cwd=folder, check=True)
            subprocess.run(['./check'], cwd=folder, check=True)


if __name__ == '__main__':
    unittest.main()
