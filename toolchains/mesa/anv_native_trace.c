/* SPDX-License-Identifier: MIT */
#include "anv_private.h"
#ifdef HAVE_PERFETTO
#error Native GPU timestamp capture must be implemented before enabling Perfetto
#endif

void
anv_device_utrace_init(struct anv_device *device)
{
   /* Command buffers retain Mesa's ordinary CPU trace bookkeeping. Native
    * timestamp capture is not admitted: disable events before any command
    * buffer can borrow this context. No GPU capture callbacks are installed. */
   u_trace_context_init(&device->ds.trace_context, &device->ds,
                        sizeof(uint64_t), 12,
                        NULL, NULL, NULL, NULL, NULL, NULL, NULL);
   p_atomic_set(&device->ds.trace_context.enabled_traces, 0);
}

void
anv_device_utrace_finish(struct anv_device *device)
{
   u_trace_context_fini(&device->ds.trace_context);
}
