/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_SCENE_H
#define ALUMINOS_NVK_NATIVE_SCENE_H
#include "nvk_native.h"
struct aluminos_nvk_scene;
struct aluminos_nvk_surface;
struct aluminos_nvk_scene_draw {
   struct aluminos_nvk_surface *surface;
   uint32_t x, y, width, height, source_x, source_y;
   float color[4];
};
/* Exclusive owner borrow until destroy; call from a schedulable thread without
 * holding the browser State lock or an interrupt mask. One recording at a time.
 * Current native nvkmd submission is synchronous; this session submits the whole
 * frame once, never once per window. Future asynchronous retirement belongs here. */
VkResult aluminos_nvk_scene_create(void *, const struct aluminos_nvk_memory_ops *,
   const struct aluminos_nvk_render_info *, struct aluminos_nvk_scene **);
void aluminos_nvk_scene_destroy(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_begin(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_surface(struct aluminos_nvk_scene *, uint32_t, uint32_t, uint32_t,
   struct aluminos_nvk_surface **);
VkResult aluminos_nvk_scene_release(struct aluminos_nvk_scene *, struct aluminos_nvk_surface *);
VkResult aluminos_nvk_scene_upload(struct aluminos_nvk_scene *, struct aluminos_nvk_surface *,
   const void *, size_t, size_t, uint64_t *);
VkResult aluminos_nvk_scene_submit(struct aluminos_nvk_scene *, const struct aluminos_nvk_scene_draw *, uint32_t);
VkResult aluminos_nvk_scene_poll(struct aluminos_nvk_scene *, uint64_t *);
VkResult aluminos_nvk_scene_present(struct aluminos_nvk_scene *,
   const struct aluminos_nvk_scene_draw *, uint32_t, uint64_t *);
VkResult aluminos_nvk_scene_pending_submission(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
/* Qualification only, after presentation: actual scanout bytes, same format. */
VkResult aluminos_nvk_scene_readback(struct aluminos_nvk_scene *, void *, size_t, size_t);
/* Diagnostic process-wide physical pool, queried through the exclusive owner. */
VkResult aluminos_nvk_scene_budget(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
#endif
