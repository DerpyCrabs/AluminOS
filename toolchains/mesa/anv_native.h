/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_H
#define ALUMINOS_ANV_NATIVE_H
#include "vk_instance.h"
#include "anv_native_memory.h"
#include "intel_native_device.h"
struct aluminos_anv_owner;
struct anv_device;
struct anv_bo;
struct anv_image;
VkResult aluminos_anv_bind_read_image(struct anv_device *, struct anv_image *, struct anv_bo *);
VkResult aluminos_anv_import_read_bo(struct anv_device *destination, struct anv_device *source,
                                    const struct anv_bo *buffer, aluminos_anv_import_read_fn retain,
                                    struct anv_bo **out);
VkResult aluminos_anv_unmap_bo(struct anv_device *, struct anv_bo *, void *, size_t, bool);
/* Borrow one already admitted GPU owner until this Vulkan instance and its
 * children are destroyed. No implicit device enumeration or hardware fallback. */
VkResult aluminos_anv_create_instance(struct aluminos_anv_owner *,
                                     const struct aluminos_intel_device_snapshot *, bool worker_access,
                                     const VkInstanceCreateInfo *,
                                     const VkAllocationCallbacks *, VkInstance *);
struct aluminos_wsi_consumer;
VkResult aluminos_desktop_window_presenter(bool, uint64_t, VkDevice, const VkSwapchainCreateInfoKHR *, struct aluminos_wsi_consumer *);
void *aluminos_anv_output_create(const void *scanout);
void aluminos_anv_output_destroy(void *context);
VkResult aluminos_anv_wsi_presenter(const void *,VkDevice,uint32_t,const VkSwapchainCreateInfoKHR *,struct aluminos_wsi_consumer *);
PFN_vkVoidFunction aluminos_anv_application_proc(VkInstance,const char *);
VkResult aluminos_anv_application_surface(uint64_t, VkInstance, const VkAllocationCallbacks *, VkSurfaceKHR *);
bool aluminos_anv_render_qualification(VkDevice, VkQueue,
                                       const VkPhysicalDeviceMemoryProperties *, unsigned, uint8_t *, size_t);
struct aluminos_anv_session;
struct anv_queue;
VkResult gfx125_aluminos_restore_render_queue(struct anv_queue *);
VkResult gfx30_aluminos_restore_render_queue(struct anv_queue *);
VkResult aluminos_anv_session_restore_queue(struct aluminos_anv_session *);
VkResult aluminos_anv_probe_window_import(struct aluminos_anv_session *, struct aluminos_anv_session *,
                                     aluminos_anv_import_read_fn);
bool aluminos_anv_probe_h264(struct aluminos_anv_session *);
VkResult aluminos_anv_session_open(struct aluminos_anv_owner *,
                                   const struct aluminos_intel_device_snapshot *,
                                   struct aluminos_anv_session **);
int aluminos_anv_session_probe_frame(struct aluminos_anv_session *, uint8_t *, size_t);
VkResult aluminos_anv_session_add_output(struct aluminos_anv_session *, uint32_t, uint32_t);
VkResult aluminos_anv_session_create_compositor(struct aluminos_anv_session *, uint32_t, uint32_t);
struct aluminos_skia_context;
VkResult aluminos_anv_session_skia_context(struct aluminos_anv_session *, struct aluminos_skia_context *);
struct anv_publication;
struct aluminos_nvk_published_image;
void aluminos_anv_session_attach_application(struct aluminos_anv_session *, struct aluminos_anv_owner *,
                                            aluminos_anv_import_read_fn);
VkResult aluminos_anv_session_import_read(struct aluminos_anv_session *, const struct aluminos_nvk_published_image *,
                                         aluminos_anv_import_read_fn, struct anv_publication **);
VkResult aluminos_anv_session_import(struct aluminos_anv_session *, const struct aluminos_nvk_published_image *, struct anv_publication **);
VkResult aluminos_anv_session_release(struct aluminos_anv_session *, struct anv_publication *);
struct desktop_draw;
struct desktop_texture;
struct aluminos_nvk_rect;
void aluminos_anv_desktop_texture_release(struct aluminos_anv_session *, struct desktop_texture *);
VkResult aluminos_anv_session_draw(struct aluminos_anv_session *, struct desktop_draw *,
                                  uint32_t, uint32_t, const uint8_t **, size_t,
                                  const struct aluminos_nvk_rect *, uint32_t, uint64_t *uploaded);
uint64_t aluminos_anv_session_output_address(struct aluminos_anv_session *,unsigned);
void aluminos_anv_session_close(struct aluminos_anv_session *);
void aluminos_anv_release_instance_owner(struct aluminos_anv_owner *);
/* Implemented by the native physical-device backend. */
VkResult aluminos_anv_enumerate(struct vk_instance *);
#endif
