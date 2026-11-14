#!/usr/bin/env python3
"""Run actual native sync qualification against host C11 thread adapters."""
from pathlib import Path
import subprocess,tempfile
root=Path(__file__).resolve().parents[2]
api=r'''
#pragma once
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <threads.h>
#include <stdatomic.h>
#include <time.h>
#include <assert.h>
typedef enum {VK_SUCCESS=0,VK_NOT_READY=1,VK_TIMEOUT=2,VK_ERROR_OUT_OF_HOST_MEMORY=-1,VK_ERROR_DEVICE_LOST=-4,VK_ERROR_FEATURE_NOT_PRESENT=-8,VK_ERROR_UNKNOWN=-13} VkResult;
enum vk_sync_wait_flags {VK_SYNC_WAIT_COMPLETE=0,VK_SYNC_WAIT_PENDING=1};
enum {VK_SYNC_IS_TIMELINE=1,VK_SYNC_FEATURE_BINARY=1,VK_SYNC_FEATURE_TIMELINE=2,VK_SYNC_FEATURE_GPU_WAIT=4,VK_SYNC_FEATURE_GPU_MULTI_WAIT=8,VK_SYNC_FEATURE_CPU_WAIT=16,VK_SYNC_FEATURE_CPU_RESET=32,VK_SYNC_FEATURE_CPU_SIGNAL=64,VK_SYNC_FEATURE_WAIT_PENDING=128};
struct vk_device {struct {atomic_int lost;} _lost;};
struct vk_sync {const struct vk_sync_type *type;unsigned flags;};
struct vk_sync_type {
 size_t size;unsigned features;
 VkResult (*init)(struct vk_device*,struct vk_sync*,uint64_t);
 void (*finish)(struct vk_device*,struct vk_sync*);
 VkResult (*signal)(struct vk_device*,struct vk_sync*,uint64_t);
 VkResult (*get_value)(struct vk_device*,struct vk_sync*,uint64_t*);
 VkResult (*reset)(struct vk_device*,struct vk_sync*);
 VkResult (*move)(struct vk_device*,struct vk_sync*,struct vk_sync*);
 VkResult (*wait)(struct vk_device*,struct vk_sync*,uint64_t,enum vk_sync_wait_flags,uint64_t);
};
static inline VkResult vk_sync_init(struct vk_device*d,struct vk_sync*s,const struct vk_sync_type*t,unsigned f,uint64_t v){memset(s,0,t->size);s->type=t;s->flags=f;return t->init(d,s,v);}
static inline void vk_sync_finish(struct vk_device*d,struct vk_sync*s){s->type->finish(d,s);}
static inline VkResult vk_sync_signal(struct vk_device*d,struct vk_sync*s,uint64_t v){return s->type->signal(d,s,v);}
static inline VkResult vk_sync_get_value(struct vk_device*d,struct vk_sync*s,uint64_t*v){return s->type->get_value(d,s,v);}
static inline VkResult vk_sync_reset(struct vk_device*d,struct vk_sync*s){return s->type->reset(d,s);}
static inline VkResult vk_sync_move(struct vk_device*d,struct vk_sync*a,struct vk_sync*b){return a->type->move(d,a,b);}
static inline VkResult vk_sync_wait(struct vk_device*d,struct vk_sync*s,uint64_t v,enum vk_sync_wait_flags f,uint64_t t){return s->type->wait(d,s,v,f,t);}
static inline bool vk_device_is_lost_no_report(struct vk_device*d){return atomic_load(&d->_lost.lost)!=0;}
#define p_atomic_inc(p) atomic_fetch_add(p,1)
#define MIN2(a,b) ((a)<(b)?(a):(b))
static inline int64_t os_time_get_nano(void){struct timespec t;clock_gettime(CLOCK_MONOTONIC,&t);return (int64_t)t.tv_sec*1000000000+t.tv_nsec;}
static inline void timespec_from_nsec(struct timespec*t,uint64_t n){t->tv_sec=n/1000000000;t->tv_nsec=n%1000000000;}
struct u_cnd_monotonic {cnd_t condition;};
static inline int u_cnd_monotonic_init(struct u_cnd_monotonic*c){return cnd_init(&c->condition);}
static inline void u_cnd_monotonic_destroy(struct u_cnd_monotonic*c){cnd_destroy(&c->condition);}
static inline int u_cnd_monotonic_broadcast(struct u_cnd_monotonic*c){return cnd_broadcast(&c->condition);}
static inline int u_cnd_monotonic_timedwait(struct u_cnd_monotonic*c,mtx_t*m,const struct timespec*t){
 struct timespec real;timespec_get(&real,TIME_UTC);
 int64_t delta=(int64_t)t->tv_sec*1000000000+t->tv_nsec-os_time_get_nano();
 if(delta<=0)return thrd_timedout;
 uint64_t due=(uint64_t)real.tv_sec*1000000000+real.tv_nsec+(uint64_t)delta;
 timespec_from_nsec(&real,due);return cnd_timedwait(&c->condition,m,&real);
}
'''
out=root/'target/sync-tests';out.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(dir=out) as d:
 p=Path(d);(p/'util').mkdir();(p/'runtime.h').write_text(api)
 for name in ['vk_sync.h','vk_device.h','util/cnd_monotonic.h','util/timespec.h']:
  (p/name).write_text('#include "runtime.h"\n')
 (p/'main.c').write_text('#include "nvk_native_sync.h"\nint main(void){return aluminos_nvk_sync_qualification()?0:1;}\n')
 subprocess.run(['cc','-std=c11','-D_POSIX_C_SOURCE=200809L','-Wall','-Wextra','-Wno-unused-parameter','-Werror','-pthread','-I'+str(p),'-I'+str(root/'toolchains/mesa'),str(root/'toolchains/mesa/nvk_native_sync.c'),str(p/'main.c'),'-o',str(p/'test')],check=True)
 subprocess.run([str(p/'test')],check=True,timeout=10)
