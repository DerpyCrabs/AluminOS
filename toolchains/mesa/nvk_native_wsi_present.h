/* SPDX-License-Identifier: MIT */
#pragma once
#include "nvk_native_wsi.h"
/* The display owner grants this connection exclusive presentation to output
 * until disconnect. No borrowed object or queue may outlive its VkDevice.
 * Submission is externally synchronized on the application's graphics queue;
 * Direct output progress has its own task. Acquire can wait on a retired
 * receipt without polling sleeps; it never submits Vulkan queue commands. */
VkResult aluminos_nvk_wsi_presenter(VkDevice, uint32_t output,
   const VkSwapchainCreateInfoKHR *, struct aluminos_wsi_consumer *);

bool aluminos_nvk_wsi_presenter_qualify(VkDevice, VkQueue);

VkResult aluminos_nvk_wsi_direct(VkDevice,uint32_t,const VkSwapchainCreateInfoKHR *,struct aluminos_wsi_consumer *);
