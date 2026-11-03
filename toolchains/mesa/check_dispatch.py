#!/usr/bin/env python3
"""Reject a native image whose weak Vulkan dispatch targets were not linked."""
import subprocess
import sys

REQUIRED = {
    'nvk_CreateInstance', 'nvk_DestroyInstance', 'nvk_CreateDevice', 'nvk_DestroyDevice',
    'nvk_GetPhysicalDeviceMemoryProperties2', 'nvk_GetPhysicalDeviceQueueFamilyProperties2',
    'vk_common_GetPhysicalDeviceProperties2', 'vk_common_GetPhysicalDeviceFeatures2',
    'nvk_AllocateMemory', 'nvk_CreateImage', 'nvk_CmdDraw', 'nvk_CmdDispatchBase',
    'nvk_CmdCopyImageToBuffer2',
}


def verify(symbols, required=REQUIRED):
    defined = set()
    for line in symbols.splitlines():
        fields = line.split()
        if len(fields) == 8 and fields[3] == 'FUNC' and fields[6] != 'UND':
            if int(fields[1], 16) != 0:
                defined.add(fields[7])
    missing = required - defined
    if missing:
        raise ValueError('Missing linked Vulkan dispatch implementations: ' + ', '.join(sorted(missing)))


if __name__ == '__main__':
    verify(subprocess.check_output(['readelf', '--wide', '--symbols', sys.argv[1]], text=True))
    print('Native Vulkan dispatch implementations retained in final ELF')
