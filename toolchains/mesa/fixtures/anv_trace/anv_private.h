/* SPDX-License-Identifier: MIT */
#ifndef ANV_TRACE_FIXTURE_PRIVATE_H
#define ANV_TRACE_FIXTURE_PRIVATE_H
#include <stddef.h>
#include <stdint.h>
struct u_trace_context {unsigned enabled_traces;};
struct anv_device {struct {struct u_trace_context trace_context;} ds;};
#define p_atomic_set(pointer,value) (*(pointer)=(value))
void u_trace_context_init(struct u_trace_context *,void *,uint32_t,uint32_t,
                         void *,void *,void *,void *,void *,void *,void *);
void u_trace_context_fini(struct u_trace_context *);
void anv_device_utrace_init(struct anv_device *);
void anv_device_utrace_finish(struct anv_device *);
#endif
