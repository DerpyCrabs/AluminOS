"""Core offscreen image/buffer admission; no sparse or external-memory winsys."""
from target_intel_device import replace_once, remove_span
from target_anv_device import body


def adapt_image_lifecycle(text):
    text = replace_once(text, '#include "anv_private.h"',
                        '#include "anv_private.h"\n#include "anv_native_device.h"')
    text = remove_span(text, 'static void\nanv_image_finish_sparse_bindings(',
                       'bool\nanv_image_view_formats_incomplete(')
    text = replace_once(text, '   vk_image_init(&device->vk, &image->vk, pCreateInfo);',
                        '   vk_image_init(&device->vk, &image->vk, pCreateInfo);\n'
                        '   if (!aluminos_anv_image_supported(&image->vk)) {\n'
                        '      r = VK_ERROR_FEATURE_NOT_PRESENT;\n      goto fail;\n   }')
    text = replace_once(text, '   if (anv_image_is_sparse(image)) {\n      r = anv_image_init_sparse_bindings(image, create_info);\n      if (r != VK_SUCCESS)\n         goto fail;\n   }\n', '')
    text = replace_once(text, '   if (anv_image_is_sparse(image))\n      anv_image_finish_sparse_bindings(image);',
                        '   assert(!anv_image_is_sparse(image));')
    text = remove_span(text, '   if (pCreateInfo->flags & VK_IMAGE_CREATE_2_SPARSE_RESIDENCY_BIT_KHR) {',
                       '   const VkNativeBufferANDROID *gralloc_info =\n      vk_find_struct_const(pCreateInfo->pNext, NATIVE_BUFFER_ANDROID);')
    text = replace_once(text, '      return anv_image_init_from_gralloc(device, image, pCreateInfo,\n                                         gralloc_info);',
                        '      return VK_ERROR_FEATURE_NOT_PRESENT;')
    text = replace_once(text, '      return wsi_common_create_swapchain_image(&device->physical->wsi_device,\n                                               pCreateInfo,\n                                               pImage);',
                        '      return VK_ERROR_FEATURE_NOT_PRESENT;')
    text = body(text, 'static void\nanv_image_get_sparse_memory_requirements(',
                'void anv_GetImageSparseMemoryRequirements2(',
                '   *pSparseMemoryRequirementCount = 0;')
    text = remove_span(text, '      case VK_STRUCTURE_TYPE_BIND_IMAGE_MEMORY_SWAPCHAIN_INFO_KHR: {',
                       '#pragma GCC diagnostic push')
    text = replace_once(text, '#pragma GCC diagnostic push',
                        '      case VK_STRUCTURE_TYPE_BIND_IMAGE_MEMORY_SWAPCHAIN_INFO_KHR:\n'
                        '         return VK_ERROR_FEATURE_NOT_PRESENT;\n#pragma GCC diagnostic push')
    text = remove_span(text, '      case VK_STRUCTURE_TYPE_NATIVE_BUFFER_ANDROID: {',
                       '#pragma GCC diagnostic pop')
    text = replace_once(text, '#pragma GCC diagnostic pop',
                        '      case VK_STRUCTURE_TYPE_NATIVE_BUFFER_ANDROID:\n'
                        '         return VK_ERROR_FEATURE_NOT_PRESENT;\n#pragma GCC diagnostic pop')
    return text + """
VkResult
aluminos_anv_bind_read_image(struct anv_device *device, struct anv_image *image, struct anv_bo *bo)
{
   return anv_image_bind_address(device, image, ANV_IMAGE_MEMORY_BINDING_MAIN,
                                 (struct anv_address){ .bo = bo });
}
"""


def adapt_buffer(text):
    # Creation and destruction both have sparse branches; anchor creation after
    # the freshly allocated buffer to avoid touching an unrelated branch.
    first = text.index('   buffer->address = ANV_NULL_ADDRESS;', text.index('VkResult anv_CreateBuffer('))
    last = text.index('   ANV_RMV(buffer_create, device, false, buffer);', first)
    text = text[:first] + ('   buffer->address = ANV_NULL_ADDRESS;\n'
                          '   if (anv_buffer_is_sparse(buffer)) {\n'
                          '      vk_buffer_destroy(&device->vk, pAllocator, &buffer->vk);\n'
                          '      return VK_ERROR_FEATURE_NOT_PRESENT;\n   }\n\n') + text[last:]
    old = '''   if (anv_buffer_is_sparse(buffer)) {
      assert(buffer->address.offset == buffer->sparse_data.address);
      anv_free_sparse_bindings(device, &buffer->sparse_data);
      ANV_ADDR_BINDING_REPORT_ADDR_UNBIND(device, &buffer->vk.base,
                                          buffer->vk.device_address,
                                          buffer->sparse_data.size);
   } else {'''
    text = replace_once(text, old, '   assert(!anv_buffer_is_sparse(buffer));\n   {')
    return text
