/* SPDX-License-Identifier: MIT */
/* Included by anv_allocator.c so imported handles share its VMA lifecycle. */
VkResult
aluminos_anv_import_read_bo(struct anv_device *destination, struct anv_device *source,
                           const struct anv_bo *buffer, aluminos_anv_import_read_fn retain,
                           struct anv_bo **out)
{
   if (!destination || !source || !buffer || !out || !retain || source == destination ||
       buffer->slab_parent || buffer->from_host_ptr || buffer->ccs_offset ||
       !buffer->gem_handle || !buffer->size || buffer->size > buffer->actual_size)
      return VK_ERROR_INVALID_EXTERNAL_HANDLE;

   struct anv_bo alias = {
      .name = "desktop image",
      .offset = -1,
      .refcount = 1,
      .size = buffer->size,
      .actual_size = buffer->actual_size,
   };
   enum anv_native_status status = aluminos_anv_memory_import_read(
      destination->physical->instance->native_owner, source->physical->instance->native_owner,
      buffer->gem_handle, retain, &alias.gem_handle);
   if (status == ANV_NATIVE_LOST)
      return vk_device_set_lost(&destination->vk, "imported image device lost");
   if (status != ANV_NATIVE_OK)
      return status == ANV_NATIVE_NOMEM ? VK_ERROR_OUT_OF_DEVICE_MEMORY : VK_ERROR_INVALID_EXTERNAL_HANDLE;

   uint32_t alignment = anv_bo_vma_calc_alignment_requirement(destination, alias.alloc_flags, alias.size);
   return aluminos_anv_register_bo(destination, alias, 0, alignment, out);
}
