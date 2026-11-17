/* SPDX-License-Identifier: MIT */
/* Included in the adapted anv_allocator.c; GPU BO pools remain ANV-owned. */
VkResult anv_state_table_init(struct anv_state_table *table, struct anv_device *device,
                              uint32_t initial_entries)
{
   table->device = device;
   if (!anv_native_table_init(&table->native, sizeof(struct anv_free_entry),
                              BLOCK_POOL_MEMFD_SIZE / sizeof(struct anv_free_entry), initial_entries))
      return vk_error(device, VK_ERROR_OUT_OF_HOST_MEMORY);
   return VK_SUCCESS;
}
void anv_state_table_finish(struct anv_state_table *table)
{
   anv_native_table_finish(&table->native);
}
VkResult anv_state_table_add(struct anv_state_table *table, uint32_t *index, uint32_t count)
{
   uint32_t first;
   if (!anv_native_table_add(&table->native, count, &first))
      return vk_error(table->device, VK_ERROR_OUT_OF_HOST_MEMORY);
   for (uint32_t i = 0; i < count; i++)
      anv_state_entry(table, first + i)->state.idx = first + i;
   *index = first;
   return VK_SUCCESS;
}
