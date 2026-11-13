# SPDX-License-Identifier: MIT
"""Explicit Linux-only NVK compression A/B contract; game settings are unchanged."""
import re


def configuration(value):
    if value not in ('0','1'):
        raise ValueError('ALUMINOS_VKQUAKE_LINUX_COMPRESSION must be 0 or 1')
    return dict(nvk_compression=value=='1',nvk_debug='' if value=='1' else 'no_compression')


def authenticated_configuration(image):
    enabled=image.get('nvk_compression')
    if type(enabled) is not bool:
        raise ValueError('Linux image lacks a boolean NVK compression setting')
    expected=configuration('1' if enabled else '0')
    if image.get('nvk_debug')!=expected['nvk_debug']:
        raise ValueError('Linux image NVK debug flags contradict compression setting')
    return expected


def launch_environment(config):
    config=authenticated_configuration(config)
    # Applies only to vkQuake, never Xorg. Both strings are fixed, not shell input.
    return "env NVK_DEBUG='"+config['nvk_debug']+"' "


def marker(config):
    config=authenticated_configuration(config)
    return 'Linux vkQuake comparison: nvk_debug='+config['nvk_debug']+' compression='+str(int(config['nvk_compression']))


def require_compression(image,serial):
    config=authenticated_configuration(image)
    rows=re.findall(r'^Linux vkQuake comparison: nvk_debug=.* compression=.*$',serial,re.M)
    if rows!=[marker(config)]:
        raise ValueError('missing, repeated or mismatched Linux NVK compression marker')
    measurement=serial.find('timedemo-timing ')
    if measurement<0 or serial.find(rows[0])>measurement:
        raise ValueError('NVK compression marker must precede the timedemo')
    return dict(**config,nvk_compression_verified=True)
