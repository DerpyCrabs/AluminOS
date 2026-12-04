/* SPDX-License-Identifier: MIT */
#include "anv_native_memory.h"
#include <assert.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

struct provider {
   uint64_t token, zero_address, zero_size;
   unsigned zero_calls;
   enum anv_native_status zero_result;
   unsigned allocs, releases, binds, unbinds;
   enum anv_native_status alloc_result, bind_result, unbind_result, release_result;
   bool malformed;
   uint64_t completed_prefix;
   void *pages[1024];
   uint8_t policies[1024];
   unsigned executes, bad_completion;
   uint64_t sequence;
   enum anv_native_status execute_result;
};
static enum anv_native_status allocate(void *context, uint64_t size, uint8_t pat, struct anv_native_allocation *out)
{
   assert(pat == 3 || pat == 1 || pat == 0);
   struct provider *p = context;
   p->allocs++;
   if (p->alloc_result != ANV_NATIVE_OK) return p->alloc_result;
   assert(p->token + 1 < 1024);
   void *cpu = aligned_alloc(4096, size);
   assert(cpu);
   memset(cpu, 0, size);
   uint64_t token = ++p->token;
   p->pages[token] = cpu;
   p->policies[token] = pat;
   *out = (struct anv_native_allocation){token, p->malformed ? size - 1 : size, cpu};
   return ANV_NATIVE_OK;
}
static enum anv_native_status release(void *context, uint64_t token)
{
   struct provider *p = context;
   p->releases++;
   assert(token && token <= p->token && p->pages[token]);
   if (p->release_result != ANV_NATIVE_OK) return p->release_result;
   free(p->pages[token]); p->pages[token] = NULL;
   return ANV_NATIVE_OK;
}
static enum anv_native_status bind(void *context, uint64_t token, uint64_t address, uint64_t size, uint8_t pat)
{
   struct provider *p = context;
   assert(token && p->pages[token] && address && !(address & 4095) && size && pat == p->policies[token]);
   assert(address < (1ull << 48));
   p->binds++;
   return p->bind_result;
}
static enum anv_native_status unbind(void *context, uint64_t token, uint64_t address, uint64_t size)
{
   struct provider *p = context;
   assert(token && p->pages[token] && address && size);
   p->unbinds++;
   return p->unbind_result;
}
static enum anv_native_status execute(void *context, uint64_t address, uint64_t size,
                                      uint64_t sequence, struct anv_native_completion *out)
{
   struct provider *p = context;
   assert(address == 0x100008 && size == 8 && sequence > p->sequence);
   p->sequence = sequence;
   p->executes++;
   if (p->execute_result != ANV_NATIVE_OK && p->bad_completion != 4)
      return p->execute_result;
   *out = (struct anv_native_completion){sequence, 0x80000001};
   if (p->bad_completion == 1) out->sequence--;
   if (p->bad_completion == 2) out->irq_identity = 0;
   if (p->bad_completion == 3) out->irq_identity = 0x80000101;
   return p->execute_result;
}
static enum anv_native_status zero_range(void *context, uint64_t address, uint64_t size, bool install)
{
   struct provider *p = context;
   assert(address && !(address & 4095) && size && !(size & 4095));
   assert(address < (1ull << 48) && size <= (1ull << 48) - address);
   p->zero_calls++;
   if (p->zero_result != ANV_NATIVE_OK) return p->zero_result;
   if (install) { assert(!p->zero_size); p->zero_address = address; p->zero_size = size; }
   else { assert(p->zero_address == address && p->zero_size == size); p->zero_address = p->zero_size = 0; }
   return ANV_NATIVE_OK;
}
static const struct anv_native_memory_ops ops = {allocate, release, bind, unbind, execute, zero_range, NULL, NULL, NULL, NULL};
static void *concurrent(void *data)
{
   struct aluminos_anv_owner *owner = data;
   for (unsigned i = 0; i < 100; i++) {
      uint32_t handle = 0; uint64_t actual = 0; void *cpu = NULL;
      assert(aluminos_anv_memory_allocate(owner, 17, 3, &handle, &actual) == ANV_NATIVE_OK);
      assert(actual == 4096);
      assert(aluminos_anv_memory_map(owner, handle, 0, 4096, &cpu) == ANV_NATIVE_OK);
      memset(cpu, 0x5a, 4096);
      assert(aluminos_anv_memory_release(owner, handle) == ANV_NATIVE_OK);
   }
   return NULL;
}
static void qualify_zero_range(void)
{
   struct provider p = {0};
   const uint64_t base = 0x8000000000ull, bytes = 8ull << 30;
   struct aluminos_anv_owner *o = aluminos_anv_owner_create(&p, &ops);
   assert(aluminos_anv_memory_zero_range(o, base, bytes, true) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_claim(o) == ANV_NATIVE_OK);
   const uint64_t bad[][2] = {{0,4096},{1,4096},{base,0},{base,1},
      {1ull<<48,4096},{0xffff000000001000ull,4096},{(1ull<<48)-4096,8192},{base,UINT64_MAX}};
   for (unsigned i=0;i<sizeof(bad)/sizeof(bad[0]);i++)
      assert(aluminos_anv_memory_zero_range(o,bad[i][0],bad[i][1],true)==ANV_NATIVE_INVALID);
   assert(!p.zero_calls);
   p.zero_result = ANV_NATIVE_NOMEM;
   assert(aluminos_anv_memory_zero_range(o,base,bytes,true)==ANV_NATIVE_NOMEM);
   p.zero_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_zero_range(o,base,bytes,true)==ANV_NATIVE_OK);
   assert(p.zero_calls==2 && p.zero_size==bytes);
   assert(aluminos_anv_owner_unclaim(o)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_owner_destroy(o)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_memory_zero_range(o,base,bytes,true)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_memory_zero_range(o,base+4096,bytes,false)==ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_zero_range(o,base,4096,false)==ANV_NATIVE_INVALID);
   assert(p.zero_calls==2);
   uint32_t handle; uint64_t actual;
   assert(aluminos_anv_memory_allocate(o,4096, 3,&handle,&actual)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_bind(o,handle,base+bytes-4096)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_zero_range(o,base,bytes,false)==ANV_NATIVE_BUSY);
   assert(p.zero_calls==2);
   p.unbind_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_memory_unbind(o,handle)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_memory_zero_range(o,base,bytes,false)==ANV_NATIVE_BUSY);
   p.unbind_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_unbind(o,handle)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_bind(o,handle,base+bytes)==ANV_NATIVE_OK);
   p.zero_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_memory_zero_range(o,base,bytes,false)==ANV_NATIVE_BUSY);
   assert(p.zero_size==bytes);
   p.zero_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_zero_range(o,base,bytes,false)==ANV_NATIVE_OK);
   // Installing over a live BO is rejected before invoking the provider.
   unsigned calls=p.zero_calls;
   assert(aluminos_anv_memory_zero_range(o,base+bytes,4096,true)==ANV_NATIVE_BUSY);
   assert(p.zero_calls==calls);
   assert(aluminos_anv_memory_unbind(o,handle)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_release(o,handle)==ANV_NATIVE_OK);
   // Canonical high addresses are normalized before the hardware callback.
   assert(aluminos_anv_memory_zero_range(o,UINT64_C(0xfffffffffffff000),4096,true)==ANV_NATIVE_OK);
   assert(p.zero_address==(1ull<<48)-4096);
   assert(aluminos_anv_memory_zero_range(o,(1ull<<48)-4096,4096,false)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_unclaim(o)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_destroy(o)==ANV_NATIVE_OK);
   for (unsigned failure=0;failure<3;failure++) {
      struct provider *lost=calloc(1,sizeof(*lost));
      o=aluminos_anv_owner_create(lost,&ops);
      assert(aluminos_anv_owner_claim(o)==ANV_NATIVE_OK);
      if (failure) assert(aluminos_anv_memory_zero_range(o,base,bytes,true)==ANV_NATIVE_OK);
      lost->zero_result=failure==2?(enum anv_native_status)99:ANV_NATIVE_LOST;
      assert(aluminos_anv_memory_zero_range(o,base,bytes,!failure)==ANV_NATIVE_LOST);
      calls=lost->zero_calls;
      assert(aluminos_anv_memory_zero_range(o,base,bytes,false)==ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_unclaim(o)==ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_destroy(o)==ANV_NATIVE_LOST);
      assert(lost->zero_calls==calls);
      if (failure) assert(lost->zero_size==bytes);
   }
   struct anv_native_memory_ops missing=ops;missing.zero_range=NULL;
   o=aluminos_anv_owner_create(&p,&missing);
   assert(aluminos_anv_owner_claim(o)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_zero_range(o,base,bytes,true)==ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_unclaim(o)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_destroy(o)==ANV_NATIVE_OK);
}
struct device_claim_attempt {
   struct aluminos_anv_owner *owner;
   enum anv_native_status result;
};
static void *claim_device(void *data)
{
   struct device_claim_attempt *attempt = data;
   attempt->result = aluminos_anv_owner_device_claim(attempt->owner);
   return NULL;
}
static void qualify_device_claim(void)
{
   struct provider provider = {0};
   struct aluminos_anv_owner *owner = aluminos_anv_owner_create(&provider, &ops);
   assert(owner);
   assert(aluminos_anv_owner_device_claim(NULL) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_device_claim(owner) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_device_status(owner) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
   for (unsigned cycle = 0; cycle < 16; cycle++) {
      pthread_t threads[4];
      struct device_claim_attempt attempts[4];
      for (unsigned i = 0; i < 4; i++) {
         attempts[i].owner = owner;
         assert(!pthread_create(&threads[i], NULL, claim_device, &attempts[i]));
      }
      unsigned admitted = 0;
      for (unsigned i = 0; i < 4; i++) {
         assert(!pthread_join(threads[i], NULL));
         assert(attempts[i].result == ANV_NATIVE_OK || attempts[i].result == ANV_NATIVE_BUSY);
         admitted += attempts[i].result == ANV_NATIVE_OK;
      }
      assert(admitted == 1);
      assert(aluminos_anv_owner_device_status(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_BUSY);
      assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_BUSY);
      uint32_t handle; uint64_t bytes;
      assert(aluminos_anv_memory_allocate(owner, 4096, 3, &handle, &bytes) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_BUSY);
      assert(aluminos_anv_memory_release(owner, handle) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_zero_range(owner, 0x8000000000ull, 8192, true) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_BUSY);
      assert(aluminos_anv_memory_zero_range(owner, 0x8000000000ull, 8192, false) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_INVALID);
   }
   assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_OK);
   owner = aluminos_anv_owner_create(&provider, &ops);
   assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_device_claim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_mark_lost(owner) == ANV_NATIVE_LOST);
   assert(aluminos_anv_owner_device_status(owner) == ANV_NATIVE_LOST);
   assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_LOST);
   assert(aluminos_anv_owner_device_claim(owner) == ANV_NATIVE_LOST);
   assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_LOST);
}
static enum anv_native_status enqueue(void *context,uint64_t address,uint64_t size,uint64_t sequence)
{
   struct provider *p=context;
   assert(address==0x100008 && size==8 && sequence>p->sequence);
   p->sequence=sequence;
   return ANV_NATIVE_OK;
}
static enum anv_native_status retire(void *context,uint64_t target,struct anv_native_completion *completion)
{
   struct provider *p=context;
   assert(!p->unbinds);
   p->executes++;
   assert(target && target<=p->sequence);
   *completion=(struct anv_native_completion){target,target==p->sequence ? 0x80000001u : 0};
   return ANV_NATIVE_OK;
}
static enum anv_native_status poll_busy(void *context,uint64_t receipt,struct anv_native_completion *completion)
{
   struct provider *p=context;
   if (receipt==p->completed_prefix)
      *completion=(struct anv_native_completion){receipt,0};
   return ANV_NATIVE_BUSY;
}
static enum anv_native_status poll_previous_terminal(void *context,uint64_t receipt,struct anv_native_completion *completion)
{
   struct provider *p=context;
   if (receipt != p->completed_prefix) return ANV_NATIVE_BUSY;
   *completion=(struct anv_native_completion){receipt,0x80000001u};
   return ANV_NATIVE_OK;
}
static void check_cross_client_retirement(void)
{
   struct provider p={0};
   struct anv_native_memory_ops split=ops;
   split.submit_render=enqueue;
   split.retire_render=retire;
   split.poll_render=poll_previous_terminal;
   struct aluminos_anv_owner *owner=aluminos_anv_owner_create(&p,&split);
   uint32_t handle;
   uint64_t bytes,first,second;
   assert(owner && aluminos_anv_owner_claim(owner)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_allocate(owner,4096,3,&handle,&bytes)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_bind(owner,handle,0x100000)==ANV_NATIVE_OK);
   assert(aluminos_anv_submit_render(owner,0x100008,8,&first)==ANV_NATIVE_OK);
   p.completed_prefix=first; // Another client acquired the engine and retired this batch.
   assert(aluminos_anv_submit_render(owner,0x100008,8,&second)==ANV_NATIVE_OK);
   assert(aluminos_anv_poll_render(owner,first)==ANV_NATIVE_OK);
   assert(aluminos_anv_poll_render(owner,second)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_retire_render(owner,second)==ANV_NATIVE_OK && p.executes==1);
   assert(aluminos_anv_memory_unbind(owner,handle)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_release(owner,handle)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_unclaim(owner)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_destroy(owner)==ANV_NATIVE_OK);
}
static void check_loss_with_pending_render(void)
{
   struct provider p = {0};
   struct anv_native_memory_ops split = ops;
   split.submit_render = enqueue;
   split.retire_render = retire;
   split.poll_render = poll_busy;
   struct aluminos_anv_owner *owner = aluminos_anv_owner_create(&p, &split);
   uint32_t handle;
   uint64_t bytes, receipt;
   assert(owner && aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_memory_allocate(owner,4096,3,&handle,&bytes) == ANV_NATIVE_OK);
   assert(aluminos_anv_memory_bind(owner,handle,0x100000) == ANV_NATIVE_OK);
   assert(aluminos_anv_submit_render(owner,0x100008,8,&receipt) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_mark_lost(owner) == ANV_NATIVE_LOST);
   assert(aluminos_anv_poll_render(owner,receipt) == ANV_NATIVE_LOST);
   assert(aluminos_anv_memory_unbind(owner,handle) == ANV_NATIVE_LOST);
   assert(p.executes == 0 && p.unbinds == 0);
}
static void check_pending_unbind(void)
{
   struct provider p={0};
   struct anv_native_memory_ops split=ops;
   split.submit_render=enqueue;
   split.retire_render=retire;
   split.poll_render=poll_busy;
   struct aluminos_anv_owner *o=aluminos_anv_owner_create(&p,&split);
   uint32_t handle;
   uint64_t bytes,receipt;
   assert(o && aluminos_anv_owner_claim(o)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_allocate(o,4096, 3,&handle,&bytes)==ANV_NATIVE_OK);
   assert(aluminos_anv_memory_bind(o,handle,0x100000)==ANV_NATIVE_OK);
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==1);
   assert(aluminos_anv_poll_render(o,receipt)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==2);
   uint32_t fresh;
   assert(aluminos_anv_memory_allocate(o,4096,3,&fresh,&bytes)==ANV_NATIVE_OK);
   assert(fresh != handle && p.executes == 0);
   assert(aluminos_anv_memory_release(o,handle)==ANV_NATIVE_BUSY && p.executes==0);
   assert(aluminos_anv_memory_release(o,fresh)==ANV_NATIVE_OK && p.executes==0);
   void *mapping = NULL;
   assert(aluminos_anv_memory_map(o, handle, 0, bytes, &mapping) == ANV_NATIVE_OK);
   assert(mapping && p.executes == 0);
   assert(aluminos_anv_poll_render(o, receipt) == ANV_NATIVE_BUSY);
   p.completed_prefix=1;
   assert(aluminos_anv_poll_render(o,1)==ANV_NATIVE_OK);
   assert(aluminos_anv_retire_render(o,1)==ANV_NATIVE_OK && p.executes==0);
   assert(aluminos_anv_retire_render(o,3)==ANV_NATIVE_INVALID && p.executes==0);
   assert(aluminos_anv_poll_render(o,receipt)==ANV_NATIVE_BUSY);
   assert(p.executes==0);
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==3);
   assert(p.executes==0);
   p.completed_prefix=2;
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==4);
   assert(p.executes==0);
   // Fill the remaining 16-deep pipeline slots without retiring; the 19th
   // (17th in-flight past retired=1, since 4 did not poll) triggers backpressure.
   for (uint64_t seq = 5; seq <= 17; seq++) {
      assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==seq);
      assert(p.executes==0);
   }
   // Submitting 18 polls completed_prefix=2, freeing one slot without retiring.
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==18);
   assert(p.executes==0);
   // Submitting 19 hits full depth (16 in-flight: 3..18) and retires oldest (3).
   assert(aluminos_anv_submit_render(o,0x100008,8,&receipt)==ANV_NATIVE_OK && receipt==19);
   assert(p.executes==1);
   assert(aluminos_anv_poll_render(o,4)==ANV_NATIVE_BUSY);
   assert(aluminos_anv_has_render_queue(o));
   assert(aluminos_anv_set_render_pipeline(o,false)==ANV_NATIVE_OK && p.executes==2);
   assert(!aluminos_anv_has_render_queue(o));
   assert(aluminos_anv_set_render_pipeline(o,true)==ANV_NATIVE_OK);
   assert(aluminos_anv_has_render_queue(o));
   assert(aluminos_anv_memory_unbind(o,handle)==ANV_NATIVE_OK && p.executes==2);
   assert(aluminos_anv_poll_render(o,receipt)==ANV_NATIVE_OK);
   assert(aluminos_anv_retire_render(o,receipt)==ANV_NATIVE_OK && p.executes==2);
   assert(aluminos_anv_memory_release(o,handle)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_unclaim(o)==ANV_NATIVE_OK);
   assert(aluminos_anv_owner_destroy(o)==ANV_NATIVE_OK);
}
int main(void)
{
   check_loss_with_pending_render();
   check_cross_client_retirement();
   check_pending_unbind();
   qualify_zero_range();
   qualify_device_claim();
   struct provider provider = {0};
   struct aluminos_anv_owner *owner = aluminos_anv_owner_create(&provider, &ops);
   assert(owner);
   assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_BUSY);
   assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_BUSY);
   uint32_t a = 77, b = 0; uint64_t size = 77;
   assert(aluminos_anv_memory_allocate(owner, UINT64_MAX, 3, &a, &size) == ANV_NATIVE_INVALID);
   assert(a == 77 && size == 77 && provider.allocs == 0);
   provider.alloc_result = ANV_NATIVE_NOMEM;
   assert(aluminos_anv_memory_allocate(owner, 1, 3, &a, &size) == ANV_NATIVE_NOMEM);
   assert(a == 77 && size == 77);
   provider.alloc_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_allocate(owner, 4097, 1, &a, &size) == ANV_NATIVE_OK && size == 8192);
   assert(aluminos_anv_memory_allocate(owner, 4096, 3, &b, &size) == ANV_NATIVE_OK && b > a);
   assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_BUSY);
   assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_BUSY);
   void *cpu = NULL;
   assert(aluminos_anv_memory_map(owner, a, 8191, 2, &cpu) == ANV_NATIVE_INVALID && cpu == NULL);
   assert(aluminos_anv_memory_map(owner, a, UINT64_MAX, 1, &cpu) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_map(owner, a, 8191, 1, &cpu) == ANV_NATIVE_OK);
   *(unsigned char *)cpu = 123;
   assert(((unsigned char *)provider.pages[1])[8191] == 123);
   for (unsigned i = 0; i < 4; i++) {
      uint64_t address[] = {0, 1, 1ull << 48, 0xffff000000001000ull};
      assert(aluminos_anv_memory_bind(owner, a, address[i]) == ANV_NATIVE_INVALID);
   }
   assert(provider.binds == 0);
   provider.bind_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_memory_bind(owner, a, 0x100000) == ANV_NATIVE_BUSY);
   provider.bind_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_bind(owner, a, 0x100000) == ANV_NATIVE_OK);
   assert(aluminos_anv_execute(owner, 0x100001, 8) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_execute(owner, 0x100008, 0) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_execute(owner, 0x100008, 7) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_execute(owner, 0x101ff8, 12) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_execute(owner, 0x200000, 8) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_execute(owner, 0xffff000000100008ull, 8) == ANV_NATIVE_INVALID);
   assert(provider.executes == 0);
   provider.execute_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_BUSY);
   provider.execute_result = ANV_NATIVE_OK;
   assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_OK);
   assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_OK);
   assert(provider.executes == 3 && provider.sequence == 3);
   assert(aluminos_anv_memory_bind(owner, b, 0x101000) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_BUSY && provider.releases == 0);
   provider.unbind_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_memory_unbind(owner, a) == ANV_NATIVE_BUSY);
   assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_BUSY);
   provider.unbind_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_unbind(owner, a) == ANV_NATIVE_OK);
   assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_bind(owner, a, 0xfffffffffffff000ull) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_bind(owner, b, 0xfffffffffffff000ull) == ANV_NATIVE_OK);
   assert(aluminos_anv_memory_unbind(owner, b) == ANV_NATIVE_OK);
   provider.release_result = ANV_NATIVE_BUSY;
   assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_BUSY);
   provider.release_result = ANV_NATIVE_OK;
   assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_OK);
   assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_map(owner, a, 0, 1, &cpu) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_memory_release(owner, b) == ANV_NATIVE_OK);
   pthread_t threads[4];
   for (unsigned i = 0; i < 4; i++) assert(!pthread_create(&threads[i], NULL, concurrent, owner));
   for (unsigned i = 0; i < 4; i++) assert(!pthread_join(threads[i], NULL));
   assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_OK);
   assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_INVALID);
   assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_OK);

   /* Loss is terminal and retains backing, including ambiguous partial bind. */
   for (unsigned failure = 0; failure < 4; failure++) {
      struct provider *p = calloc(1, sizeof(*p));
      owner = aluminos_anv_owner_create(p, &ops);
      assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
      p->malformed = failure == 0;
      a = 77; size = 77;
      if (!failure) {
         assert(aluminos_anv_memory_allocate(owner, 4096, 3, &a, &size) == ANV_NATIVE_LOST);
         assert(a == 77 && size == 77);
      } else {
         assert(aluminos_anv_memory_allocate(owner, 4096, 3, &a, &size) == ANV_NATIVE_OK);
         if (failure == 1) p->bind_result = ANV_NATIVE_LOST;
         enum anv_native_status result = aluminos_anv_memory_bind(owner, a, 0x100000);
         if (failure == 1) assert(result == ANV_NATIVE_LOST);
         else {
            assert(result == ANV_NATIVE_OK);
            p->unbind_result = failure == 2 ? ANV_NATIVE_LOST : ANV_NATIVE_OK;
            result = aluminos_anv_memory_unbind(owner, a);
            if (failure == 2) assert(result == ANV_NATIVE_LOST);
            else {
               assert(result == ANV_NATIVE_OK);
               p->release_result = ANV_NATIVE_LOST;
               assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_LOST);
            }
         }
      }
      unsigned calls = p->releases;
      assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_LOST);
      assert(aluminos_anv_memory_map(owner, a, 0, 1, &cpu) == ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_LOST);
      assert(p->releases == calls && p->pages[1]);
      /* Intentionally retained until test-process exit, just as DMA quarantine
       * must retain it until a separately proven hardware reset. */
   }
   /* Stale/missing/wrong IRQ receipts, partial failures and timeouts quarantine
    * every allocation. These are adapter tests, not GPU execution evidence. */
   for (unsigned failure = 0; failure < 6; failure++) {
      struct provider *p = calloc(1, sizeof(*p));
      owner = aluminos_anv_owner_create(p, &ops);
      assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_allocate(owner, 4096, 3, &a, &size) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_bind(owner, a, 0x100000) == ANV_NATIVE_OK);
      p->bad_completion = failure;
      if (!failure) p->execute_result = ANV_NATIVE_LOST;
      if (failure == 4) p->execute_result = ANV_NATIVE_BUSY;
      if (failure == 5) p->execute_result = (enum anv_native_status)99;
      assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_LOST);
      assert(aluminos_anv_execute(owner, 0x100008, 8) == ANV_NATIVE_LOST);
      assert(aluminos_anv_memory_unbind(owner, a) == ANV_NATIVE_LOST);
      assert(aluminos_anv_memory_release(owner, a) == ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_reclaim(owner) == ANV_NATIVE_LOST);
      assert(p->executes == 1 && !p->unbinds && !p->releases && p->pages[1]);
   }
   /* Software teardown with leaked allocations (no hardware failure) can be
    * cleanly reclaimed on process exit so the next launch can re-claim owner. */
   {
      struct provider *p = calloc(1, sizeof(*p));
      owner = aluminos_anv_owner_create(p, &ops);
      assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_claim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_allocate(owner, 4096, 3, &a, &size) == ANV_NATIVE_OK);
      assert(aluminos_anv_memory_bind(owner, a, 0x100000) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_device_unclaim(owner) == ANV_NATIVE_BUSY);
      assert(aluminos_anv_owner_mark_lost(owner) == ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_LOST);
      assert(aluminos_anv_owner_reclaim(owner) == ANV_NATIVE_OK);
      assert(p->unbinds == 1 && p->releases == 1);
      assert(aluminos_anv_owner_claim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_unclaim(owner) == ANV_NATIVE_OK);
      assert(aluminos_anv_owner_destroy(owner) == ANV_NATIVE_OK);
      free(p);
   }
   return 0;
}
