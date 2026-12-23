"""Private NVK upload policy.

Only the Nova link's common object list is updated. The Mesa source tree,
stock objects, depfiles, libnvk.a and libvulkan_nouveau.so remain untouched.
"""
from pathlib import Path
import shlex


def _replace(source, marker, replacement):
    if source.count(marker) != 1:
        raise ValueError(f'Pinned NVK upload policy anchor changed: {marker!r}')
    return source.replace(marker, replacement)


def _physical(source):
    # Disable VK_EXT_descriptor_buffer on this pinned Mesa 27.0-devel NVK build
    # (CaptureReplay is already disabled upstream for mesa#14518, and Mesa 26.2
    # Zink's db UBO descriptor path reads zeroes here). Clients automatically
    # use VK_KHR_push_descriptor + VkDescriptorSet without env var overrides.
    source = _replace(source, '.EXT_descriptor_buffer = info->cls_eng3d >= MAXWELL_A,',
                      '.EXT_descriptor_buffer = false,')
    source = _replace(source, '.descriptorBuffer = info->cls_eng3d >= MAXWELL_A,',
                      '.descriptorBuffer = false,')
    source = _replace(source, '.descriptorBufferImageLayoutIgnored = info->cls_eng3d >= MAXWELL_A,',
                      '.descriptorBufferImageLayoutIgnored = false,')
    source = _replace(source, '.descriptorBufferPushDescriptors = info->cls_eng3d >= MAXWELL_A,',
                      '.descriptorBufferPushDescriptors = false,')
    # One physical graphics context and one vk_queue alias. The transfer
    # and decode families keep independent capabilities and queue counts.
    anchor = '      .queue_count = 1,\n   };\n   if (pdev->info.has_transfer_queue)'
    source = _replace(source, anchor, anchor.replace('= 1,', '= 2,'))
    # NVK has three inline types. Do not resize the array or shift fields
    # read by the rest of the C objects and Rust bindings. On small BARs
    # make the aperture a private placement optimization instead of a heap.
    begin = '   if (pdev->info.vram_size_B > 0) {'
    source = _replace(source, begin, '''   const bool nova_small_bar =
      pdev->info.cls_eng3d >= MAXWELL_A && pdev->info.bar_size_B > 0 &&
      pdev->info.bar_size_B <= (256ull << 20) &&
      pdev->info.bar_size_B < pdev->info.vram_size_B;

''' + begin)
    source = _replace(source, 'if (pdev->info.bar_size_B > 0 &&',
                      'if (!nova_small_bar && pdev->info.bar_size_B > 0 &&')
    source = _replace(source, 'if (pdev->info.cls_eng3d >= MAXWELL_A) {',
                      'if (!nova_small_bar && pdev->info.cls_eng3d >= MAXWELL_A) {')
    cached = '      /* On discrete GPUs, all sysmem maps'
    return _replace(source, cached, '''      /* Expose the less restrictive upload type before HOST_CACHED.
       * Both use the system heap and remain valid on GART fallback.
       */
      if (nova_small_bar) {
         pdev->mem_types[pdev->mem_type_count++] = (VkMemoryType) {
            .propertyFlags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                             VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
            .heapIndex = sysmem_heap_idx,
         };
      }

''' + cached)


def _memory(source):
    original = '''const enum nvkmd_mem_flags flags =
      nvk_memory_type_flags(type, handle_types, pinned_to_vram);'''
    # Only the new type has precisely these properties. In particular,
    # neither cached readback nor explicit HVV nor Tegra can match.
    # LOCAL is a preference. Nova falls back to GART on BAR exhaustion.
    return _replace(source, original, original.removeprefix('const ') + '''
   if (type->propertyFlags == (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                              VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) &&
       flags == (NVKMD_MEM_GART | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT) &&
       (!dedicated_info || dedicated_info->image == VK_NULL_HANDLE) &&
       /* VRAM is allocated in 64 KiB units. Avoid wasting a unit for
        * small buffers and cap each upload at one eighth of BAR1 so
        * the aperture can also service descriptors and command data.
        */
       pAllocateInfo->allocationSize >= (1ull << 16) &&
       pAllocateInfo->allocationSize <= pdev->info.bar_size_B / 8)
      flags = NVKMD_MEM_LOCAL | NVKMD_MEM_CAN_MAP | NVKMD_MEM_COHERENT;
''')


def build_uploads(build, commands, common, run):
    """Replace two objects in common after both private compilations succeed."""
    replacements = {}
    for stem in ('nvk_physical_device', 'nvk_device_memory'):
        obj, = [name for name in common if Path(name).name == stem + '.c.o']
        cmd, = [shlex.split(c) for c in commands if c.endswith('/' + stem + '.c')]
        src = build / cmd[-1]
        if stem == 'nvk_physical_device':
            if (src.with_suffix('.h').read_text().count('VkMemoryType mem_types[3];') != 1):
                raise ValueError('Unexpected pinned NVK memory type layout')
            text = _physical(src.read_text())
        else:
            text = _memory(src.read_text())

        tmp = 'nova_upload_' + stem
        for flag, extension in [('-o', '.o'), ('-MQ', '.o'), ('-MF', '.d')]:
            if cmd.count(flag) != 1:
                raise ValueError(f'Unexpected NVK compiler command for {stem} ({flag})')
            cmd[cmd.index(flag) + 1] = tmp + extension
        cmd[-1] = tmp + '.c'
        (build / cmd[-1]).write_text(text)
        run(*cmd)
        replacements[obj] = tmp + '.o'
    common[:] = [replacements.get(name, name) for name in common]
