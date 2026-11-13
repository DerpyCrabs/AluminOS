/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
typedef int VkResult;
#define VK_SUCCESS 0
#define VK_ERROR_UNKNOWN -13
struct nvkmd_ctx_exec {uint64_t addr; uint32_t size_B; bool incomplete, no_prefetch;};
#include "nvk_native_exec_batch.h"
static unsigned calls, seen, counts[8];
static struct nvkmd_ctx_exec received[1200];
static int emit(void *data, uint32_t n, const struct nvkmd_ctx_exec *items) {
   if (data) return -4;
   assert(n && n<=510 && !items[n-1].incomplete);
   counts[calls++]=n;
   for(unsigned i=0;i<n;i++) received[seen++]=items[i];
   return 0;
}
int main(void) {
   struct nvk_native_exec_batch b={0};
   assert(!nvk_native_exec_batch_flush(&b,emit,0) && calls==0);
   /* Four logical command buffers, preserving graphics/compute/copy words. */
   for(unsigned cb=0;cb<4;cb++) for(unsigned i=0;i<3;i++) {
      unsigned id=cb*3+i;
      struct nvkmd_ctx_exec x={id,4,i==0,i==1};
      assert(!nvk_native_exec_batch_add(&b,x,emit,0));
   }
   assert(!nvk_native_exec_batch_flush(&b,emit,0) && calls==1 && seen==12);
   for(unsigned i=0;i<12;i++) assert(received[i].addr==i && received[i].no_prefetch==(i%3==1) && received[i].incomplete==(i%3==0));
   calls=seen=0;
   /* A method starts just before capacity and continues after it. */
   for(unsigned i=0;i<1023;i++) {
      struct nvkmd_ctx_exec x={i,4,i==509,i%7==0};
      assert(!nvk_native_exec_batch_add(&b,x,emit,0));
   }
   assert(!nvk_native_exec_batch_flush(&b,emit,0));
   assert(calls==3 && counts[0]==509 && counts[1]==510 && counts[2]==4);
   for(unsigned i=0;i<1023;i++) assert(received[i].addr==i && received[i].no_prefetch==(i%7==0));
   /* A failed publication must not consume or overwrite the pending batch. */
   calls=seen=0;
   for(unsigned i=0;i<510;i++) {
      struct nvkmd_ctx_exec x={i,4,false,false};
      assert(!nvk_native_exec_batch_add(&b,x,emit,0));
   }
   struct nvkmd_ctx_exec rejected={9999,4,false,false};
   assert(nvk_native_exec_batch_add(&b,rejected,emit,&b)==-4);
   assert(b.count==510 && b.items[509].addr==509 && calls==0);
   assert(nvk_native_exec_batch_flush(&b,emit,&b)==-4 && b.count==510);
   b.count=0;
   /* Invalid unterminated chain cannot publish or fabricate completion. */
   calls=seen=0;
   for(unsigned i=0;i<510;i++) {
      struct nvkmd_ctx_exec x={i,4,true,false};
      assert(!nvk_native_exec_batch_add(&b,x,emit,0));
   }
   assert(nvk_native_exec_batch_flush(&b,emit,0)==VK_ERROR_UNKNOWN && calls==0);
   struct nvkmd_ctx_exec x={510,4,false,false};
   assert(nvk_native_exec_batch_add(&b,x,emit,0)==VK_ERROR_UNKNOWN && calls==0);
   return 0;
}
