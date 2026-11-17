/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#include <assert.h>
static struct anv_device device;
static unsigned initialized,finished;
void u_trace_context_init(struct u_trace_context *context,void *owner,uint32_t size,uint32_t indirect,
                         void *create,void *destroy,void *record,void *read,void *capture,void *get,void *release)
{
   assert(context==&device.ds.trace_context && owner==&device.ds);
   assert(size==sizeof(uint64_t) && indirect==12);
   assert(!create && !destroy && !record && !read && !capture && !get && !release);
   context->enabled_traces=~0u; /* Even a process-wide tracing request is overridden. */
   initialized++;
}
void u_trace_context_fini(struct u_trace_context *context)
{assert(context==&device.ds.trace_context && !context->enabled_traces);finished++;}
int main(void)
{
   for(unsigned i=0;i<4;i++) {
      anv_device_utrace_init(&device);
      assert(initialized==i+1 && finished==i && !device.ds.trace_context.enabled_traces);
      anv_device_utrace_finish(&device);
      assert(finished==i+1);
   }
}
