/* SPDX-License-Identifier: MIT */
#ifndef ALUMINOS_ANV_NATIVE_DEVICE_H
#define ALUMINOS_ANV_NATIVE_DEVICE_H
#include "anv_native.h"
struct anv_device;
struct vk_device;
struct vk_image;
bool aluminos_anv_image_supported(const struct vk_image *);
bool aluminos_anv_device_create_info_valid(const VkDeviceCreateInfo *);
VkResult aluminos_anv_device_acquire(struct anv_device *, const VkDeviceCreateInfo *, uint32_t);
bool aluminos_anv_device_release(struct anv_device *);
VkResult aluminos_anv_device_check_status(struct vk_device *);
#endif
