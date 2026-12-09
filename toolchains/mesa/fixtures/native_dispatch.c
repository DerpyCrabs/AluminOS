/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <threads.h>
#include <time.h>
extern void aluminos_nvk_dispatch_profile_begin(void);
extern void aluminos_nvk_dispatch_profile_end(void);
static atomic_uint clock_reads;
int mock_profile_clock(clockid_t id,struct timespec *out) {
 assert(id==CLOCK_MONOTONIC);out->tv_sec=0;out->tv_nsec=atomic_fetch_add(&clock_reads,1)+1;return 0;
}
#include "nvk_native_dispatch.h"
static _Thread_local size_t current_home, creation_home = SIZE_MAX;
static atomic_int live_threads, inside, calls;
static int fail_create, created_threads;
int aluminos_thread_v1_current_home(size_t *out) {*out=current_home;return 0;}
int aluminos_thread_v1_creation_home(size_t home,size_t *previous) {*previous=creation_home;creation_home=home;return 0;}
struct start {int (*entry)(void *);void *argument;size_t home;};
static int enter(void *p) {
 struct start s=*(struct start*)p;free(p);current_home=s.home;
 atomic_fetch_add(&live_threads,1);int result=s.entry(s.argument);atomic_fetch_sub(&live_threads,1);return result;
}
int mock_create(thrd_t *thread,thrd_start_t entry,void *argument) {
 if(fail_create)return thrd_error;
 created_threads++;
 struct start *s=malloc(sizeof(*s));assert(s);*s=(struct start){entry,argument,creation_home};
 int result=thrd_create(thread,enter,s);if(result!=thrd_success)free(s);return result;
}
struct argument {int input,output;thrd_t caller;int expect_inline;};
static int32_t operation(void *context,void *p) {
 struct argument *a=p;assert(context==(void*)42);assert(current_home==0);
 assert(!atomic_exchange(&inside,1));
 assert(!!thrd_equal(thrd_current(),a->caller)==a->expect_inline);
 a->output=a->input*7;atomic_fetch_add(&calls,1);
 thrd_yield();assert(atomic_exchange(&inside,0));return a->input+1;
}
static int client(void *p) {
 struct aluminos_nvk_dispatch *d=p;
 for(int i=0;i<100;i++){
  struct argument a={.input=i,.caller=thrd_current(),.expect_inline=0};
  assert(aluminos_nvk_dispatch_call(d,operation,&a)==i+1);assert(a.output==i*7);
 }
 return 0;
}
int main(int argc,char **argv) {
 (void)argv;
 if(argc>1)aluminos_nvk_dispatch_profile_begin();
 creation_home=3;fail_create=1;assert(!aluminos_nvk_dispatch_create((void*)42));assert(creation_home==3);fail_create=0;
 for(int round=0;round<4;round++) {
  struct aluminos_nvk_dispatch *d=aluminos_nvk_dispatch_create((void*)42);assert(d);assert(creation_home==3);
  thrd_t clients[4];
  for(int i=0;i<3;i++){creation_home=(size_t)i+1;assert(mock_create(&clients[i],client,d)==thrd_success);}
  /* Non-creator caller transiently on home 0 must still dispatch through worker. */
  creation_home=0;assert(mock_create(&clients[3],client,d)==thrd_success);
  creation_home=3;
  struct argument a={.input=19,.caller=thrd_current(),.expect_inline=1};
  assert(aluminos_nvk_dispatch_call(d,operation,&a)==20 && a.output==133);
  for(int i=0;i<4;i++){int result;assert(thrd_join(clients[i],&result)==thrd_success && !result);}
  assert(!aluminos_nvk_dispatch_finish());
  aluminos_nvk_dispatch_destroy(d);
 }
 if(argc>1){aluminos_nvk_dispatch_profile_end();assert(atomic_load(&clock_reads)>0);}
 else assert(!atomic_load(&clock_reads));
 assert(atomic_load(&calls)==1604);
 assert(created_threads==17); /* one service plus sixteen clients */
 assert(aluminos_nvk_dispatch_finish());assert(!atomic_load(&live_threads));
 assert(aluminos_nvk_dispatch_finish());
}
