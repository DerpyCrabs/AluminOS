/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_NVK_NATIVE_H
#define ALUMINOS_NVK_NATIVE_H
#include "vk_instance.h"
/* Supplied by the native GPU owner. No implicit device enumeration or fallback. */
VkResult aluminos_nvk_enumerate(struct vk_instance *instance);
bool aluminos_nvk_build_id(uint8_t *output, size_t size);
#endif
