#!/usr/bin/env python3
"""Generate statically linked Vulkan core exports using Mesa's object dispatch.

No loader state or process-wide last-device variable: dispatchable objects select
exactly their own table. Instance creation alone uses the admitted platform owner.
"""
import xml.etree.ElementTree as ET


def generate(xml):
    root = ET.parse(xml).getroot()
    commands = {c.findtext('proto/name'): c for c in root.findall('./commands/command') if c.find('proto') is not None}
    core = set()
    for feature in root.findall('feature'):
        if 'vulkan' in feature.attrib.get('api', '').split(',') and feature.attrib.get('number') == '1.0':
            for required in feature.findall('require'):
                if required.attrib.get('api', 'vulkan') == 'vulkan':
                    core.update(c.attrib['name'] for c in required.findall('command'))
    output = ['/* Generated from the pinned Vulkan registry. SPDX-License-Identifier: MIT */',
              '#include "vk_instance.h"', '#include "vk_physical_device.h"', '#include "vk_device.h"',
              '#include "vk_queue.h"', '#include "vk_command_buffer.h"',
              'extern PFN_vkVoidFunction aluminos_window_v1_vulkan_proc(VkInstance, const char *);']
    dispatch = {
        'VkInstance': 'vk_instance_from_handle({})->dispatch_table',
        'VkPhysicalDevice': 'vk_physical_device_from_handle({})->dispatch_table',
        'VkDevice': 'vk_device_from_handle({})->dispatch_table',
        'VkQueue': 'vk_queue_from_handle({})->base.device->dispatch_table',
        'VkCommandBuffer': 'vk_command_buffer_from_handle({})->base.device->dispatch_table',
    }
    for name in sorted(core):
        command = commands[name]
        result = command.findtext('proto/type')
        params = [p for p in command.findall('param') if p.attrib.get('api', 'vulkan') == 'vulkan']
        declarations = ', '.join(''.join(p.itertext()) for p in params) or 'void'
        args = ', '.join(p.findtext('name') for p in params)
        prefix = '' if result == 'void' else 'return '
        if name == 'vkGetInstanceProcAddr':
            expression = f'aluminos_window_v1_vulkan_proc({args})'
        elif params and params[0].findtext('type') in dispatch:
            table = dispatch[params[0].findtext('type')].format(params[0].findtext('name'))
            expression = f'{table}.{name[2:]}({args})'
        else:
            expression = f'((PFN_{name})aluminos_window_v1_vulkan_proc(VK_NULL_HANDLE,"{name}"))({args})'
        output.append(f'VKAPI_ATTR {result} VKAPI_CALL {name}({declarations})\n{{ {prefix}{expression}; }}')
    return '\n'.join(output)+'\n'
