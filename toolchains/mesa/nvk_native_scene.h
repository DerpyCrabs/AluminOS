/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_SCENE_H
#define ALUMINOS_NVK_NATIVE_SCENE_H
#include "nvk_native.h"
struct aluminos_nvk_scene;
struct aluminos_nvk_surface;
#include "nvk_native_scene_image.h"
/* Exclusive owner borrow until destroy; call from a schedulable thread without
 * holding the browser State lock or an interrupt mask. One recording at a time.
 * The session submits a whole output frame once, never once per window.
 * render_ready retires texture/command readers after the GPU fence and starts
 * that output's flip. Each scanout remains owned until poll_output observes its
 * display notifier; other outputs may render while that flip remains pending. */
VkResult aluminos_nvk_scene_create(void *, const struct aluminos_nvk_memory_ops *,
   const struct aluminos_nvk_render_info *, struct aluminos_nvk_scene **);
/* Application-owned device/queue must outlive the scene. Call and submit on
 * the externally synchronized graphics queue; destruction releases only scene
 * resources, never the borrowed instance/device. */
VkResult aluminos_nvk_scene_create_on_device(VkDevice, VkQueue, struct aluminos_nvk_scene **);
bool aluminos_nvk_scene_qualify_borrowed(struct aluminos_nvk_scene *);
/* Same-device swapchain image, retained by caller through scene release.
 * Producer's PRESENT_SRC transition and semaphore waits precede scene submission
 * on the same queue. The scene restores PRESENT_SRC before its fence signals. */
VkResult aluminos_nvk_scene_import_present(struct aluminos_nvk_scene *, VkImage, uint32_t output,
   struct aluminos_nvk_surface **);
/* Await all GPU producers and output notifiers; failure retains ownership. */
VkResult aluminos_nvk_scene_retire(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_destroy(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_begin(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_begin_output(struct aluminos_nvk_scene *, uint32_t);
VkResult aluminos_nvk_scene_begin_output_mode(struct aluminos_nvk_scene *, uint32_t, VkPresentModeKHR);
VkResult aluminos_nvk_scene_render_ready(struct aluminos_nvk_scene *);
VkResult aluminos_nvk_scene_poll_output(struct aluminos_nvk_scene *, uint32_t, uint64_t *);
VkResult aluminos_nvk_scene_surface(struct aluminos_nvk_scene *, uint32_t, uint32_t, uint32_t,
   struct aluminos_nvk_surface **);
VkResult aluminos_nvk_scene_release(struct aluminos_nvk_scene *, struct aluminos_nvk_surface *);
VkResult aluminos_nvk_scene_upload(struct aluminos_nvk_scene *, struct aluminos_nvk_surface *,
   const void *, size_t, size_t, uint64_t *);
VkResult aluminos_nvk_scene_try_direct(struct aluminos_nvk_scene *,uint32_t,struct aluminos_nvk_surface *);
VkResult aluminos_nvk_scene_submit_rows(struct aluminos_nvk_scene *,const struct aluminos_nvk_scene_draw *,uint32_t,uint32_t,uint32_t);
VkResult aluminos_nvk_scene_submit_rects(struct aluminos_nvk_scene *,const struct aluminos_nvk_scene_draw *,uint32_t,const struct aluminos_nvk_scanout_rect *,uint32_t);
VkResult aluminos_nvk_scene_submit(struct aluminos_nvk_scene *, const struct aluminos_nvk_scene_draw *, uint32_t);
VkResult aluminos_nvk_scene_poll(struct aluminos_nvk_scene *, uint64_t *);
VkResult aluminos_nvk_scene_present(struct aluminos_nvk_scene *,
   const struct aluminos_nvk_scene_draw *, uint32_t, uint64_t *);
VkResult aluminos_nvk_scene_pending_submission(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
/* Hardware command timestamps; no query read or wait in this accessor.
 * VK_NOT_READY means no completed sample (including unsupported timestamps). */
VkResult aluminos_nvk_scene_gpu_times(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
/* Qualification only, after presentation: actual scanout bytes, same format. */
VkResult aluminos_nvk_scene_readback_output(struct aluminos_nvk_scene *, uint32_t, void *, size_t, size_t);
VkResult aluminos_nvk_scene_readback(struct aluminos_nvk_scene *, void *, size_t, size_t);
/* Diagnostic process-wide physical pool, queried through the exclusive owner. */
VkResult aluminos_nvk_scene_budget(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
VkResult aluminos_nvk_scene_memory_usage(struct aluminos_nvk_scene *, uint64_t *, uint64_t *);
#endif
