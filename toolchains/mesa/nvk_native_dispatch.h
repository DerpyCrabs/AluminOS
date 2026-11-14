/* SPDX-License-Identifier: MIT */
#pragma once
#include <stdint.h>
#include <stdbool.h>
struct aluminos_nvk_dispatch;
/* The creating native task supplies the device's admitted home. Calls retain
 * their typed argument storage until completion; no task migration or per-call
 * allocation is involved. Destruction requires all clients to have joined. */
struct aluminos_nvk_dispatch *aluminos_nvk_dispatch_create(void *context);
int32_t aluminos_nvk_dispatch_call(struct aluminos_nvk_dispatch *,
                                 int32_t (*invoke)(void *, void *), void *argument);
void aluminos_nvk_dispatch_destroy(struct aluminos_nvk_dispatch *);

/* Native GPU retirement, after every Vulkan/scene lease is released. Rejects
 * live leases; joins all device-home services before hardware teardown. */
bool aluminos_nvk_dispatch_finish(void);

/* name must have static lifetime. */
int32_t aluminos_nvk_dispatch_call_named(struct aluminos_nvk_dispatch *, const char *name,
                                       int32_t (*invoke)(void *, void *), void *argument);

/* Optional one-shot diagnostic capture; no effect on queue ownership. */
void aluminos_nvk_dispatch_profile_begin(void);
void aluminos_nvk_dispatch_profile_end(void);
