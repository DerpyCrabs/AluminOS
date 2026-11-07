/* SPDX-License-Identifier: MIT */
#pragma once
#include "nvk_native_wsi.h"
/* The display owner grants this connection exclusive presentation to output
 * until disconnect. No borrowed object or queue may outlive its VkDevice.
 * Submission is externally synchronized on the application's graphics queue;
 * FIFO backpressure can wait for the preceding output flip. poll only observes
 * completion and never submits commands from an AcquireNextImage caller. */
VkResult aluminos_nvk_wsi_presenter(VkDevice, uint32_t output,
   const VkSwapchainCreateInfoKHR *, struct aluminos_wsi_consumer *);

bool aluminos_nvk_wsi_presenter_qualify(VkDevice, VkQueue);
