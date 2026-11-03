#!/usr/bin/env python3
"""Isolate NVK's MIT root-table layout for standalone NAK compilation.

All sizes, field order and offsets come from the pinned NVK source. This is
not a new descriptor ABI; full NVK can provide the same symbols directly.
"""
import re


def section(text, start, end):
    if text.count(start) != 1 or text.count(end) != 1 or text.index(end) <= text.index(start):
        raise ValueError('pinned NVK layout boundary changed')
    return text.split(start, 1)[1].split(end, 1)[0]


def generate(source):
    base = source / 'src/nouveau/vulkan'
    names = ['nvk_private.h', 'nvk_descriptor_types.h', 'nvk_cmd_buffer.h', 'nvk_shader.c']
    texts = {name: (base / name).read_text() for name in names}
    for text in texts.values():
        if 'SPDX-License-Identifier: MIT' not in text:
            raise ValueError('NVK layout source must be MIT')
    output = ''.join(text[:text.index('*/') + 2] + '\n' for text in texts.values())
    output += '#include <stddef.h>\n#include "nak.h"\n'
    for name in ['NVK_MAX_SETS', 'NVK_MAX_PUSH_SIZE', 'NVK_MAX_DYNAMIC_BUFFERS',
                 'NVK_MAX_SAMPLES', 'NVK_HW_ROOT_TABLE_SIZE', 'NVK_HW_ROOT_TABLE_FIRST_CB']:
        match = re.findall(r'^#define ' + name + r' [0-9]+$', texts['nvk_private.h'], re.M)
        if len(match) != 1: raise ValueError('NVK layout limit changed: ' + name)
        output += match[0] + '\n'
    output += 'struct nvk_buffer_address {' + section(texts['nvk_descriptor_types.h'],
        'struct nvk_buffer_address {', '#define NVK_BUFFER_ADDRESS_NULL').replace('PRAGMA_DIAGNOSTIC_POP\n', '')
    output += 'struct nvk_root_descriptor_table {' + section(texts['nvk_cmd_buffer.h'],
        'struct nvk_root_descriptor_table {', 'static inline bool nvk_use_hw_root_table')
    output += 'const struct nak_constant_offset_info nak_const_offsets_base = {' + section(texts['nvk_shader.c'],
        'const struct nak_constant_offset_info nak_const_offsets_base = {', '\nstatic void\nshared_var_info')
    return output
