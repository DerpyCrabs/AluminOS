/* SPDX-License-Identifier: MIT */
#include "nvk_native_dispatch.h"
#include "c11/threads.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdatomic.h>
#include <stdlib.h>

extern int aluminos_thread_v1_current_home(size_t *);
extern int aluminos_thread_v1_creation_home(size_t, size_t *);
struct request {
   int32_t (*invoke)(void *, void *);
   void *context, *argument;
   int32_t result;
   bool done;
};
struct service {
   mtx_t mutex;
   cnd_t changed;
   thrd_t worker;
   size_t home, leases;
   struct request *pending;
   bool stopping;
};
struct aluminos_nvk_dispatch {struct service *service;void *context;};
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
      while (!s->pending && !s->stopping) check(cnd_wait(&s->changed, &s->mutex));
      if (s->stopping) break;
      struct request *r = s->pending;
      r->result = r->invoke(r->context, r->argument);
      r->done = true;
      s->pending = NULL;
      check(cnd_broadcast(&s->changed));
   }
   check(mtx_unlock(&s->mutex));
   return 0;
}
static struct service *create_service(size_t home)
{
   struct service *s=calloc(1,sizeof(*s));
   if(!s)return NULL;
   s->home=home;
   if(mtx_init(&s->mutex,mtx_plain)!=thrd_success){free(s);return NULL;}
   if(cnd_init(&s->changed)!=thrd_success){mtx_destroy(&s->mutex);free(s);return NULL;}
   size_t previous;int created=thrd_error;
   if(!aluminos_thread_v1_creation_home(home,&previous)) {
      created=thrd_create(&s->worker,serve,s);
      size_t ignored;
      if(aluminos_thread_v1_creation_home(previous,&ignored))abort();
   }
   if(created!=thrd_success){cnd_destroy(&s->changed);mtx_destroy(&s->mutex);free(s);return NULL;}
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
   d->service=services[home];d->context=context;
   if(d->service)d->service->leases++;
   check(mtx_unlock(&registry));
   if(!d->service){free(d);return NULL;}
   return d;
}
int32_t aluminos_nvk_dispatch_call(struct aluminos_nvk_dispatch *d,
                                  int32_t (*invoke)(void *, void *), void *argument)
{
   size_t home;
   if(!d || !invoke || aluminos_thread_v1_current_home(&home))return -4;
   struct service *s=d->service;
   check(mtx_lock(&s->mutex));
   if(s->stopping){check(mtx_unlock(&s->mutex));return -4;}
   if(home==s->home) {
      int32_t result=invoke(d->context,argument);
      check(mtx_unlock(&s->mutex));return result;
   }
   while(s->pending)check(cnd_wait(&s->changed,&s->mutex));
   struct request r={.invoke=invoke,.context=d->context,.argument=argument};
   s->pending=&r;check(cnd_broadcast(&s->changed));
   while(!r.done)check(cnd_wait(&s->changed,&s->mutex));
   check(mtx_unlock(&s->mutex));return r.result;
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
      check(mtx_lock(&s->mutex));if(s->pending)abort();s->stopping=true;
      check(cnd_broadcast(&s->changed));check(mtx_unlock(&s->mutex));
      int result;check(thrd_join(s->worker,&result));if(result)abort();
      cnd_destroy(&s->changed);mtx_destroy(&s->mutex);free(s);services[i]=NULL;
   }
   check(mtx_unlock(&registry));return true;
}
