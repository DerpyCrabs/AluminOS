/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_QUEUE_H
#define ALUMINOS_ANV_NATIVE_QUEUE_H
/* Include after anv_private.h. */
VkResult aluminos_anv_queue_exec_locked(struct anv_queue *, uint32_t,
   const struct vk_sync_wait *, uint32_t, struct anv_cmd_buffer **, uint32_t,
   const struct vk_sync_signal *, struct anv_query_pool *, uint32_t,
   struct anv_utrace_submit *);
VkResult aluminos_anv_queue_exec_async(struct anv_async_submit *, uint32_t,
   const struct vk_sync_wait *, uint32_t, const struct vk_sync_signal *);
#endif
