"""Run the production deterministic queue qualification without a GPU or Mesa build.

Only Mesa's generic registry/refcount and ABI types are supplied by this fixture;
submission, readiness, retirement, waits and the qualification are extracted
unchanged from nvk_native_memory.c. Run on a build runner via remote host-test.
"""
import ast
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

SHIM = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdatomic.h>
#include <threads.h>
#include <time.h>
#include "nvk_native_sync.h"
enum nvkmd_mem_flags {NVKMD_MEM_GART=1,NVKMD_MEM_LOCAL=2,NVKMD_MEM_VRAM=4,NVKMD_MEM_CAN_MAP=8,NVKMD_MEM_COHERENT=16};
#define NVKMD_VA_GART 1
struct list_head {struct list_head *next,*prev;};
static void list_inithead(struct list_head *h) {h->next=h->prev=h;}
static bool list_is_empty(struct list_head *h) {return h->next==h;}
static void list_addtail(struct list_head *n,struct list_head *h)
{n->prev=h->prev;n->next=h;h->prev->next=n;h->prev=n;}
static void list_del(struct list_head *n) {n->prev->next=n->next;n->next->prev=n->prev;}
#define list_for_each_entry(type, var, head, field) \
 for (struct list_head *_link=(head)->next; _link!=(head); _link=_link->next) \
 for (type *var=(type *)((char *)_link - offsetof(type,field)); var; var=NULL)
#define simple_mtx_init mtx_init
#define simple_mtx_destroy mtx_destroy
struct nvkmd_mem;
struct nvkmd_dev {struct list_head mems;mtx_t mems_mutex;uint64_t va_start,va_end;};
struct nvkmd_ctx {struct nvkmd_dev *dev;};
struct nvkmd_va {struct nvkmd_dev *dev;uint64_t addr,size_B;unsigned pte_kind,flags;};
struct nvkmd_mem_ops {void (*free)(struct nvkmd_mem *);};
struct nvkmd_mem {
 struct nvkmd_dev *dev;const struct nvkmd_mem_ops *ops;
 struct list_head link;struct nvkmd_va *va;uint64_t size_B;
 unsigned refcnt,flags;mtx_t map_mutex;
};
struct nvkmd_ctx_exec {uint64_t addr,size_B;bool incomplete,no_prefetch;};
struct vk_object_base {int unused;};
struct aluminos_nvk_exec {uint64_t address,bytes;bool incomplete,no_prefetch;};
struct aluminos_nvk_event_handle {void *owner;const struct aluminos_nvk_completion_event *ops;};
struct aluminos_nvk_memory {uint64_t id,size,va;void *cpu;};
struct aluminos_nvk_memory_ops {
 VkResult (*free)(void *,uint64_t);
 VkResult (*allocate)(void *,uint64_t,uint64_t,struct aluminos_nvk_memory *);
 VkResult (*allocate_vram)(void *,uint64_t,uint64_t,struct aluminos_nvk_memory *);
 VkResult (*allocate_cpu_vram)(void *,uint64_t,uint64_t,struct aluminos_nvk_memory *);
 VkResult (*execute_begin)(void *,const struct aluminos_nvk_exec *,uint32_t,uint64_t *);
 VkResult (*video_begin)(void *,const struct aluminos_nvk_exec *,uint32_t,uint64_t *);
 VkResult (*execute_poll)(void *,uint64_t);
 VkResult (*execute_ready)(void *,uint64_t);
 VkResult (*execute_progress)(void *,uint64_t *,uint64_t *,uint64_t *);
 VkResult (*video_poll)(void *,uint64_t);
 VkResult (*execute)(void *,const struct aluminos_nvk_exec *,uint32_t);
};
static void nvkmd_mem_init(struct nvkmd_dev *d,struct nvkmd_mem *m,
 const struct nvkmd_mem_ops *ops,unsigned flags,uint64_t size,uint64_t alignment)
{m->flags=flags;(void)alignment;m->dev=d;m->ops=ops;m->size_B=size;m->refcnt=1;
 assert(mtx_init(&m->map_mutex,mtx_plain)==thrd_success);}
