/* SPDX-License-Identifier: MIT */
#include "nvk_native_dispatch.h"
#include "c11/threads.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <stdio.h>
#include <time.h>

#if defined(__has_builtin)
#if !__has_builtin(__builtin_ia32_pause) && !__has_builtin(__builtin_arm_yield)
#if defined(__has_include)
#if __has_include(<arm_acle.h>)
#include <arm_acle.h>
#define ALUMINOS_HAS_ARM_ACLE_YIELD 1
#endif
#endif
#endif
#endif


/* One process-lifetime capture. End closes admission, never waits for writers.
 * Published slots are immutable; unpublished slots are never read by End. */
#ifndef PROFILE_CAP
#define PROFILE_CAP 65536u
#endif
#define PROFILE_CLOSED (UINT64_C(1) << 63)
struct profile_record {
   atomic_bool published;
   const char *name;
   uint64_t start, invoke_start, invoke_end, returned;
   uint64_t posted, dequeued, reply_ready, reply_observed;
   int32_t result;
   bool same_home;
};
static struct profile_record profile_records[PROFILE_CAP];
static atomic_uint_fast64_t profile_gate = PROFILE_CLOSED;
static atomic_bool profile_begun;
static uint64_t profile_now(void)
{
   struct timespec t;
   if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
   return (uint64_t)t.tv_sec * UINT64_C(1000000000) + t.tv_nsec;
}
void aluminos_nvk_dispatch_profile_begin(void)
{
   if (atomic_exchange(&profile_begun, true)) {
      fprintf(stderr, "dispatch-profile rejected-second-begin\n");
      return;
   }
   atomic_store(&profile_gate, 0);
}
static struct profile_record *profile_enter(const char *name)
{
   uint_fast64_t n = atomic_load(&profile_gate);
   do {
      if (n & PROFILE_CLOSED) return NULL;
   } while (!atomic_compare_exchange_weak(&profile_gate, &n, n + 1));
   if (n >= PROFILE_CAP) return NULL;
   struct profile_record *r = &profile_records[n];
   r->name = name;
   r->start = profile_now();
   return r;
}
static int32_t profile_return(struct profile_record *r, int32_t result)
{
   if (r) {
      r->result = result;
      r->returned = profile_now();
      atomic_store_explicit(&r->published, true, memory_order_release);
   }
   return result;
}
void aluminos_nvk_dispatch_profile_end(void)
{
   uint64_t n = atomic_fetch_or(&profile_gate, PROFILE_CLOSED);
   if (n & PROFILE_CLOSED) return;
   uint64_t count = n < PROFILE_CAP ? n : PROFILE_CAP, complete = 0;
   for (uint64_t i = 0; i < count; ++i) {
      struct profile_record *r = &profile_records[i];
      if (!atomic_load_explicit(&r->published, memory_order_acquire)) continue;
      ++complete;
      fprintf(stderr, "dispatch-profile-call %llu %s %s %llu %llu %llu %llu %d posted=%llu dequeued=%llu reply_ready=%llu reply_observed=%llu\n",
         (unsigned long long)i, r->name, r->same_home ? "samehome" : "crosshome",
         (unsigned long long)r->start, (unsigned long long)r->invoke_start,
         (unsigned long long)r->invoke_end, (unsigned long long)r->returned, r->result,
         (unsigned long long)r->posted, (unsigned long long)r->dequeued,
         (unsigned long long)r->reply_ready, (unsigned long long)r->reply_observed);
   }
   fprintf(stderr, "dispatch-profile-summary reserved=%llu complete=%llu overflow=%llu incomplete=%llu\n",
      (unsigned long long)n, (unsigned long long)complete,
      (unsigned long long)(n-count), (unsigned long long)(count-complete));
}

extern int aluminos_thread_v1_current_home(size_t *);
extern int aluminos_thread_v1_creation_home(size_t, size_t *);
struct request {
   int32_t (*invoke)(void *, void *);
   void *context, *argument;
   int32_t result;
   atomic_bool done;
   bool waiting; /* protected by the service mutex */
   cnd_t completed;
   struct request *next;
   struct profile_record *profile;
};
struct service {
   mtx_t mutex;
   mtx_t execution;
   cnd_t changed;
   thrd_t worker;
   size_t home, leases;
   _Atomic(struct request *) pending;
   struct request *tail;
   atomic_bool stopping;
   bool parked;
};
static inline void cpu_pause(void)
{
#if defined(__has_builtin)
#if __has_builtin(__builtin_ia32_pause)
   __builtin_ia32_pause();
#elif __has_builtin(__builtin_arm_yield)
   __builtin_arm_yield();
#elif defined(ALUMINOS_HAS_ARM_ACLE_YIELD)
   __yield();
#else
   atomic_signal_fence(memory_order_seq_cst);
#endif
#else
   atomic_signal_fence(memory_order_seq_cst);
#endif
}
struct aluminos_nvk_dispatch {struct service *service;void *context;thrd_t creator;};
/* Fixed scheduler capacity, not a presumed hardware topology. Services retain
 * no device context while idle and outlive transient Vulkan/scene leases. */
