/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_SKIA_NATIVE_CONTEXT_H
#define ALUMINOS_SKIA_NATIVE_CONTEXT_H
#include <vulkan/vulkan.h>
#ifdef __cplusplus
extern "C" {
#endif
struct aluminos_nvk_scene;
/* Borrowed handles. Caller must release every Skia object before scene destroy;
 * no scene frame may be recording/pending while this qualification runs. */
struct aluminos_skia_context {
    VkInstance instance;
    VkPhysicalDevice physical;
    VkDevice device;
    VkQueue queue;
    PFN_vkGetInstanceProcAddr instance_proc;
    PFN_vkGetDeviceProcAddr device_proc;
    uint32_t width,height;
    VkFormat format;
};
VkResult aluminos_nvk_scene_skia_context(struct aluminos_nvk_scene*,struct aluminos_skia_context*);
int aluminos_skia_qualify(struct aluminos_nvk_scene*);
#ifdef __cplusplus
}
#endif
#endif