static struct nvkmd_mem *nvkmd_mem_ref(struct nvkmd_mem *m)
{assert(m->refcnt);m->refcnt++;return m;}
static void nvkmd_mem_unref(struct nvkmd_mem *m)
{assert(m->refcnt);if (--m->refcnt==0) {list_del(&m->link);m->ops->free(m);}}
static struct nvkmd_mem *nvkmd_dev_lookup_mem_by_va(struct nvkmd_dev *d,
 uint64_t va,uint64_t *offset)
{
 list_for_each_entry(struct nvkmd_mem,m,&d->mems,link) {
  if (m->va && va>=m->va->addr && va-m->va->addr<m->size_B) {
   *offset=va-m->va->addr;return nvkmd_mem_ref(m);
  }
 }
 return NULL;
}
'''


def production_source(source):
    def section(start, end):
        return source[source.index(start):source.index(end)]
    return '\n'.join([
        section('#define NATIVE_PENDING_CAPACITY', 'struct native_binding {'),
        section('struct native_binding {', '/* nvkmd exposes pointers'),
        section('static struct native_device *device(', 'VkResult aluminos_nvk_video_class('),
        section('static struct native_memory *memory(', 'VkResult aluminos_nvk_completion_acquire('),
        section('static uint64_t queue_epoch(', 'VkResult aluminos_nvk_enable_async('),
        section('VkResult aluminos_nvk_pending_submission(', 'static VkResult map_memory('),
        'static const struct nvkmd_mem_ops memory_ops={.free=free_memory};',
        section('static VkResult allocate_memory_idle(', '/* Dedicated image allocation:'),
        section('/* queue_mutex only: a hit', 'VkResult aluminos_nvk_output_count('),
        section('static bool service_retirement(', '/* The worker owns no queue/address lock.'),
        section('static VkResult context_sync(', 'static VkResult context_wait('),
        section('struct native_references {', 'static void context_destroy('),
        section('struct queued_fixture {', '/* Exercise eight immutable GR/compute/CE'),
    ])


class QueueCallbacks(unittest.TestCase):
    def test_production_queue_qualification(self):
        source = (ROOT / 'toolchains/mesa/nvk_native_memory.c').read_text()
        parent = ROOT / 'target/gpu-queue-callback-tests'
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(dir=parent))
        # Reuse the established C11 host adapters without executing that script.
        tree = ast.parse((ROOT / 'toolchains/mesa/test_sync.py').read_text())
        api = next(ast.literal_eval(node.value) for node in tree.body
                   if isinstance(node, ast.Assign) and
                   any(isinstance(t, ast.Name) and t.id == 'api' for t in node.targets))
        api = api.replace('VK_SUCCESS=0,', 'VK_SUCCESS=0,VK_INCOMPLETE=5,VK_ERROR_INITIALIZATION_FAILED=-9,VK_ERROR_OUT_OF_DEVICE_MEMORY=-10,')
        (out / 'util').mkdir()
        (out / 'runtime.h').write_text(api)
        for name in ['vk_sync.h', 'vk_device.h', 'util/cnd_monotonic.h', 'util/timespec.h']:
            (out / name).write_text('#include "runtime.h"\n')
        (out / 'test.c').write_text(SHIM + production_source(source) +
            (ROOT / 'toolchains/mesa/fixtures/scene/deferred_reclaim.c').read_text() +
            '\nint main(void) {qualify_deferred_reclaim();return qualify_queued_callbacks(false) && qualify_queued_callbacks(true) ? 0 : 1;}\n')
        with (out / 'build.log').open('w') as log:
            subprocess.run(['cc', '-std=c11', '-Wall', '-Wextra', '-Werror',
                            '-Wno-unused-parameter', '-pthread', '-D_POSIX_C_SOURCE=200809L',
                            '-I' + str(out), '-I' + str(ROOT / 'toolchains/mesa'),
                            str(ROOT / 'toolchains/mesa/nvk_native_sync.c'), str(out / 'test.c'),
                            '-o', str(out / 'test')], stdout=log,
                           stderr=subprocess.STDOUT, check=True, timeout=60)
        with (out / 'run.log').open('w') as log:
            subprocess.run([str(out / 'test')], stdout=log,
                           stderr=subprocess.STDOUT, check=True, timeout=15)


if __name__ == '__main__':
    unittest.main()