static struct service *services[64];
static mtx_t registry;
static once_flag once = ONCE_FLAG_INIT;
static atomic_bool initialized;
static void check(int result) { if (result != thrd_success) abort(); }
static void initialize(void) {check(mtx_init(&registry,mtx_plain));atomic_store(&initialized,true);}
static int serve(void *argument)
{
   struct service *s = argument;
   size_t home;
   if (aluminos_thread_v1_current_home(&home) || home != s->home) abort();
   check(mtx_lock(&s->mutex));
   for (;;) {
      while (!s->pending && !atomic_load_explicit(&s->stopping, memory_order_acquire)) {
         s->parked = true;
         check(cnd_wait(&s->changed, &s->mutex));
         s->parked = false;
      }
      if (atomic_load_explicit(&s->stopping, memory_order_acquire)) break;
      struct request *r = s->pending;
      if (r->profile) r->profile->dequeued = profile_now();
      s->pending = r->next;
      if (!s->pending) s->tail = NULL;
      check(mtx_unlock(&s->mutex));
      check(mtx_lock(&s->execution));
      if (r->profile) r->profile->invoke_start = profile_now();
      r->result = r->invoke(r->context, r->argument);
      if (r->profile) r->profile->invoke_end = profile_now();
      check(mtx_unlock(&s->execution));
      check(mtx_lock(&s->mutex));
      if (r->profile) r->profile->reply_ready = profile_now();
      if (r->waiting) check(cnd_signal(&r->completed));
      /* Last access to the caller's stack. Parked callers recheck under the
       * mutex, while spinning callers may return as soon as done is visible. */
      atomic_store_explicit(&r->done, true, memory_order_release);
      if (!s->pending && !atomic_load_explicit(&s->stopping, memory_order_acquire)) {
         check(mtx_unlock(&s->mutex));
         /* Real hardware pause (~40-140 cycles on modern x86) makes 32
          * iterations ~1-2 us: enough for back-to-back dispatches without
          * burning package power before parking into C-states. */
         for (unsigned i = 0; i < 32; i++) {
            if (atomic_load_explicit(&s->pending, memory_order_relaxed) ||
                atomic_load_explicit(&s->stopping, memory_order_relaxed)) break;
            cpu_pause();
         }
         check(mtx_lock(&s->mutex));
      }
   }
   check(mtx_unlock(&s->mutex));
   return 0;
}
static struct service *create_service(size_t home)
{
   struct service *s=calloc(1,sizeof(*s));
   if(!s)return NULL;
   s->home=home;
   atomic_init(&s->pending, NULL);
   if(mtx_init(&s->mutex,mtx_plain)!=thrd_success){free(s);return NULL;}
   if(cnd_init(&s->changed)!=thrd_success){mtx_destroy(&s->mutex);free(s);return NULL;}
   if (mtx_init(&s->execution, mtx_plain) != thrd_success) {
      cnd_destroy(&s->changed);
      mtx_destroy(&s->mutex);
      free(s);
      return NULL;
   }
   size_t previous;int created=thrd_error;
   if(!aluminos_thread_v1_creation_home(home,&previous)) {
      created=thrd_create(&s->worker,serve,s);
      size_t ignored;
      if(aluminos_thread_v1_creation_home(previous,&ignored))abort();
   }
   if(created!=thrd_success){mtx_destroy(&s->execution);cnd_destroy(&s->changed);mtx_destroy(&s->mutex);free(s);return NULL;}
   return s;
}
struct aluminos_nvk_dispatch *aluminos_nvk_dispatch_create(void *context)
{
   size_t home;
   if(aluminos_thread_v1_current_home(&home) || home>=64)return NULL;
   struct aluminos_nvk_dispatch *d=calloc(1,sizeof(*d));
   if(!d)return NULL;
   call_once(&once,initialize);check(mtx_lock(&registry));
   if(!services[home])services[home]=create_service(home);
   d->service=services[home];d->context=context;d->creator=thrd_current();
   if(d->service)d->service->leases++;
   check(mtx_unlock(&registry));
   if(!d->service){free(d);return NULL;}
   return d;
}
int32_t aluminos_nvk_dispatch_call_named(struct aluminos_nvk_dispatch *d, const char *name,
                                  int32_t (*invoke)(void *, void *), void *argument)
{
   size_t home;
   if(!d || !invoke || aluminos_thread_v1_current_home(&home))return -4;
   struct profile_record *profile = profile_enter(name);
   struct service *s=d->service;
   thrd_t self = thrd_current();
   /* Only the pinned creator or service worker can safely invoke inline; a
    * migratable caller transiently observed on s->home could migrate off-CPU
    * mid-call and violate owning-CPU device/MMIO invariants. */
   bool inline_ok = home == s->home && (thrd_equal(self, s->worker) || thrd_equal(self, d->creator));
   if (profile) profile->same_home = inline_ok;
   if (inline_ok) {
      if (atomic_load_explicit(&s->stopping, memory_order_acquire))
         return profile_return(profile, -4);
      check(mtx_lock(&s->execution));
      if (atomic_load_explicit(&s->stopping, memory_order_acquire)) {
         check(mtx_unlock(&s->execution));
         return profile_return(profile, -4);
      }
      if (profile) profile->invoke_start = profile_now();
      int32_t result = invoke(d->context, argument);
      if (profile) profile->invoke_end = profile_now();
      check(mtx_unlock(&s->execution));
      return profile_return(profile, result);
   }
   check(mtx_lock(&s->mutex));
   if (atomic_load_explicit(&s->stopping, memory_order_acquire)) {
      check(mtx_unlock(&s->mutex));
      return profile_return(profile, -4);
   }
   struct request r = {.invoke=invoke, .context=d->context, .argument=argument, .profile=profile};
   if (s->tail) s->tail->next = &r;
   else s->pending = &r;
   s->tail = &r;
   if (profile) profile->posted = profile_now();
   if (s->parked) check(cnd_signal(&s->changed));
   check(mtx_unlock(&s->mutex));
   /* 64 real pauses (~2.5-4.5 us) cover fast cross-home replies while
    * parking promptly on blocking GPU waits/allocations to save Psys power. */
   for (unsigned i = 0; i < 64; i++) {
      if (atomic_load_explicit(&r.done, memory_order_acquire)) break;
      cpu_pause();
   }
   if (!atomic_load_explicit(&r.done, memory_order_acquire)) {
      check(mtx_lock(&s->mutex));
      if (!atomic_load_explicit(&r.done, memory_order_acquire)) {
         check(cnd_init(&r.completed));
         r.waiting = true;
         while (!atomic_load_explicit(&r.done, memory_order_acquire))
            check(cnd_wait(&r.completed, &s->mutex));
         check(mtx_unlock(&s->mutex));
         cnd_destroy(&r.completed);
      } else {
         check(mtx_unlock(&s->mutex));
      }
   }
   if (profile) profile->reply_observed = profile_now();
   return profile_return(profile, r.result);
}
void aluminos_nvk_dispatch_destroy(struct aluminos_nvk_dispatch *d)
{
   if(!d)return;
   // All clients of this lease have joined; no pending request can reference it.
   check(mtx_lock(&registry));
   if(!d->service->leases)abort();
   d->service->leases--;
   check(mtx_unlock(&registry));free(d);
}
bool aluminos_nvk_dispatch_finish(void)
{
   // GPU bootstrap failure can retire a device before native libc activation.
   if(!atomic_load(&initialized))return true;
   check(mtx_lock(&registry));
   for(size_t i=0;i<64;i++)if(services[i] && services[i]->leases){check(mtx_unlock(&registry));return false;}
   for(size_t i=0;i<64;i++) {
      struct service *s=services[i];if(!s)continue;
      check(mtx_lock(&s->mutex));if(s->pending)abort();atomic_store_explicit(&s->stopping,true,memory_order_release);
      check(cnd_broadcast(&s->changed));check(mtx_unlock(&s->mutex));
      int result;check(thrd_join(s->worker,&result));if(result)abort();
      cnd_destroy(&s->changed);mtx_destroy(&s->execution);mtx_destroy(&s->mutex);free(s);services[i]=NULL;
   }
   check(mtx_unlock(&registry));return true;
}

int32_t aluminos_nvk_dispatch_call(struct aluminos_nvk_dispatch *d,
                                 int32_t (*invoke)(void *, void *), void *argument)
{
   return aluminos_nvk_dispatch_call_named(d, "generic", invoke, argument);
}
