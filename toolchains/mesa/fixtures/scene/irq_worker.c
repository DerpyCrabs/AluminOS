/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <threads.h>
#include <time.h>
#define VK_SUCCESS 0
typedef int VkResult;
struct operations {uint64_t (*snapshot)(void *);void (*wait)(void *,uint64_t,uint64_t);void (*notify)(void *);};
struct native_device {
 struct {void *owner;const struct operations *ops;} event,irq_event;
 struct {VkResult (*service_irq)(void *,uint32_t *);} callbacks;
 void *owner;thrd_t irq_worker;atomic_bool irq_stop,lost;bool irq_started;uint64_t irq_calls,irq_drains;
};
struct fixture {mtx_t mutex;cnd_t changed;uint64_t epoch;atomic_uint calls,waits,acks;atomic_bool pending,fail,inject;};
static uint64_t snapshot(void *owner){struct fixture *f=owner;mtx_lock(&f->mutex);uint64_t n=f->epoch;mtx_unlock(&f->mutex);return n;}
static void notify(void *owner){struct fixture *f=owner;mtx_lock(&f->mutex);f->epoch++;cnd_broadcast(&f->changed);mtx_unlock(&f->mutex);}
static void wait_event(void *owner,uint64_t epoch,uint64_t deadline){
 struct fixture *f=owner;assert(deadline==UINT64_MAX);
 if(atomic_exchange(&f->inject,false)){f->pending=true;notify(f);}
 mtx_lock(&f->mutex);f->waits++;
 while(f->epoch==epoch)assert(cnd_wait(&f->changed,&f->mutex)==thrd_success);
 mtx_unlock(&f->mutex);
}
static VkResult service(void *owner,uint32_t *flags){
 struct fixture *f=owner;f->calls++;
 if(f->fail)return -4;
 *flags=atomic_exchange(&f->pending,false);if(*flags)f->acks++;
 return VK_SUCCESS;
}
/* PRODUCTION */
static void await_count(atomic_uint *counter,unsigned n){
 for(unsigned i=0;i<20000&&atomic_load(counter)<n;i++){struct timespec t={0,100000};thrd_sleep(&t,NULL);}
 assert(atomic_load(counter)>=n);
}
int main(void){
 static const struct operations ops={snapshot,wait_event,notify};
 for(unsigned mode=0;mode<3;mode++){
  struct fixture f={0},signals={0};assert(mtx_init(&f.mutex,mtx_plain)==thrd_success);assert(cnd_init(&f.changed)==thrd_success);
  assert(mtx_init(&signals.mutex,mtx_plain)==thrd_success);assert(cnd_init(&signals.changed)==thrd_success);
  struct native_device d={.event={&signals,&ops},.irq_event={&f,&ops},.callbacks={service},.owner=&f,.irq_started=true};
  f.inject=mode==1;f.fail=mode==2;
  assert(thrd_create(&d.irq_worker,service_interrupts,&d)==thrd_success);
  if(mode==2){await_count(&f.calls,1);stop_interrupts(&d);assert(d.lost&&snapshot(&signals)>0);}
  else {
   await_count(&f.waits,mode==1?2:1);
   if(mode==0){f.pending=true;notify(&f);await_count(&f.waits,2);}
   assert(f.acks==1&&!d.lost);
   unsigned calls=f.calls;notify(&signals);struct timespec t={0,20000000};thrd_sleep(&t,NULL);
   assert(f.calls==calls); /* Consumer signals do not wake the hardware source owner. */
   stop_interrupts(&d);assert(!d.irq_started);stop_interrupts(&d);
  }
  cnd_destroy(&f.changed);mtx_destroy(&f.mutex);
  cnd_destroy(&signals.changed);mtx_destroy(&signals.mutex);
 }
 return 0;
}
